# Spec 03: Safe Closure-Based Prometheus Metrics & Cross-Boundary FFI Last-Error Forwarding

- **Status**: `complete`
- **Derived From**: [C-ABI, FFI Ownership, Logging & HTTP Endpoint Contract](../architecture/c-abi-and-ffi-contract.md)
- **Related PRDs**: [Cross-Language C-API & Unified Host Logging Aggregation](../prds/c-api-and-logging-prd.md), [Safe Rust Consumer Wrapper (`hamsrs`)](../prds/hamsrs-prd.md)

## Objective

1. Export thread-local last-error retrieval functions (`hams_last_error_length`, `hams_last_error_message`, `hams_clear_last_error`) across the `libhams` C-ABI and forward those diagnostic strings automatically into typed `HamsError::FfiError(String)` values inside `hamsrs`.
2. Replace `hamsrs::Hams::register_prometheus`'s `unsafe` raw C callback signature with a safe, panic-contained, leak-free Rust closure API (`Fn() -> String + Send + Sync + 'static`), eliminating the last `unsafe` call site in `sample-rust-shared`.

---

## Scope & Concrete Requirements

### 1. Cross-Boundary Last-Error C-ABI Exports (`hams`)
Because `libhams` is dynamically linked as a `cdylib`, its `ffi_helpers::error_handling` thread-local state is isolated from host crates. `hams/src/lib.rs` must export three C-ABI functions (auto-exported into `hams.h` via `cbindgen`):
```rust
#[unsafe(no_mangle)]
pub extern "C" fn hams_last_error_length() -> libc::c_int

#[unsafe(no_mangle)]
pub unsafe extern "C" fn hams_last_error_message(
    buffer: *mut libc::c_char,
    length: libc::c_int,
) -> libc::c_int

#[unsafe(no_mangle)]
pub extern "C" fn hams_clear_last_error()
```
- `hams_last_error_length()` returns `0` if no error is set, or the UTF-8 byte length including trailing NUL terminator.
- `hams_last_error_message(buffer, length)` returns `-1` if `buffer` is null or `length` is too small, `0` if no error is set, or the number of bytes written (including trailing NUL).
- `hams_clear_last_error()` clears the thread-local error on the calling thread.
- **Ensure probe constructors populate last-error**: Update `probe_http_new` (`hams/src/probe/http.rs`), `probe_dns_new` (`hams/src/probe/dns.rs`), and `probe_tcp_new` (`hams/src/probe/tcp.rs`) to propagate `HamsError` via `?` inside `catch_panic!` (both for invalid UTF-8 inputs and invalid URL/address errors) so `ffi_helpers` records the real error message instead of silently returning `null_mut()`.

### 2. Automatic Last-Error Forwarding (`hamsrs`)
- Declare `hams_last_error_length`, `hams_last_error_message`, and `hams_clear_last_error` in `hamsrs/src/ffi/mod.rs`.
- Remove the unused `hams = { path = "../hams" }` and `ffi_helpers` dependencies from `hamsrs/Cargo.toml` so `hamsrs` links 100% dynamically against `libhams.so` rather than statically pulling probe symbols from `libhams.rlib` into a separate `LAST_ERROR` thread-local.
- Add `#[error("FFI Error: {0}")] FfiError(String)` and `#[error("Mutex lock poisoned")] PoisonError` to `hamsrs/src/hamserror.rs` (`HamsError`).
- Implement `pub(crate) fn last_ffi_error(fallback: impl Into<String>) -> HamsError` in `hamsrs/src/hamserror.rs`:
  1. Queries `ffi::hams_last_error_length()`.
  2. If `len > 0`, allocates `vec![0u8; len as usize]`, calls `ffi::hams_last_error_message(...)`, and calls `ffi::hams_clear_last_error()`.
  3. Converts the buffer (excluding trailing NUL) to UTF-8 and returns `HamsError::FfiError(msg)`.
  4. If `len <= 0` (no FFI error set, e.g., duplicate probe insert returning `0`), returns `HamsError::Message(fallback.into())`.
- Update all FFI error return sites in `hamsrs/src/lib.rs`, `hamsrs/src/hams/mod.rs`, and `hamsrs/src/probes/{manual,kick,http,dns,tcp}.rs` to construct errors via `last_ffi_error(...)`, and clear stale thread-local errors before boolean-return insert/remove operations so prior unrelated errors cannot leak into duplicate-probe errors.

### 3. Safe Closure-Based `Hams::register_prometheus` (`hamsrs`)
- Replace `pub unsafe fn register_prometheus(...)` on `hamsrs::Hams` with a safe closure API:
  ```rust
  pub fn register_prometheus<F>(&self, cb: F) -> Result<(), HamsError>
  where
      F: Fn() -> String + Send + Sync + 'static,
  ```
- **Memory & Concurrency Invariants**:
  - Store `prometheus_cb: Mutex<Option<*mut PrometheusCallback>>` on `hamsrs::Hams`, where `type PrometheusCallback = Box<dyn Fn() -> String + Send + Sync + 'static>;`.
  - Lock `self.prometheus_cb` during `register_prometheus` and `deregister_prometheus` to prevent races across `&self`.
  - In `register_prometheus`, register the new callback with `ffi::hams_register_prometheus` **before** freeing any previously registered closure pointer (since `libhams` swaps under its own `prometheus_cb` mutex, no scrape can still touch the old closure once `hams_register_prometheus` returns). If registration fails, immediately free the newly boxed closure and leave the previous one intact.
  - In `deregister_prometheus`, call `ffi::hams_deregister_prometheus` **before** dropping the boxed closure.
  - In `Drop for Hams`, call `ffi::hams_deregister_prometheus(self.c)` before `ffi::hams_free(self.c)`, then drop any stored closure box so dropping `Hams` without explicit deregistration never leaks.
  - The internal `extern "C"` trampoline (`c_prometheus_cb`) MUST catch panics via `std::panic::catch_unwind` and handle interior NUL bytes in the returned `String` cleanly (logging an error and returning `std::ptr::null_mut()` rather than unwinding across FFI).
- Update `sample-rust-shared` (`sample-rust-shared/src/main.rs`) to use the safe closure API with zero `unsafe` blocks, and remove unused raw C callback boilerplate (`sample-rust-shared/src/sample.rs`).

---

## Test Strategy (Strict TDD)

### 1. Core `hams` C-API Tests (`hams/src/lib.rs`)
- **`hams_last_error_c_api_roundtrip`**: Trigger an error (e.g., invalid address in `hams_new`), verify `hams_last_error_length() > 0`, verify `hams_last_error_message` returns `-1` for null buffer or undersized buffer, reads full UTF-8 message into a properly sized buffer, and verify `hams_clear_last_error()` resets length to `0`.
- **`probe_http_new_invalid_url_sets_last_error`**: Call `probe_http_new` with an invalid URL, assert `null_mut()` AND `hams_last_error_length() > 0` containing `"Invalid URL"`.
- **`probe_tcp_new_invalid_addr_sets_last_error`**: Call `probe_tcp_new` with an invalid address, assert `null_mut()` AND `hams_last_error_length() > 0` containing `"Invalid address"`.

### 2. Safe Rust Wrapper Tests (`hamsrs`)
- **`test_ffi_error_forwarded_for_invalid_http_url`**: `ProbeHttp::new("bad", "not a url", None)` returns `Err(HamsError::FfiError(msg))` where `msg` contains `"Invalid URL"`.
- **`test_ffi_error_forwarded_for_invalid_tcp_addr`**: `ProbeTcp::new("bad", "invalid_addr", 100)` returns `Err(HamsError::FfiError(msg))` where `msg` contains `"Invalid address"`.
- **`test_ffi_error_forwarded_on_double_start`**: Second `hams.start()` returns `Err(HamsError::FfiError(msg))` where `msg` contains `"AlreadyRunning"`.
- **`test_prometheus_safe_closure_lifecycle`**:
  - Start `Hams` on a test port, register a closure capturing shared state (`Arc<AtomicUsize>`), scrape `GET /hams/metrics` and verify response body & counter increment.
  - Re-register a second closure, verify the first closure's `Drop` ran (via a drop-flag `Arc<AtomicBool>`) and `GET /hams/metrics` serves the new closure's output.
  - Deregister metrics, verify the second closure's `Drop` ran and `GET /hams/metrics` returns `"No metrics registered"`.
  - Register a third closure, stop and drop `Hams` without explicit deregistration, and verify the third closure's `Drop` ran cleanly (proving zero leak on `Drop`).
- **`test_prometheus_closure_panic_and_nul_safety`**: Verify a closure that panics or returns an interior NUL byte does not crash the server and degrades cleanly on `GET /hams/metrics`.

### 3. Per-Spec Verification Gate
- Build `libhams.so`, stage `target/lib/libhams.so`, verify `hams/target/hams.h` exports `hams_last_error_length`, `hams_last_error_message`, and `hams_clear_last_error`.
- Run `cargo build`, `cargo test`, `cargo fmt --all -- --check`, `cargo clippy --all-targets`, and `cargo doc --no-deps --document-private-items`.
