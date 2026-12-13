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
        Warp["Embedded Warp HTTP Server (/hams/*)"]
    end

    RustApp --> HamsWrap & ProbeWraps
    HamsWrap & ProbeWraps --> FfiDecl
    FfiDecl --> Exports
    CApp --> Exports
    PolyApp --> Exports

    Exports --> PanicGate --> Core
    Core --> Warp
    Core --> LogBridge
    LogBridge -.->|"enabled / log / flush"| Consumers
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
| `hams_new(name, version, address, logging) -> *mut Hams` | Borrows input C strings; returns heap-owned opaque `*mut Hams` (null on error). Caller **must** call `hams_free`. |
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

Probes implement `HealthProbe: Sync + Send` using `#[thin_trait_object]`, erasing concrete probe types into a single FFI-safe pointer (`*mut BoxedHealthProbe<'static>`):
- `fn name(&self) -> *const c_char` — returns a borrowed pointer to the probe's internal `CString` (receiver must **not** free).
- `fn check(&self, time: time_t) -> c_int` — returns `1` (healthy), `0` (unhealthy), or `-1` (error).
- Inside `hams`, each `BoxedHealthProbe` is wrapped in `FFIProbe` (`Arc<BoxedHealthProbe<'static>>`) implementing `AsyncHealthProbe`, executing synchronous `check()` inside `tokio::task::spawn_blocking` so blocking network/FFI probes never stall the Tokio executor.
- Probe identity for deduplication (`Hash` / `Eq` in `HealthCheck`'s `HashSet`) is strictly the probe's **name** (not pointer address).

| Probe Family | Constructor / Mutators / Box / Free |
| :--- | :--- |
| **Manual** | `probe_manual_new(name, check)`, `probe_manual_enable`, `probe_manual_disable`, `probe_manual_toggle`, `probe_manual_check`, `probe_manual_boxed`, `probe_manual_free` |
| **Kick (Watchdog)** | `probe_kick_new(name, margin_ms: u64)` (monotonic `Instant` deadline), `probe_kick_kick`, `probe_kick_boxed`, `probe_kick_free` |
| **HTTP** | `probe_http_new(name, url, codes, codes_len)`, `probe_http_boxed`, `probe_http_free` |
| **DNS** | `probe_dns_new(name, host)`, `probe_dns_boxed`, `probe_dns_free` |
| **TCP** | `probe_tcp_new(name, addr, timeout_ms)`, `probe_tcp_boxed`, `probe_tcp_free` |
| **Generic Boxed** | `probe_free(ptr: *mut BoxedHealthProbe)` (only needed if a boxed probe is *not* handed off to an insert/remove function) |

**Ownership Transfer Rule for Probe Registration**:
- `probe_*_boxed(concrete_ptr)` clones the underlying `Arc`-backed probe handle and returns a **newly heap-allocated** `*mut BoxedHealthProbe<'static>`.
- `hams_alive_insert`, `hams_alive_remove`, `hams_ready_insert`, `hams_ready_remove`, `hams_startup_insert`, `hams_startup_remove`, `hams_startup_task_insert`, and `hams_shutdown_task_insert` **always take ownership** of the passed `*mut BoxedHealthProbe<'static>` pointer and free/store it internally. Callers must **never** call `probe_free` on a pointer passed to these functions, and must call `probe_*_boxed` fresh for each registration or removal call.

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

*No open C-ABI contract discrepancies remain in the current baseline.*
