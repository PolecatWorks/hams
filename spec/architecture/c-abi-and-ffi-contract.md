# C-ABI, FFI Ownership, Logging & HTTP Endpoint Contract

- **Status**: `active`
- **Owner**: PolecatWorks (`hams` — Canonical Owner Repo)
- **Last Updated**: `2026-12-13`
- **Related PRDs**: [HaMS Core](../prds/hams-prd.md), [Cross-Language C-API & Unified Logging](../prds/c-api-and-logging-prd.md), [Safe Rust Wrapper (`hamsrs`)](../prds/hamsrs-prd.md)

## Overview

This document is the canonical technical contract for integrating with **HaMS** across language boundaries. All core capabilities are built into the `hams` crate as a C-compatible dynamic shared library (`crate-type = ["cdylib", "rlib"]`, producing `libhams.so` on Linux and `libhams.dylib` on macOS), with C headers generated automatically at build time via `cbindgen` (`hams/build.rs` → `hams.h`, `ffi-log2/build.rs` → `ffi-log2.h`).

---

## Component & Boundary Architecture

```mermaid
flowchart TB
    subgraph Consumers["Consumer Applications"]
        RustApp["Rust Service"]
        CApp["C / C++ Service"]
        PolyApp["Node.js / Kotlin / Python Service"]
    end

    subgraph Wrapper["Safe Rust Wrapper Crate (hamsrs)"]
        HamsWrap["hamsrs::Hams (RAII Drop, Send + Sync)"]
        ProbeWraps["ProbeManual / ProbeKick / ProbeHttp / ProbeDns / ProbeTcp / ProbeCustom"]
        FfiDecl["hamsrs::ffi (#[link(name = 'hams', kind = 'dylib')])"]
    end

    subgraph SharedObj["libhams Shared Object (hams + ffi-log2)"]
        Exports["extern 'C' Exports (hams/src/lib.rs, probe/*.rs)"]
        PanicGate["ffi_helpers (null_pointer_check!, catch_panic!, last_error)"]
        LogBridge["ffi-log2 DLog -> Host LogParam Callbacks"]
        Core["hams::hams::Hams + Dedicated Tokio Runtime Thread"]
        Registry["HealthCheck: RwLock<HashMap<String, Arc<dyn AsyncHealthProbe>>>"]
        Probes["Shared Async reqwest::Client + Native Async DNS/TCP + CustomProbe (spawn_blocking)"]
        Warp["Embedded Warp HTTP Server (/hams/*)"]
    end

    RustApp --> HamsWrap & ProbeWraps
    HamsWrap & ProbeWraps --> FfiDecl
    FfiDecl --> Exports
    CApp --> Exports
    PolyApp --> Exports

    Exports --> PanicGate --> Core
    Core --> Warp
    Core --> Registry --> Probes
    Core --> LogBridge
    LogBridge -.->|"enabled / log / flush"| Consumers
```

### Probe Execution & Ownership Architecture

```mermaid
flowchart LR
    subgraph Concrete["Concrete Probes (AsyncHealthProbe)"]
        Manual["Manual (Arc<AtomicBool>, inline)"]
        Kick["Kick (monotonic Instant, inline)"]
        Http["HttpProbe (shared async reqwest::Client)"]
        Dns["DnsProbe (tokio::net::lookup_host)"]
        Tcp["TcpProbe (tokio::net::TcpStream::connect)"]
        Custom["CustomProbe (Arc<CustomProbeInner>)"]
    end

    Boxed["BoxedHealthProbe(Arc<dyn AsyncHealthProbe>)"]
    Health["HealthCheck Registry\nRwLock<HashMap<String, Arc<dyn AsyncHealthProbe>>>"]
    Snapshot["Snapshot Vec<Arc<dyn AsyncHealthProbe>>\n(drop read lock before join_all)"]
    Worker["tokio::task::spawn_blocking\n(check_cb(state) -> Drop invokes free_state_cb once)"]

    Manual & Kick & Http & Dns & Tcp & Custom --> Boxed
    Boxed -->|"hams_*_insert / remove takes Box ownership"| Health
    Health -->|"Brief read guard"| Snapshot
    Custom -->|"Blocking host C callback"| Worker
```

### Lifecycle State Machine

```mermaid
stateDiagram-v2
    [*] --> Stopped
    Stopped --> Running: hams_start() [preflights + startup tasks + TCP bind succeed]
    Stopped --> Stopped: hams_start() fails [error returned synchronously, last_error set]
    Running --> Draining: /hams/shutdown, OS signal, or hams_drain() [ready -> 503, callback once]
    Draining --> Draining: duplicate /hams/shutdown, signal, or hams_drain() [idempotent]
    Draining --> Stopped: hams_stop() [stops HTTP server, runs shutdown tasks, joins thread]
    Running --> Stopped: hams_stop() [drains, callback once, stops HTTP server & tasks]
```

---

## 1. C-ABI Export Surface & Ownership Rules

Every exported C function in `hams` (`#[unsafe(no_mangle)] pub extern "C"`) enforces:
1. **Null-pointer defense** via `ffi_helpers::null_pointer_check!`.
2. **Panic containment** via `ffi_helpers::catch_panic!` so Rust panics never unwind across FFI.
3. **Thread-local error diagnostics** via `ffi_helpers::error_handling` (`last_error_length`, `error_message_utf8`).

### Return Code Convention (`FFIEnum`)

| Variant | Value | Meaning |
| :--- | :---: | :--- |
| `Success` | `1` | Operation succeeded (or boolean `true` for insert/remove/check) |
| `NullError` | `0` | Null pointer passed, failure sentinel, or boolean `false` |
| `UnknownError` | `-1` | Catch-all error / panic / probe check error |
| `CStringError` | `-2` | C string conversion / UTF-8 failure |
| `AlreadyRunning` | `-3` | `hams_start` invoked while already active |
| `NotRunning` | `-4` | `hams_stop` invoked while not running |

### Core Lifecycle, Callback & Metadata Exports

| Symbol | Ownership / Lifetime Contract |
| :--- | :--- |
| `hams_version() -> *mut c_char` | Allocates owned `CString`; caller **must** release via `hams_version_free(ptr)`. |
| `hams_version_free(ptr: *mut c_char)` | Frees string returned by `hams_version` (no-op on null). |
| `hams_logger_init(param: LogParam) -> i32` | Initializes global `ffi-log2` logger once; copies `LogParam` function pointers. |
| `hams_new(name, version, address) -> *mut Hams` | Borrows input C strings; returns heap-owned opaque `*mut Hams` (null on error). Caller **must** call `hams_free`. *(Pre-1.0 cleanup removes the inert `logging: bool` argument and `HamsConfig::logging`; logging is configured solely via `hams_logger_init`.)* |
| `hams_free(ptr: *mut Hams) -> i32` | Reclaims `Box<Hams>` and drops it. Pointer must not be used afterward. |
| `hams_start(ptr: *mut Hams) -> i32` | Spawns dedicated background thread + Tokio runtime, runs preflights/startup tasks, **synchronously binds** the Warp HTTP listener on `address`, attaches Unix signal listeners (`SIGTERM`, `SIGINT`, `SIGQUIT`, `SIGHUP`), and waits until binding succeeds or fails before returning `FFIEnum::Success` (`1`) or an error code (with thread-local last error populated). |
| `hams_drain(ptr: *mut Hams) -> i32` | Programmatically transitions a running HaMS instance into the `Draining` state (idempotent): `/hams/ready` and `/hams/ready_verbose` immediately return `503 Service Unavailable`, `/hams/alive` stays active, and the registered host shutdown callback is invoked at most once per lifecycle. Returns `FFIEnum::Success` (`1`) or `FFIEnum::NotRunning` (`-4`). |
| `hams_is_draining(ptr: *mut Hams) -> i32` | Returns `1` if the HaMS instance is currently draining, `0` if not draining, or `< 0` on null pointer / error. |
| `hams_bound_port(ptr: *mut Hams) -> i32` | Returns the bound TCP port (`1..=65535`) while running or draining (including OS-assigned ephemeral ports when configured with `:0`), `0` when stopped/unbound, or `< 0` on null pointer / error. |
| `hams_stop(ptr: *mut Hams) -> i32` | Marks draining, invokes the host shutdown callback if not yet triggered, cancels the internal server token, gracefully stops the HTTP server, runs shutdown tasks/checks, joins the background thread, clears bound port state, and returns `FFIEnum::Success` (`1`) or `FFIEnum::NotRunning` (`-4`). Succeeds cleanly from either `Running` or `Draining`. |
| `hams_register_shutdown(ptr, cb, state) -> i32` | Stores `extern "C" fn(*mut c_void)` and opaque `state` pointer; caller guarantees `state` stays valid until `hams_deregister_shutdown` or `hams_free`. Invoked at most once per start/stop lifecycle. |
| `hams_deregister_shutdown(ptr) -> i32` | Clears registered shutdown callback. |
| `hams_register_prometheus(ptr, cb, cb_free, state) -> i32` | Stores `cb(state) -> *mut c_char` and `cb_free(*mut c_char)`; on each `/hams/metrics` scrape, HaMS copies the returned C string and immediately invokes `cb_free`. |
| `hams_deregister_prometheus(ptr) -> i32` | Clears registered Prometheus metrics callback. |
| `hams_last_error_length() -> c_int` | Returns `0` if no error is set on the calling thread, or the UTF-8 byte length including trailing NUL terminator. |
| `hams_last_error_message(buffer, length) -> c_int` | Writes the calling thread's last error into `buffer` (returns bytes written including NUL, `0` if none, or `-1` on null/undersized buffer). |
| `hams_clear_last_error()` | Clears the calling thread's last error message. |

### Polymorphic Probe Exports (`BoxedHealthProbe`)

All probes implement `AsyncHealthProbe: Debug + Send + Sync` directly (`fn name(&self) -> &str` and `async fn check(&self, time: SystemTime) -> Result<bool, HamsError>`), and are erased across the C-ABI through an opaque `BoxedHealthProbe(Arc<dyn AsyncHealthProbe>)` handle (eliminating `thin_trait_object` and `FFIProbe` across both `hams` and `hamsrs`):
- **Opaque C Header Compatibility**: `BoxedHealthProbe` is a normal opaque Rust struct emitted by `cbindgen` as `typedef struct BoxedHealthProbe BoxedHealthProbe;`, preserving C source compatibility for all `probe_*_boxed`, `probe_free`, and `hams_*_insert`/`remove` functions.
- **Tier Registry & Non-Blocking Snapshots**: `HealthCheck` stores probes in `Arc<std::sync::RwLock<HashMap<String, Arc<dyn AsyncHealthProbe>>>>`, keyed strictly by probe name (`&str`). Health evaluations acquire a brief read lock to snapshot `Vec<Arc<dyn AsyncHealthProbe>>` and release the lock before `join_all`.
- **Inline In-Memory Probes**: `Manual` (using lock-free `Arc<AtomicBool>`) and `Kick` (using monotonic `Instant`) evaluate inline with zero `spawn_blocking` hop.
- **Native Async Network Probes**:
  - `HttpProbe` consolidates the former blocking `http.rs` and unused `async_http.rs` into a single async `HttpProbe` sharing a process-wide connection-pooling `reqwest::Client` with per-request timeouts (dropping `reqwest/blocking`).
  - `DnsProbe` evaluates asynchronously via `tokio::net::lookup_host`.
  - `TcpProbe` validates address format (`host:port` / `SocketAddr`) syntactically at construction (zero blocking DNS resolution in constructors) and connects asynchronously via `tokio::time::timeout` + `tokio::net::TcpStream::connect`.
- **Blocking Isolation for Custom Callbacks**: `CustomProbe` executes host `check_cb(state)` inside `tokio::task::spawn_blocking` so foreign blocking callbacks never stall the Tokio reactor.

| Probe Family | Constructor / Mutators / Box / Free |
| :--- | :--- |
| **Manual** | `probe_manual_new(name, check)`, `probe_manual_enable`, `probe_manual_disable`, `probe_manual_toggle`, `probe_manual_check`, `probe_manual_boxed`, `probe_manual_free` |
| **Kick (Watchdog)** | `probe_kick_new(name, margin_ms: u64)` (monotonic `Instant` deadline), `probe_kick_kick`, `probe_kick_boxed`, `probe_kick_free` |
| **HTTP** | `probe_http_new(name, url, codes, codes_len)`, `probe_http_boxed`, `probe_http_free` |
| **DNS** | `probe_dns_new(name, host)`, `probe_dns_boxed`, `probe_dns_free` |
| **TCP** | `probe_tcp_new(name, addr, timeout_ms)`, `probe_tcp_boxed`, `probe_tcp_free` |
| **Custom** | `probe_custom_new(name, check_cb, free_state_cb, state)`, `probe_custom_boxed`, `probe_custom_free` |
| **Generic Boxed** | `probe_free(ptr: *mut BoxedHealthProbe)` (only needed if a boxed probe is *not* handed off to an insert/remove function) |

#### Custom Host Probe Signatures & Ownership (`CustomProbe`)
- **Signatures**:
  - `probe_custom_new(name: *const c_char, check_cb: Option<extern "C" fn(*const c_void) -> i32>, free_state_cb: Option<extern "C" fn(*mut c_void)>, state: *mut c_void) -> *mut CustomProbe`
  - `probe_custom_boxed(ptr: *mut CustomProbe) -> *mut BoxedHealthProbe`
  - `probe_custom_free(ptr: *mut CustomProbe) -> i32`
- **Callback Semantics**:
  - `check_cb` is **required** (passing `NULL` returns `NULL` and populates thread-local last error). Return values: `1` = healthy, `0` = unhealthy, `< 0` = error (safely treated as unhealthy).
  - `free_state_cb` is **optional** (may be `NULL` when host state requires no destructor).
- **Failure Ownership Rule**: If `probe_custom_new` returns `NULL` (null `name`, null `check_cb`, or invalid UTF-8 / interior NUL in `name`), it does **not** take ownership of `state` and does **not** invoke `free_state_cb`.
- **Success Ownership Rule**: `libhams` wraps the callback triple in `Arc<CustomProbeInner>`. Calling `probe_custom_free` only drops the caller's concrete handle reference; `free_state_cb(state)` runs **exactly once** when the final `Arc` (caller handle, all registered tier/task clones, and all in-flight `spawn_blocking` evaluations) is dropped.

**Ownership Transfer Rule for Probe Registration**:
- `probe_*_boxed(concrete_ptr)` clones the underlying `Arc<dyn AsyncHealthProbe>` and returns a **newly heap-allocated** `*mut BoxedHealthProbe`.
- `hams_alive_insert`, `hams_alive_remove`, `hams_ready_insert`, `hams_ready_remove`, `hams_startup_insert`, `hams_startup_remove`, `hams_startup_task_insert`, and `hams_shutdown_task_insert` **always take ownership** of the passed `*mut BoxedHealthProbe` pointer and unbox/store it internally. Callers must **never** call `probe_free` on a pointer passed to these functions, and must call `probe_*_boxed` fresh for each registration or removal call.

### Dead-Code & Dependency Cleanup
- Deleted unused modules: `hams/src/preflight.rs` (along with the `serde_with` dependency), `hams/src/probe/async_http.rs` (consolidated into `hams/src/probe/http.rs`), `hams/src/probe/ffitraits.rs`, and `hamsrs/src/ffi/ffitraits.rs`.
- Removed `thin_trait_object` from both `hams/Cargo.toml` and `hamsrs/Cargo.toml`, and removed the `blocking` feature from `reqwest` in `hams/Cargo.toml`.

---

## 2. Cross-Boundary Logging ABI (`ffi-log2`)

`ffi-log2` bridges Rust's `log` facade inside `libhams` to any host logger via `#[repr(C)]` types exported into `ffi-log2.h`:
- `RustStr { ptr: *const u8, len: usize }` — borrowed UTF-8 slice (`ptr == null` represents `None`).
- `RustString { ptr: *mut u8, cap: usize, len: usize }` — owned formatted message string.
- `ExternCLevel` (`Error=1..Trace=5`) & `ExternCLevelFilter` (`Off=0..Trace=5`).
- `ExternCMetadata { level: ExternCLevel, target: RustStr }`.
- `ExternCRecord { metadata, message: RustString, module_path: RustStr, file: RustStr, line: i64 }` (`line == -1` represents `None`).
- `LogParam { enabled, log, flush, level }` — passed to `hams_logger_init`. For Rust hosts, `ffi_log2::log_param()` constructs this automatically from the host's active `log::logger()`.

---

## 3. Embedded HTTP Operational API Contract

Default bind address: `0.0.0.0:8079` (configurable via `HamsConfig::address`; port `0` binds an OS-assigned ephemeral port queryable via `hams_bound_port`). All routes are mounted under `/hams`:

| Method & Path | Response Content-Type | Success (`200 OK`) | Failure / Degraded |
| :--- | :--- | :--- | :--- |
| `GET /hams/alive` | `application/json` | `{"name":"alive","valid":true}` (remains `200` while draining if alive probes pass) | `503 Service Unavailable` (`"valid":false`) |
| `GET /hams/alive_verbose` | `application/json` | `{"name":"alive","valid":true,"details":[{"name":"...","valid":true}]}` | `503 Service Unavailable` with per-probe `details` |
| `GET /hams/ready` | `application/json` | `{"name":"ready","valid":true}` (only when not draining and all ready probes pass) | `503 Service Unavailable` (`"valid":false`, including during `Draining`) |
| `GET /hams/ready_verbose` | `application/json` | `{"name":"ready","valid":true,"details":[...]}` | `503 Service Unavailable` with per-probe `details` (includes `{"name":"draining","valid":false}` when draining) |
| `GET /hams/startup` | `application/json` | `{"name":"startup","valid":true}` | `503 Service Unavailable` (`"valid":false`) |
| `GET /hams/startup_verbose` | `application/json` | `{"name":"startup","valid":true,"details":[...]}` | `503 Service Unavailable` with per-probe `details` |
| `GET /hams/version` | `application/json` | `{"name":"<app>","version":"<app_ver>","hams_name":"hams","hams_version":"<ver>"}` | `500` on internal error |
| `GET /hams/metrics` | `text/plain; version=0.0.4` | Prometheus text from host callback (or `"No metrics registered"`) | `500` on lock/response failure |
| `GET` / `POST /hams/shutdown` | `application/json` | Transitions HaMS into `Draining` (readiness → `503`, liveness remains active), triggers host shutdown callback at most once, and returns version payload | `500` on callback/lock failure |

*(Note: `/hams/shutdown` accepts both `GET`—used by Kubernetes `preStop.httpGet`—and `POST`.)*

---

## 4. Safe Rust Wrapper (`hamsrs`) Dynamic Linking & `rpath`

- `hamsrs/src/ffi/mod.rs` links dynamically via `#[link(name = "hams", kind = "dylib")]`.
- `hamsrs/build.rs` configures `cargo:rustc-link-search` for `../target/lib`, `../target/debug`, `../target/release`, and `../target/debug/deps`, and embeds runtime search paths:
  - **Linux**: `-Wl,-rpath,$ORIGIN/../lib`
  - **macOS**: `-Wl,-rpath,@loader_path/../lib` (requiring `install_name_tool -id @rpath/../lib/libhams.dylib` on the staged dylib).
- `hamsrs::Hams` wraps `*mut ffi::Hams` + `CancellationToken`, automatically binds `hams_register_shutdown` to cancel the token on shutdown, implements `Send + Sync`, and invokes `hams_free` in `Drop`.

---

## 5. Known Contract Discrepancies & Resolution Log

- **Resolved in [Spec 01](../specs/01-ffi-signature-and-memory-safety-spec.md)**: `probe_manual_enable` arity, `hams_version`/`hams_register_prometheus` pointer mutability, `probe_free` thin-trait-object deallocation, `probe_manual_new` invalid UTF-8 null return, `FFIEnum` parity, and `hamsrs::Hams` `CancellationToken` `Drop` cleanup.
- **Resolved in [Spec 02](../specs/02-kick-probe-monotonic-ms-spec.md)**: Upgraded `probe_kick_new` to `margin_ms: u64` with monotonic `Instant` deadline tracking inside `Kick`.
- **Resolved in [Spec 03](../specs/03-safe-prometheus-closure-and-ffi-error-forwarding-spec.md)**: Exported `hams_last_error_length`, `hams_last_error_message`, and `hams_clear_last_error` across `libhams`, removed the split-brain `hams` rlib dependency from `hamsrs/Cargo.toml`, forwarded FFI diagnostics into `HamsError::FfiError`, and replaced `hamsrs::Hams::register_prometheus` with a safe, panic/NUL-contained Rust closure wrapper (`Fn() -> String + Send + Sync + 'static`).
- **Resolved in [Spec 06](../specs/06-graceful-drain-and-synchronous-bind-spec.md)**: Implemented the 3-state `Stopped → Running → Draining → Stopped` lifecycle with synchronous `TcpListener::bind` startup verification, at-most-once host shutdown callbacks, HTTP draining (`/hams/ready` → `503` while `/hams/alive` stays `200`), and additive `hams_drain`, `hams_is_draining`, and `hams_bound_port` C-API exports + safe `hamsrs` wrappers.
- **Resolved in [Spec 07](../specs/07-probe-architecture-and-custom-probe-capi-spec.md)**: Simplify probe internals by replacing `thin_trait_object` + `FFIProbe` + `Mutex<HashSet>` with opaque `BoxedHealthProbe(Arc<dyn AsyncHealthProbe>)` over `std::sync::RwLock<HashMap<String, Arc<dyn AsyncHealthProbe>>>`; export `probe_custom_new`/`probe_custom_boxed`/`probe_custom_free` and upgrade `hamsrs::ProbeCustom` to wrap a real Rust closure over C-API; consolidate `HttpProbe` onto a shared async `reqwest::Client` and convert `DnsProbe`/`TcpProbe` to native async I/O; remove dead `preflight.rs` (`serde_with`) and inert `hams_new(..., logging)` / `HamsConfig::logging` flag.
