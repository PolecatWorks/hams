# Spec 01: C-ABI / FFI Signature Alignment & Memory-Safety Fixes

- **Status**: `complete`
- **Derived From**: [C-ABI, FFI Ownership, Logging & HTTP Endpoint Contract](../architecture/c-abi-and-ffi-contract.md)
- **Related PRDs**: [Cross-Language C-API & Unified Host Logging Aggregation](../prds/c-api-and-logging-prd.md), [Safe Rust Consumer Wrapper (`hamsrs`)](../prds/hamsrs-prd.md)

## Objective

Eliminate all C-ABI signature mismatches, undefined-behavior memory bugs, and FFI return-code discrepancies across `hams`, `hamsrs`, and `sample-rust-shared` so that the Rust wrapper (`hamsrs`) matches the exported C-ABI of `libhams` exactly and handles all allocations and error codes safely.

---

## Scope & Concrete Requirements

### 1. `probe_manual_enable` Signature Alignment
- **Canonical Export (`hams/src/lib.rs`)**:
  ```rust
  pub unsafe extern "C" fn probe_manual_enable(ptr: *mut Manual) -> i32
  ```
- **Fix in `hamsrs`**:
  - Remove the spurious `valid: bool` parameter from `hamsrs/src/ffi/mod.rs`:
    ```rust
    pub fn probe_manual_enable(probe: *mut ManualProbe) -> i32;
    ```
  - Update `hamsrs/src/probes/manual.rs` (`ProbeManualInner::enable`) to invoke `ffi::probe_manual_enable(self.c)`.

### 2. `probe_kick_new` Type & Unit Alignment (`margin_secs: c_int`)
- **Canonical Export (`hams/src/lib.rs`)**:
  ```rust
  pub unsafe extern "C" fn probe_kick_new(
      name: *const libc::c_char,
      margin_secs: c_int,
  ) -> *mut Kick
  ```
- **Fix in `hams`**:
  - Validate `margin_secs >= 0` before constructing `Duration::from_secs(margin_secs as u64)`. If `margin_secs < 0`, update thread-local last error with `HamsError::Message(...)` and return `std::ptr::null_mut()`.
  - Replace `.unwrap()` on `CStr::from_ptr(name).to_str()` with `?` (`HamsError::from`) so invalid UTF-8 sets last error and returns `null_mut()` cleanly.
- **Fix in `hamsrs`**:
  - Align `hamsrs/src/ffi/mod.rs`:
    ```rust
    pub fn probe_kick_new(name: *const libc::c_char, margin_secs: libc::c_int) -> *mut KickProbe;
    ```
  - Update `hamsrs/src/probes/kick.rs` (`ProbeKickInner::new`) to pass `margin.as_secs().try_into()?` instead of `margin.as_millis().try_into()?` so a `Duration::from_secs(1)` watchdog margin is actually 1 second rather than 1000 seconds.

### 3. `hams_version` & `hams_version_free` Pointer Mutability Alignment
- **Canonical Exports (`hams/src/lib.rs`)**:
  - `hams_version() -> *mut libc::c_char` (returns an owned `CString::into_raw()` pointer that the caller must free).
  - `hams_version_free(ptr: *mut libc::c_char)` (reclaims `CString::from_raw(ptr)` when non-null).
- **Fix in `hamsrs`**:
  - Align `hamsrs/src/ffi/mod.rs` to `*mut libc::c_char` for both `hams_version` and `hams_version_free`.
  - Keep `hamsrs::hams_version() -> String` safe and free the returned pointer via `ffi::hams_version_free(c_str)`.

### 4. `hams_register_prometheus` Callback Return Mutability Alignment
- **Canonical Export (`hams/src/lib.rs`)**:
  ```rust
  pub unsafe extern "C" fn hams_register_prometheus(
      ptr: *mut Hams,
      my_cb: extern "C" fn(ptr: *const c_void) -> *mut libc::c_char,
      my_cb_free: extern "C" fn(*mut libc::c_char),
      state: *const c_void,
  ) -> i32
  ```
- **Fix in `hamsrs` & `sample-rust-shared`**:
  - Align `my_cb` return type from `*const libc::c_char` to `*mut libc::c_char` in `hamsrs/src/ffi/mod.rs`, `hamsrs/src/hams/mod.rs`, and `sample-rust-shared/src/sample.rs`.

### 5. `probe_free` Thin-Trait-Object Deallocation UB Fix (`hams/src/lib.rs`)
- `probe_*_boxed` creates `*mut BoxedHealthProbe<'static>` via `BoxedHealthProbe::into_raw() as *mut BoxedHealthProbe<'static>` (a thin-trait-object raw pointer, NOT a `Box<BoxedHealthProbe>`).
- **Fix in `hams/src/lib.rs`**:
  - Update `probe_free(ptr: *mut BoxedHealthProbe)` to reconstruct ownership with `BoxedHealthProbe::from_raw(ptr as *mut ())` instead of `Box::from_raw(ptr)`, matching `hams_*_insert` / `hams_*_remove`.

### 6. `probe_manual_new` Invalid UTF-8 Error Return UB Fix (`hams/src/lib.rs`)
- Currently `probe_manual_new` casts `e.into_ffi_enum_with_update() as u32 as *mut Manual`, returning a non-null garbage pointer on UTF-8 errors.
- **Fix in `hams/src/lib.rs`**:
  - On invalid UTF-8, record the error via `ffi_helpers::update_last_error(e)` (or `e.into_ffi_enum_with_update()`) and return `std::ptr::null_mut()`.

### 7. `hamsrs::Hams` `CancellationToken` Lifetime & Drop Safety
- `hamsrs/src/hams/mod.rs` currently leaks `Box::into_raw(ct_box)` passed to `hams_register_shutdown`, and leaks both `c` and `ct_box` if `hams_register_shutdown` fails.
- **Fix in `hamsrs/src/hams/mod.rs`**:
  - Store `ct_ptr: *mut CancellationToken` in `hamsrs::Hams`.
  - If `hams_register_shutdown` fails during `Hams::new`, immediately reclaim `Box::from_raw(ct_ptr)` and call `ffi::hams_free(c)` before returning `Err`.
  - In `Drop for Hams`:
    1. Call `ffi::hams_deregister_shutdown(self.c)` (serialized by `hams`'s `shutdown_cb` mutex so no concurrent or future callback can dereference `ct_ptr`).
    2. Call `ffi::hams_free(self.c)`.
    3. Reclaim `drop(Box::from_raw(self.ct_ptr))`.
  - Also correct the inverted ownership doc comment in `hamsrs/src/ffi/ffitraits.rs` (`Receiver does NOT own the pointer and must NOT free it`).

### 8. `FFIEnum` Parity & Return-Code Validation in `hamsrs`
- Add `AlreadyRunning = -3` and `NotRunning = -4` to `hamsrs/src/hamserror.rs` (`FFIEnum`) and typed `HamsError::AlreadyRunning` / `HamsError::NotRunning` variants.
- In `hamsrs/src/hams/mod.rs`, check `retval != FFIEnum::Success as i32` (mapping `FFIEnum::NotRunning` and `FFIEnum::AlreadyRunning` appropriately) instead of only `retval == 0` so negative `FFIEnum` codes (such as `hams_stop` returning `-4` when already stopped) are never misreported as `Ok(())`.

---

## Test Strategy (Strict TDD)

### 1. Core `hams` Unit & FFI Boundary Tests (`hams/src/lib.rs`)
- **`probe_free_boxed_probes`**: Allocate boxed probes via `probe_manual_boxed`, `probe_kick_boxed`, `probe_http_boxed`, `probe_dns_boxed`, `probe_tcp_boxed`, and free each directly via `probe_free` without crashing or leaking.
- **`probe_manual_new_invalid_utf8_returns_null`**: Pass invalid UTF-8 bytes to `probe_manual_new` and assert it returns `ptr::null_mut()` and populates `ffi_error_to_result()`.
- **`probe_kick_new_negative_margin_returns_null`**: Pass `-1` to `probe_kick_new` and assert it returns `ptr::null_mut()` and populates last error.
- **`hams_version_roundtrip`**: Call `hams_version()`, verify non-null UTF-8 string containing crate name and version, and free via `hams_version_free()`.

### 2. Safe Rust Wrapper Tests (`hamsrs`)
- **`ProbeManual::enable` round-trip**: Disable a `ProbeManual`, call `enable()`, and verify `check() == Ok(true)` (exercising the fixed 1-arg FFI signature).
- **`ProbeKick` real-time second expiration**: Create a `ProbeKick` with `Duration::from_secs(1)`, register it in `Hams::alive_insert`, start `Hams` on an ephemeral/test port, verify `/hams/alive` returns `200 OK` immediately and transitions to `503 Service Unavailable` after > 1 second without kicking (would previously stay `200 OK` for 1000 seconds!).
- **`Hams::stop` when not running**: Assert `hams.stop()` before `start()` (or after a prior `stop()`) returns `Err(HamsError::NotRunning)` rather than `Ok(())`.
- **`Hams::start` when already running**: Assert second `hams.start()` returns `Err(...)`.
- **`Hams` Drop & shutdown token cleanup**: Create, start, stop, and drop multiple `Hams` instances (as well as creating and dropping without starting) cleanly without panics or leaks.

### 3. Per-Spec Verification Gate
- Stage `target/lib/libhams.so` (`cargo build -p hams && mkdir -p target/lib && cp target/debug/libhams.so target/lib/libhams.so`).
- `cargo build` (full workspace including `sample-rust-shared` and `sample-rust-static`).
- `cargo test` (all workspace unit, doc, FFI, `Send + Sync`, and HTTP integration tests).
- `cargo fmt --all -- --check` and `cargo clippy --all-targets`.
- `cargo doc --no-deps --document-private-items`.
