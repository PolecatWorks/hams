# Spec 06: Graceful Traffic-Drain State, At-Most-Once Shutdown, & Synchronous Startup Bind Verification

- **Status**: `complete`
- **Derived From**: [HaMS Core PRD](../prds/hams-prd.md), [Safe Rust Wrapper (`hamsrs`) PRD](../prds/hamsrs-prd.md), [C-ABI, FFI Ownership, Logging & HTTP Endpoint Contract](../architecture/c-abi-and-ffi-contract.md)

## Objective

1. Implement a clean 3-state HaMS lifecycle (`Stopped` → `Running` → `Draining` → `Stopped`) that matches real Kubernetes pod termination semantics:
   - `preStop` (`GET`/`POST /hams/shutdown`), Unix termination signals (`SIGTERM`, `SIGINT`, `SIGQUIT`, `SIGHUP`), or programmatic `drain()` / `hams_drain()` transition HaMS into **`Draining`** without tearing down the operational HTTP server prematurely.
   - While **`Draining`**, `/hams/ready` and `/hams/ready_verbose` immediately return **`503 Service Unavailable`** (with a synthetic `{"name":"draining","valid":false}` detail on `ready_verbose`), while `/hams/alive`, `/hams/metrics`, and `/hams/version` remain active so Kubernetes removes the pod from service endpoints without killing in-flight work.
   - The host shutdown callback is invoked **at most once** per start/stop lifecycle, preventing duplicate callbacks when both `preStop` and `SIGTERM` fire.
   - Calling `stop()` / `hams_stop()` succeeds cleanly from **both** `Running` and `Draining` (fixing the bug where `SIGTERM` previously cancelled the internal token early and caused `stop()` to fail with `HamsError::NotRunning`).
2. Make `start()` / `hams_start()` **synchronously verify** preflight checks, startup tasks, and TCP socket binding (`tokio::net::TcpListener::bind` + `warp::serve(api).incoming(listener)`) before returning, surfacing bind errors (`EADDRINUSE`, permission errors) and startup-gate failures immediately with zero leaked threads.
3. Expose bound port introspection (`bound_address()` / `bound_port()` / `hams_bound_port()`) so callers configuring `:0` (OS-assigned ephemeral port) can query the bound port immediately after `start()` returns.
4. Expose safe wrappers in `hamsrs` (`drain`, `is_draining`, `bound_port`) and update C, TypeScript, and Kotlin integration tests to verify `:0` dynamic binding and graceful drain behavior end-to-end.

---

## Architecture & Lifecycle Diagrams

### 3-State Lifecycle Machine

```mermaid
stateDiagram-v2
    [*] --> Stopped
    Stopped --> Running: start() [preflights + startup_tasks + TcpListener::bind succeed]
    Stopped --> Stopped: start() fails [returns Err synchronously, joins thread, clears state]
    Running --> Draining: /hams/shutdown, OS signal, or drain() [draining=true, shutdown_cb once]
    Draining --> Draining: duplicate /hams/shutdown, OS signal, or drain() [idempotent no-op]
    Draining --> Stopped: stop() [cancels server token, runs shutdown_tasks & checks, joins thread]
    Running --> Stopped: stop() [sets draining=true, shutdown_cb once, cancels server, runs tasks, joins]
```

### Synchronous Bind & Graceful Drain Sequence

```mermaid
sequenceDiagram
    participant Host as Host Process (Rust / C / TS / Kotlin)
    participant Hams as Hams Handle (Main Thread)
    participant BG as Background Tokio Thread
    participant K8s as Kubernetes Kubelet

    Host->>Hams: start() / hams_start()
    Hams->>BG: spawn(start_async, startup_tx)
    BG->>BG: run preflights & startup_tasks
    BG->>BG: TcpListener::bind(address) -> local_addr()
    alt Startup Gate or Bind Fails
        BG-->>Hams: startup_tx.send(Err(e))
        Hams->>BG: thread.join() & reset Stopped
        Hams-->>Host: Err(e) / FFIEnum error + last_error
    else Bind Succeeds
        BG->>BG: store bound_address & spawn warp::serve().incoming(listener)
        BG-->>Hams: startup_tx.send(Ok(bound_addr))
        Hams-->>Host: Ok(()) / FFIEnum::Success (1)
    end

    Host->>Hams: bound_port() / hams_bound_port()
    Hams-->>Host: actual bound TCP port (e.g. 41235)

    K8s->>BG: GET /hams/shutdown (preStop) or SIGTERM
    BG->>BG: trigger_drain() -> draining=true, shutdown_cb() once
    BG-->>Host: shutdown_cb cancels host CancellationToken
    K8s->>BG: GET /hams/ready
    BG-->>K8s: 503 Service Unavailable ({"name":"ready","valid":false})
    K8s->>BG: GET /hams/alive
    BG-->>K8s: 200 OK ({"name":"alive","valid":true})

    Host->>Host: drain in-flight business traffic
    Host->>Hams: stop() / hams_stop()
    Hams->>BG: cancel stop_token
    BG->>BG: graceful Warp shutdown -> shutdown_tasks -> shutdowns check
    Hams->>BG: thread.join() & reset bound_address=None, draining=false
    Hams-->>Host: Ok(()) / FFIEnum::Success (1)
```

---

## Concrete Engineering Specification

### 1. Core `Hams` State & Methods (`hams/src/hams/mod.rs`)
- Add shared atomic/synchronized runtime state on `Hams`:
  - `bound_address: Arc<Mutex<Option<SocketAddr>>>` — populated immediately after `TcpListener::bind` succeeds, cleared back to `None` on startup failure or after `stop()` joins.
  - `draining: Arc<AtomicBool>` — `false` while `Stopped`/`Running`, `true` while `Draining`.
  - `shutdown_triggered: Arc<AtomicBool>` — ensures `call_shutdown_callback` fires **at most once** per start/stop lifecycle via `compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)`.
- **Lifecycle detection**:
  - Track active execution via `self.thread_jh.lock()?.is_some()` (rather than checking `self.cancellation_token.is_cancelled()`), avoiding the bug where signals invalidated `stop()`.
  - Keep `self.cancellation_token` strictly as the **internal stop token** used by `stop()` to terminate the background server and Tokio loop.
- **Synchronous `start(&mut self) -> Result<(), HamsError>`**:
  1. Check `if self.thread_jh.lock()?.is_some() { return Err(HamsError::AlreadyRunning); }`.
  2. Reset `self.draining.store(false, Ordering::SeqCst)`, `self.shutdown_triggered.store(false, Ordering::SeqCst)`, `*self.bound_address.lock()? = None`, and create a fresh `CancellationToken::new()`.
  3. Create `let (startup_tx, startup_rx) = std::sync::mpsc::sync_channel::<Result<SocketAddr, HamsError>>(1);`.
  4. Spawn the background thread passing `startup_tx`.
  5. Inside `start_async`:
     - Run `self.preflights.check(...)` and `self.run_tasks(&self.startup_tasks, "Startup")`. On failure, send `Err(e)` via `startup_tx` and return `Err(e)`.
     - Bind via `tokio::net::TcpListener::bind(self.address).await` and resolve `let bound_addr = listener.local_addr()?`. On failure, send `Err(HamsError::IoError(e))` via `startup_tx` and return.
     - Store `Some(bound_addr)` into `self.bound_address`.
     - Register Unix signal listeners (`SIGTERM`, `SIGQUIT`, `SIGHUP`, plus `ctrl_c()`).
     - Spawn `warp::serve(api).incoming(listener).graceful(ct.cancelled_owned()).run()`.
     - Send `Ok(bound_addr)` via `startup_tx`.
     - Loop waiting on signals OR `ct.cancelled()` OR `hams_webservice` exit:
       - On `SIGTERM`, `SIGINT` (`ctrl_c`), `SIGQUIT`, or `SIGHUP`: call `self.trigger_drain()` (sets `draining = true`, fires `shutdown_cb` at most once) and **keep waiting on `ct.cancelled()`** so the operational HTTP server continues serving `/hams/ready` (`503`) and `/hams/alive` (`200`) until the host calls `stop()`!
       - On `ct.cancelled()` (from `stop()`): break loop, await graceful Warp server completion, trigger `self.trigger_drain()` (idempotent if already drained), run `shutdown_tasks` and `shutdowns` checks, and return `Ok(())`.
  6. Back on the calling thread in `start()`:
     - Wait on `startup_rx.recv()`:
       - `Ok(Ok(_bound_addr))`: store `Some(thread_hams)` in `self.thread_jh`, return `Ok(())`.
       - `Ok(Err(e))`: join `thread_hams` (ignoring inner duplicate error), cancel `self.cancellation_token`, reset `bound_address`/`draining`/`shutdown_triggered`, and return `Err(e)`.
       - `Err(_recv_err)`: thread panicked before sending; join `thread_hams`, reset state, return `Err(HamsError::JoinError2)`.
- **Drain & Introspection Methods on `Hams`**:
  - `pub fn drain(&self) -> Result<(), HamsError>`: returns `Err(HamsError::NotRunning)` if `self.thread_jh.lock()?.is_none()`, otherwise invokes `self.trigger_drain()`.
  - `pub fn is_draining(&self) -> bool`: returns `self.draining.load(Ordering::SeqCst)`.
  - `pub fn bound_address(&self) -> Option<SocketAddr>`: returns `*self.bound_address.lock().ok()?`.
  - `pub fn bound_port(&self) -> Option<u16>`: returns `self.bound_address().map(|a| a.port())`.
  - `pub(crate) fn trigger_drain(&self) -> Result<(), HamsError>`: sets `self.draining.store(true, Ordering::SeqCst)`; if `self.shutdown_triggered.compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst).is_ok()`, calls `Hams::call_shutdown_callback(...)`.
- **`stop(&mut self) -> Result<(), HamsError>`**:
  - Takes `thread` from `self.thread_jh.lock()?.take().ok_or(HamsError::NotRunning)?`.
  - Cancels `self.cancellation_token`.
  - Joins `thread`.
  - Clears `*self.bound_address.lock()? = None`, `self.draining.store(false, Ordering::SeqCst)`, `self.shutdown_triggered.store(false, Ordering::SeqCst)`.
  - Returns the thread's `Result<(), HamsError>`.
- **Safe `Drop` / `hams_free` cleanup**:
  - In `hams_free`, if a running/draining `Hams` is freed without prior `hams_stop`, call `let _ = hams.stop();` before dropping so no background thread or bound TCP socket leaks.

### 2. HTTP Operational Endpoints (`hams/src/hams/webservice.rs`)
- **`GET /hams/ready`**:
  - Evaluates `hams.ready.check(SystemTime::now()).await`; if `hams.is_draining()`, forces `health_check.valid = false` and returns `503 Service Unavailable`.
- **`GET /hams/ready_verbose`**:
  - Evaluates `hams.ready.check_verbose(SystemTime::now()).await`; if `hams.is_draining()`, forces `health_check.valid = false`, appends `HealthProbeResult { name: "draining".to_string(), valid: false }` to `details`, and returns `503 Service Unavailable`.
- **`GET /hams/alive` & `/hams/alive_verbose`**:
  - Unchanged during `Draining` (continues returning `200 OK` if alive probes pass).
- **`GET` / `POST /hams/shutdown`**:
  - Calls `hams.trigger_drain().map_err(warp::reject::custom)?` (transitions `Running → Draining`, invokes `shutdown_cb` at most once), then returns the `version(hams).await` JSON payload (`200 OK`).

### 3. C-ABI Exports (`hams/src/lib.rs` & generated `hams/target/hams.h`)
- Update `hams_start(ptr: *mut Hams) -> i32`:
  - Replace `.expect("Start HaMS")` with explicit `match`:
    - `Ok(())` → `FFIEnum::Success as i32` (`1`)
    - `Err(HamsError::AlreadyRunning)` → `update_last_error(e)` and return `FFIEnum::AlreadyRunning as i32` (`-3`)
    - `Err(e)` → `Err(e.into())` (populates thread-local last error and returns `-1` via `catch_panic!`)
- Add three additive C-API functions:
  - `#[unsafe(no_mangle)] pub unsafe extern "C" fn hams_drain(ptr: *mut Hams) -> i32`
    - Null check (`0`), returns `1` on success, `-4` (`NotRunning`) if stopped (with last error set), `-1` on other error.
  - `#[unsafe(no_mangle)] pub unsafe extern "C" fn hams_is_draining(ptr: *mut Hams) -> i32`
    - Null check (`-1`), returns `1` if draining, `0` if not draining.
  - `#[unsafe(no_mangle)] pub unsafe extern "C" fn hams_bound_port(ptr: *mut Hams) -> i32`
    - Null check (`-1`), returns `port as i32` (`1..=65535`) when bound, `0` when stopped/unbound.

### 4. Safe Rust Wrapper (`hamsrs`)
- Declare `hams_drain`, `hams_is_draining`, `hams_bound_port` in `hamsrs/src/ffi/mod.rs`.
- Expose on `hamsrs::Hams`:
  - `pub fn drain(&self) -> Result<(), HamsError>`
  - `pub fn is_draining(&self) -> Result<bool, HamsError>`
  - `pub fn bound_port(&self) -> Result<Option<u16>, HamsError>`
- Update `hamsrs::Hams::start(&self)` to map `FFIEnum::AlreadyRunning` (`-3`) and forward detailed FFI last-error strings on bind/startup-task failures via `last_ffi_error()`.

### 5. Polyglot Sample Updates (`sample-c`, `sample-ts`, `sample-kotlin`)
- Update `sample-c/hello.c`, `sample-ts/src/hams.ts` + `sample-ts/test/hams.test.ts`, and `sample-kotlin` (`hams.kt` + `HelloTest.kt`) to:
  - Bind `"127.0.0.1:0"` and discover the bound port via `hams_bound_port()` immediately after `hams_start()` (eliminating port hardcoding and `ServerSocket(0)` / `net.createServer()` TOCTOU port guessing!).
  - Verify graceful drain via `GET /hams/shutdown` or `hams_drain()`: assert `hams_is_draining() == 1`, `GET /hams/ready` returns `503`, `GET /hams/alive` stays `200`, and `hams_stop()` succeeds cleanly from `Draining` (returning `hams_bound_port() == 0` afterward).

---

## Test Strategy (Strict TDD)

1. **`hams` Unit & HTTP Integration Tests**:
   - **Synchronous bind failure**: Bind a `TcpListener` on `127.0.0.1:0`, start `Hams` on the same occupied address → assert `start()` returns `Err(HamsError::IoError(_))` synchronously, `bound_port()` is `None`, and subsequent `stop()` returns `Err(HamsError::NotRunning)`.
   - **Synchronous startup task failure**: Register a failing startup task (`Manual("fail", false)`, `retries: 1`) → assert `start()` returns `Err(...)` synchronously and leaves instance `Stopped`.
   - **Ephemeral `:0` bind & immediate availability**: Start `Hams` on `127.0.0.1:0` → assert `bound_port()` is `Some(port)` (`port > 0`) and an immediate HTTP `GET /hams/alive` succeeds on the first try without retry sleeps!
   - **Graceful drain via `/hams/shutdown` (`preStop`)**: Register a shutdown callback counter → start HaMS → verify `/hams/ready` is `200` and `is_draining() == false` → call `GET /hams/shutdown` twice → assert callback fired **exactly once**, `is_draining() == true`, `/hams/ready` returns `503`, `/hams/ready_verbose` returns `503` containing `{"name":"draining","valid":false}`, `/hams/alive` still returns `200`, `/hams/metrics` still returns `200` → call `stop()` → assert `Ok(())`, `bound_port() == None`, `is_draining() == false`.
   - **Programmatic `drain()` & double `start()`**: Verify `drain()` when stopped returns `NotRunning`, `drain()` when running triggers drain once, double `start()` returns `AlreadyRunning` without panicking, and `hams_free` on a running instance cleans up cleanly.
   - **FFI C-API boundary tests**: Test `hams_bound_port`, `hams_drain`, `hams_is_draining`, `hams_start` bind failure (`hams_last_error_message` populated), and null-pointer checks.
2. **`hamsrs` Wrapper Tests**:
   - Ephemeral `:0` bind + `bound_port()`, bind-conflict error forwarding (`HamsError::FfiError`), `drain()` + `is_draining()` + `CancellationToken` cancelled once, and clean `stop()` from `Draining`.
3. **Polyglot Integration Suites (C, TypeScript, Kotlin)**:
   - All three run end-to-end against `127.0.0.1:0` + `hams_bound_port()`, verify `/hams/shutdown` → `hams_is_draining() == 1` → `/hams/ready` `503` while `/hams/alive` `200`, and clean `hams_stop()`.
4. **Full Regression Gate**:
   - `cargo fmt --all -- --check`, `cargo build`, `env -u LD_LIBRARY_PATH cargo test`, `cargo clippy --all-targets`, `cargo doc --no-deps --document-private-items`, `sample-c`, `sample-ts` (`npm test`), and `sample-kotlin` (`mvn test`).
