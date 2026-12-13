# Spec 07: Probe Architecture Simplification, Polyglot Custom Probe C-API, Shared Async HTTP Client & Dead-Code Cleanup

- **Status**: `complete`
- **Derived From**: [HaMS Core PRD](../prds/hams-prd.md), [Cross-Language C-API & Unified Host Logging PRD](../prds/c-api-and-logging-prd.md), [Safe Rust Wrapper (`hamsrs`) PRD](../prds/hamsrs-prd.md), [C-ABI, FFI Ownership, Logging & HTTP Endpoint Contract](../architecture/c-abi-and-ffi-contract.md)

## Objective

1. Simplify HaMS's internal probe abstraction by replacing `#[thin_trait_object]` (`HealthProbe` / `FFIProbe` / `unsafe impl Send for HealthCheck` / `tokio::sync::Mutex<HashSet<Box<dyn AsyncHealthProbe>>>`) with:
   - Unified `AsyncHealthProbe` directly on all probes (`fn name(&self) -> &str`, `async fn check(&self, time: SystemTime) -> Result<bool, HamsError>`).
   - Opaque `BoxedHealthProbe(Arc<dyn AsyncHealthProbe>)` exported cleanly by `cbindgen` as `typedef struct BoxedHealthProbe BoxedHealthProbe;`, removing `thin_trait_object` from both `hams` and `hamsrs` while preserving C header compatibility.
   - `HealthCheck` backed by `Arc<std::sync::RwLock<HashMap<String, Arc<dyn AsyncHealthProbe>>>>`, taking a brief synchronous read lock to snapshot handles and dropping the lock before awaiting `join_all`.
2. Export a first-class polyglot **Custom Host Probe** over the C-API (`probe_custom_new`, `probe_custom_boxed`, `probe_custom_free`) executing host callbacks on `tokio::task::spawn_blocking` with shared `Arc` state cleanup, and upgrade `hamsrs::ProbeCustom` from an unused boolean clone of `ProbeManual` to a real closure-backed probe (`Fn() -> bool + Send + Sync + 'static`) routed through the C-API with panic containment.
3. Consolidate `HttpProbe` + dead `async_http.rs` into a single non-blocking async `HttpProbe` sharing a process-wide connection-pooling `reqwest::Client`, convert `DnsProbe` (`tokio::net::lookup_host`) and `TcpProbe` (`tokio::time::timeout` + `tokio::net::TcpStream::connect`, syntactic address validation at construction) to native async I/O, and drop `reqwest/blocking`.
4. Remove dead code and inert configuration surface: delete unused `hams/src/preflight.rs` (dropping `serde_with`), delete `hams/src/probe/async_http.rs`, `hams/src/probe/ffitraits.rs`, and `hamsrs/src/ffi/ffitraits.rs`, and remove the inert `logging: bool` parameter/field from `hams_new(name, version, address)` and `HamsConfig`.

---

## Architecture Diagrams

### Simplified Probe Hierarchy & Lock-Free Snapshot Evaluation

```mermaid
flowchart LR
    subgraph Probes["Concrete Probes (impl AsyncHealthProbe)"]
        M["Manual (Arc<AtomicBool>, inline)"]
        K["Kick (monotonic Instant, inline)"]
        H["HttpProbe (shared LazyLock<reqwest::Client>)"]
        D["DnsProbe (tokio::net::lookup_host)"]
        T["TcpProbe (tokio::net::TcpStream::connect)"]
        C["CustomProbe (Arc<CustomProbeInner> on spawn_blocking)"]
    end

    Boxed["BoxedHealthProbe(Arc<dyn AsyncHealthProbe>)"]
    Registry["HealthCheck Tier\nRwLock<HashMap<String, Arc<dyn AsyncHealthProbe>>>"]
    Snapshot["Brief .read() Snapshot -> Vec<Arc<dyn AsyncHealthProbe>>"]
    Eval["Drop Read Guard -> join_all Concurrent Checks"]

    M & K & H & D & T & C --> Boxed
    Boxed -->|"hams_*_insert / remove takes Box ownership"| Registry
    Registry --> Snapshot --> Eval
```

### CustomProbe FFI & `hamsrs::ProbeCustom` Lifecycle

```mermaid
sequenceDiagram
    participant Host as Host / hamsrs::ProbeCustom
    participant FFI as libhams C-API (probe/custom.rs)
    participant Tier as HealthCheck Tier (RwLock<HashMap>)
    participant Pool as tokio::task::spawn_blocking

    Host->>FFI: probe_custom_new(name, check_cb, free_state_cb, state)
    alt Null name, Null check_cb, or Invalid UTF-8
        FFI-->>Host: NULL + update_last_error (state untouched, free_state_cb NOT called)
    else Valid Inputs
        FFI-->>Host: *mut CustomProbe (Arc refcount = 1)
    end

    Host->>FFI: probe_custom_boxed(ptr)
    FFI-->>Host: *mut BoxedHealthProbe (Arc refcount = 2)
    Host->>FFI: hams_alive_insert(hams, boxed)
    FFI->>Tier: store Arc<dyn AsyncHealthProbe> (Box consumed)

    Host->>FFI: probe_custom_free(ptr) [early drop allowed]
    FFI->>FFI: Drop handle Arc (refcount = 1, free_state_cb NOT called yet)

    loop HTTP Health Scrape
        Tier->>Pool: spawn_blocking(check_cb(state)) [Arc cloned during execution]
        Pool->>Host: invoke check_cb (1 => true, 0 => false, <0 => Err)
        Host-->>Pool: status
        Pool-->>Tier: Result<bool, HamsError>
    end

    Host->>FFI: hams_alive_remove or hams_free(hams)
    Tier->>Tier: Drop final Arc after in-flight checks complete (refcount = 0)
    Tier->>Host: Drop CustomProbeInner -> free_state_cb(state) once
```

---

## Concrete Engineering Specification

### 1. Dead Code & Cargo Dependency Cleanup

- **Delete files**:
  - `hams/src/preflight.rs`
  - `hams/src/probe/async_http.rs`
  - `hams/src/probe/ffitraits.rs`
  - `hamsrs/src/ffi/ffitraits.rs`
- **`hams/Cargo.toml`**:
  - Remove `serde_with` and `thin_trait_object`.
  - Change `reqwest = { version = "^0.12", default-features = false, features = ["json", "blocking"] }` to `reqwest = { version = "^0.12", default-features = false, features = ["json"] }`.
- **`hamsrs/Cargo.toml`**:
  - Remove `thin_trait_object`.
- **`hams/cbindgen.toml`**:
  - Remove `after_includes = "\ntypedef struct BoxedHealthProbe BoxedHealthProbe;"` so `cbindgen` generates `typedef struct BoxedHealthProbe BoxedHealthProbe;` directly from `pub struct BoxedHealthProbe`.

### 2. Core Trait & Opaque Box (`hams/src/probe/mod.rs`)

```rust
#[async_trait]
pub trait AsyncHealthProbe: Debug + Sync + Send {
    fn name(&self) -> &str;
    async fn check(&self, time: SystemTime) -> Result<bool, HamsError>;
}

#[derive(Debug, Clone)]
pub struct BoxedHealthProbe {
    inner: Arc<dyn AsyncHealthProbe>,
}
```
- Provide `BoxedHealthProbe::new<P: AsyncHealthProbe + 'static>(probe: P) -> Self`, `from_arc(inner: Arc<dyn AsyncHealthProbe>) -> Self`, `into_arc(self) -> Arc<dyn AsyncHealthProbe>`, `name(&self) -> &str`, `into_raw(self) -> *mut Self`, and `pub unsafe fn from_raw(ptr: *mut Self) -> Self`.
- Remove `FFIProbe` and `thin_trait_object` trait-object `Hash`/`Eq` wrappers entirely.

### 3. Refactored Built-In Probes (`hams/src/probe/*.rs`)

- **`Manual` (`manual.rs`)**:
  - Fields: `name: String`, `enabled: Arc<AtomicBool>`.
  - `Manual::new<S: Into<String>>(name: S, enabled: bool) -> Self` (infallible, lock-free).
  - Mutators/accessors: `enable(&self)`, `disable(&self)`, `toggle(&self)`, `is_enabled(&self) -> bool`, `name(&self) -> &str`.
  - `AsyncHealthProbe`: returns `self.name.as_str()` and `Ok(self.is_enabled())` inline.
- **`Kick` (`kick.rs`)**:
  - Fields: `name: String`, `latest: Arc<Mutex<Instant>>`, `margin: Duration`.
  - Accessors: `name(&self) -> &str`, `is_healthy(&self) -> bool`, `boxed_probe(&self) -> BoxedHealthProbe`.
  - `AsyncHealthProbe`: returns `self.name.as_str()` and `Ok(self.is_healthy())` inline.
- **`HttpProbe` (`http.rs`)**:
  - Process-wide shared client: `static SHARED_HTTP_CLIENT: LazyLock<reqwest::Client> = LazyLock::new(reqwest::Client::new);`.
  - Fields: `name: String`, `url: Url`, `expected_codes: Vec<StatusCode>`, `timeout: Duration`, `client: reqwest::Client`.
  - Default timeout: `Duration::from_secs(5)` with builder helper `with_timeout(mut self, timeout: Duration) -> Self`.
  - `AsyncHealthProbe`: `self.client.get(self.url.clone()).timeout(self.timeout).send().await`; expected status → `Ok(true)`, unexpected status or transport/timeout error → `Ok(false)`.
- **`DnsProbe` (`dns.rs`)**:
  - Fields: `name: String`, `host: String`.
  - `AsyncHealthProbe`: `tokio::net::lookup_host(format!("{}:80", self.host)).await`; non-empty iterator → `Ok(true)`, empty or error → `Ok(false)`.
- **`TcpProbe` (`tcp.rs`)**:
  - Fields: `name: String`, `addr: String`, `timeout: Duration`.
  - Syntactic constructor validation (`is_valid_host_port(addr)`): accepts valid `SocketAddr` (`addr.parse::<SocketAddr>().is_ok()`) or `host:port` where `host` is non-empty with no whitespace/`:` and `port` parses as non-zero `u16`; otherwise returns `Err(HamsError::Message(format!("Invalid address: {addr}")))`. No blocking DNS lookup inside `TcpProbe::new`.
  - `AsyncHealthProbe`: `tokio::time::timeout(self.timeout, tokio::net::TcpStream::connect(&self.addr)).await`; connected → `Ok(true)`, timeout/error → `Ok(false)`.

### 4. Custom Host Probe (`hams/src/probe/custom.rs`)

- **Rust types**:
  - `struct CustomProbeInner { name: String, check_cb: extern "C" fn(*const c_void) -> i32, free_state_cb: Option<extern "C" fn(*mut c_void)>, state: *mut c_void }`
  - `unsafe impl Send for CustomProbeInner {}` and `unsafe impl Sync for CustomProbeInner {}`
  - `impl Drop for CustomProbeInner` invokes `(free_state_cb)(self.state)` if `self.free_state_cb.is_some()`.
  - `#[derive(Debug, Clone)] pub struct CustomProbe { inner: Arc<CustomProbeInner> }`
  - `AsyncHealthProbe::check`: clones `self.inner` into `tokio::task::spawn_blocking(move || (inner.check_cb)(inner.state as *const c_void))`. Maps `1 => Ok(true)`, `0 => Ok(false)`, `other => Err(HamsError::Message(format!("Custom probe '{}' returned error code {other}", self.inner.name)))`.
- **C-ABI exports**:
  - `#[unsafe(no_mangle)] pub unsafe extern "C" fn probe_custom_new(name: *const c_char, check_cb: Option<extern "C" fn(*const c_void) -> i32>, free_state_cb: Option<extern "C" fn(*mut c_void)>, state: *mut c_void) -> *mut CustomProbe`
  - `#[unsafe(no_mangle)] pub unsafe extern "C" fn probe_custom_free(ptr: *mut CustomProbe) -> i32`
  - `#[unsafe(no_mangle)] pub unsafe extern "C" fn probe_custom_boxed(ptr: *mut CustomProbe) -> *mut BoxedHealthProbe`
- **Failure & Ownership Guarantees**:
  - If `name` is null, `name` is invalid UTF-8, or `check_cb` is `None`: sets thread-local last error, returns `null_mut()`, and **never** invokes `free_state_cb`.
  - On success: `free_state_cb` runs **at most and exactly once** when the last `Arc<CustomProbeInner>` drops (after caller handle, all tier/task registrations, and all in-flight `spawn_blocking` tasks finish).

### 5. `HealthCheck`, `HamsConfig`, `Hams`, and Core C-API (`hams/src/hams/*.rs`, `hams/src/lib.rs`)

- **`HealthCheck` (`hams/src/hams/check.rs`)**:
  - Replace `Arc<tokio::sync::Mutex<HashSet<Box<dyn AsyncHealthProbe>>>>` and `unsafe impl Send` with `probes: Arc<std::sync::RwLock<HashMap<String, Arc<dyn AsyncHealthProbe>>>>`.
  - `insert(&self, probe: Arc<dyn AsyncHealthProbe>) -> bool` using `Entry::Vacant` (duplicate name rejected without replacement).
  - `remove(&self, probe: &dyn AsyncHealthProbe) -> bool` and `remove_by_name(&self, name: &str) -> bool`.
  - `check` and `check_verbose` acquire `.read()`, clone `Vec<Arc<dyn AsyncHealthProbe>>`, explicitly drop the guard, then run `join_all` concurrently.
- **Inert `logging` Removal**:
  - Remove `logging: bool` from `HamsConfig` (`hams/src/hams/config.rs` and `hamsrs/src/hams/config.rs`).
  - Update C-API signature to `pub unsafe extern "C" fn hams_new(name: *const c_char, version: *const c_char, address: *const c_char) -> *mut Hams`.
- **Update All Probe FFI Functions (`hams/src/lib.rs`)**:
  - All `probe_*_boxed` return `*mut BoxedHealthProbe`; `probe_free(ptr: *mut BoxedHealthProbe) -> i32` frees unused boxes; `hams_*_insert`/`remove` consume `BoxedHealthProbe::from_raw(probe)`.

### 6. Safe Rust Wrapper (`hamsrs`)

- Replace `ffi/ffitraits.rs` with opaque `#[repr(C)] pub struct BoxedHealthProbe` and `#[repr(C)] pub struct CustomProbe` in `hamsrs/src/ffi/mod.rs`.
- Add RAII `pub struct BoxedProbe { ptr: *mut ffi::BProbe }` in `hamsrs/src/probes/mod.rs` with `from_raw`, `into_raw` (`mem::forget`), and `Drop` calling `ffi::probe_free` so boxed probes never leak on error paths.
- Declare `probe_custom_new`, `probe_custom_free`, `probe_custom_boxed` and 3-arg `hams_new` in `hamsrs/src/ffi/mod.rs`.
- Rewrite `hamsrs::probes::ProbeCustom`:
  ```rust
  pub fn new<S, F>(name: S, check_fn: F) -> Result<ProbeCustom, HamsError>
  where
      S: Into<String>,
      F: Fn() -> bool + Send + Sync + 'static,
  ```
  backing it with `probe_custom_new` + panic-catching trampoline (`catch_unwind` returns `-1` on panic) + destructor reclaiming the boxed closure once `libhams` drops its final `Arc`.

### 7. Polyglot Samples (`sample-rust-static`, `sample-c`, `sample-ts`, `sample-kotlin`)

- Update all `hams_new` calls from 4 arguments to 3 arguments (`name, version, address`) and `sample-rust-static` to pass `Arc<dyn AsyncHealthProbe>` directly (removing `FFIProbe`).
- Add `CustomProbe` bindings and end-to-end live HTTP custom-probe checks to `sample-c/hello.c`, `sample-ts/src/hams.ts` + `sample-ts/test/hams.test.ts`, and `sample-kotlin` (`hams.kt` + `HelloTest.kt`).

---

## Test Strategy (Strict TDD)

1. **`hams` Unit, FFI, & Concurrency Tests**:
   - `HealthCheck`: `Send + Sync` compile assertion; duplicate-name insert rejected without overwrite; non-blocking concurrency test proving `insert`/`remove_by_name` and fast `/check` calls are unblocked while a slow (150ms) probe is awaiting.
   - `Manual`, `Kick`, `DnsProbe`, `TcpProbe` (syntactic validation + live async listener connect), `HttpProbe` (ephemeral HTTP server 200/500/custom codes/timeout).
   - `CustomProbe`: null `name`, null `check_cb`, invalid UTF-8 `name` (verify `free_state_cb` NOT called on errors); null `free_state_cb`; `1`/`0`/`-1` check return handling; early `probe_custom_free` retains shared state until boxed clone drops (`free_state_cb` called exactly once).
   - Live HTTP integration tests: FFI `CustomProbe` toggling `/hams/ready` `200 ↔ 503` even after early `probe_custom_free`, then releasing state on `hams_free`; blocking `CustomProbe` (100ms) isolated on `spawn_blocking` without stalling `/hams/version`; consolidated async `HttpProbe` against live HaMS `/hams/version`.
2. **`hamsrs` Wrapper Tests**:
   - `ProbeCustom::new("...", closure)` toggling live HTTP `/hams/alive` `200 ↔ 503`.
   - Early `drop(custom_probe)` while registered in `Hams`: closure stays live inside `libhams`, then drops (`DropFlag == true`) once on `hams_alive_remove` / `drop(hams)`.
   - Panicking closure inside `ProbeCustom` caught cleanly (`503`, server stays responsive).
   - Interior-NUL name fails cleanly (`HamsError::NulError`) and drops closure cleanly.
   - `tests/send_sync.rs`: `ProbeCustom` multi-thread sharing check.
3. **Polyglot Samples**:
   - `sample-rust-static`: builds & tests cleanly.
   - `sample-c`: C11 `-Wall -Wextra -Werror` verifies `probe_custom_new` + early `probe_custom_free` + live HTTP `200/503` toggle + single destructor invocation on `hams_free`.
   - `sample-ts`: `npm test` + `npm start` verifies `CustomProbe` live HTTP `200/503` toggle and `/hams/alive_verbose`.
   - `sample-kotlin`: `mvn -B -o -s maven-settings.xml test` verifies JNA `CustomCheckCallback` + `CustomFreeCallback` live HTTP `200/503` toggle and single destructor call.
4. **Full Verification Gate**:
   - `cargo fmt --all -- --check`, `cargo build`, `env -u LD_LIBRARY_PATH cargo test`, `cargo clippy --all-targets`, `cargo doc --no-deps --document-private-items`, C/TS/Kotlin suites, and `cargo +nightly miri test` on FFI/probe paths where supported.
