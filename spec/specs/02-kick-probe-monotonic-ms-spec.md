# Spec 02: Millisecond Watchdog Interface & Monotonic Clock for Kick Probe

- **Status**: `complete`
- **Derived From**: [C-ABI, FFI Ownership, Logging & HTTP Endpoint Contract](../architecture/c-abi-and-ffi-contract.md)
- **Related PRDs**: [HaMS Core](../prds/hams-prd.md), [Cross-Language C-API & Unified Host Logging Aggregation](../prds/c-api-and-logging-prd.md), [Safe Rust Consumer Wrapper (`hamsrs`)](../prds/hamsrs-prd.md)

## Objective

Upgrade the Kick (watchdog) probe interface from signed integer seconds (`margin_secs: c_int`) and wall-clock `time_t` truncation to unsigned 64-bit milliseconds (`margin_ms: u64`) backed by a monotonic clock (`std::time::Instant`) internally—delivering sub-second fidelity, eliminating 1-second quantization jitter, protecting against NTP wall-clock jumps, and aligning with all other `u64` millisecond durations in the HaMS C-ABI (`probe_tcp_new`, `hams_startup_task_insert`, `hams_shutdown_task_insert`), without breaking the `HealthProbe::check` trait ABI.

---

## Scope & Concrete Requirements

### 1. Core `Kick` Probe Monotonic Millisecond Evaluation (`hams/src/probe/kick.rs`)
- Replace `latest: Arc<Mutex<time_t>>` with `latest: Arc<Mutex<Instant>>`, initialized to `Instant::now()` in `Kick::new`.
- `Kick::kick(&self)` updates `*self.latest.lock().unwrap() = Instant::now()`.
- Add a deterministic evaluation helper:
  ```rust
  pub(crate) fn check_at(&self, now: Instant) -> bool {
      now.saturating_duration_since(*self.latest.lock().unwrap()) < self.margin
  }
  ```
- `HealthProbe::check(&self, _time: time_t) -> c_int` delegates to `self.check_at(Instant::now()) as c_int`, preserving the existing `HealthProbe` FFI trait signature (`fn check(&self, time: time_t) -> c_int`).
- Zero margin (`Duration::ZERO`) evaluates to unhealthy (`false`), because `Duration::ZERO < Duration::ZERO` is `false`.

### 2. Core C-API Export (`hams/src/lib.rs`)
- Change `probe_kick_new` signature from `margin_secs: c_int` to `margin_ms: u64`:
  ```rust
  #[unsafe(no_mangle)]
  pub unsafe extern "C" fn probe_kick_new(
      name: *const libc::c_char,
      margin_ms: u64,
  ) -> *mut Kick
  ```
- Construct `Duration::from_millis(margin_ms)`.
- Preserve null-pointer defense (`ffi_helpers::null_pointer_check!(name)`), panic containment (`catch_panic!`), and UTF-8 error propagation (`CStr::from_ptr(name).to_str().map_err(HamsError::from)?`).
- Generated `hams.h` exports:
  ```c
  struct Kick *probe_kick_new(const char *name, uint64_t margin_ms);
  ```

### 3. Safe Rust Wrapper Alignment (`hamsrs`)
- Update `hamsrs/src/ffi/mod.rs`:
  ```rust
  pub fn probe_kick_new(name: *const libc::c_char, margin_ms: u64) -> *mut KickProbe;
  ```
- Update `hamsrs/src/probes/kick.rs` (`ProbeKickInner::new`):
  - Convert `let margin_ms: u64 = margin.as_millis().try_into()?;` and pass `margin_ms` to `ffi::probe_kick_new(c_name.as_ptr(), margin_ms)`.

---

## Test Strategy (Strict TDD)

### 1. Core `Kick` Unit Tests (`hams/src/probe/kick.rs`)
- **`test_kick_monotonic_ms_fidelity`**: Construct `Kick::new("test", Duration::from_millis(150))`, read initial `Instant`, and verify via `check_at`:
  - `t + 0ms` → `true`
  - `t + 149ms` → `true`
  - `t + 150ms` → `false`
  - `t + 200ms` → `false`
  - Calling `kick()` resets the deadline so `check_at(Instant::now())` is `true`.
- **`test_kick_zero_margin_unhealthy`**: Verify `Kick::new("zero", Duration::ZERO)` returns `false` on `check_at(Instant::now())`.
- **`test_boxed_probe`**: Verify `BoxedHealthProbe` wrapping `Kick` with millisecond margin evaluates healthy via `HealthProbe::check`.

### 2. Core C-API FFI Tests (`hams/src/lib.rs`)
- **`probe_kick_new_subsecond_margin_ms`**: Create a Kick probe via `probe_kick_new(name, 150)`, verify it is healthy immediately, expires after ~250 ms, and becomes healthy again after `probe_kick_kick`.
- **`probe_kick_new_invalid_utf8_returns_null`**: Pass invalid UTF-8 bytes to `probe_kick_new`, assert `null_mut()` and populated last error.
- Update existing `probe_kick_create_free` and `probe_free_releases_boxed_probes` calls to pass millisecond margins.

### 3. Safe Rust Wrapper Integration Test (`hamsrs/src/probes/kick.rs`)
- **`test_probe_kick_expires_in_ms`**: Create `ProbeKick::new("kick_200ms", Duration::from_millis(200))`, register in `Hams::alive_insert`, start `Hams`, verify `GET /hams/alive` returns `200 OK` immediately after `kick()`, transitions to `503 Service Unavailable` after sleeping `350 ms`, and returns `200 OK` again after `kick()`.

### 4. Per-Spec Verification Gate
- Build `libhams.so`, stage `target/lib/libhams.so`, verify `hams/target/hams.h` declares `uint64_t margin_ms`.
- Run `cargo build`, `cargo test`, `cargo fmt --all -- --check`, `cargo clippy --all-targets`, and `cargo doc --no-deps --document-private-items`.
