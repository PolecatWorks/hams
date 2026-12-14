# Spec 12: Kubernetes-Aware Secret Directory Watcher (`hams::watcher`) & Built-In Metrics Integration

- **Status**: `complete`
- **Derived From**: [HaMS Core PRD](../prds/hams-prd.md) & Canonical Ecosystem Contract (`PolecatWorks/Graphrag` `spec/architecture/secret-hot-reload-contract.md`)

---

## 1. Objective & Operational Outcomes

Provide a reusable, Kubernetes-aware secret directory watcher (`hams::watcher`) inside `hams` and integrate its lifecycle and Prometheus 0.0.4 telemetry directly into `Hams` (built on the Axum 0.8 + `hams::hams::metrics` architecture introduced in Specs 06–11):

1. **Zero Hardcoded Operational Defaults (Fail-Fast Boot)**: `SecretWatcherConfig` requires the parent application to explicitly provide all six fields (`name`, `watch_dir`, `debounce`, `poll_interval`, `max_walk_depth`, `transient_retry_delay`). `SecretWatcher::new(config)` validates every field fail-fast and computes the baseline SHA-256 `SecretSnapshot` (`generation = 0`) before HaMS binds or starts.
2. **Kubernetes `..data` Atomic Symlink Swap Detection**: Detects kubelet updates to directory-mounted `Secret` / `projected` volumes (atomic `rename("..data_tmp", "..data")`) as well as direct file edits in local development.
3. **Debouncing, Fallback Polling & Content-Addressable Filtering**: Combines OS `notify` events with caller-configured `debounce` and periodic `poll_interval`, publishing on `tokio::sync::watch` only when the deterministic SHA-256 digest over sorted `(relative_path, raw_bytes.trim_ascii())` changes.
4. **Zero Secret Leakage**: Logs, errors, and Prometheus metrics never contain secret file contents (only `watcher` name, `generation`, `file_count`, and the 8-char lowercase hex prefix of `digest_sha256`).
5. **Runtime Isolation Boundary**: `SecretWatcher` executes only local filesystem scanning (`spawn_blocking`) and publishes `SecretSnapshot` via `tokio::sync::watch`; consumer applications run network-heavy credential probes (`PgPool::set_connect_options`, `ArcSwap<LlmClient>`, `M2mTokenClient`) on their own Tokio runtime so `/hams/alive` and `/hams/ready` never stall.
6. **HaMS Lifecycle & Built-In Prometheus Integration**:
   - `Hams::register_secret_watcher(&mut self, watcher)` registers watchers before `Hams::start()` (returning `HamsError::AlreadyRunning` if called while running).
   - `Hams::start_async` spawns registered watchers after startup gates, listener bind, and signal handler registration succeed, and drains all watcher tasks cleanly on `CancellationToken` cancellation.
   - `Hams::render_builtin_metrics() -> Result<String, HamsError>` registers `hams_draining`, `hams_probe_*`, and `hams_secret_watcher_*` into a unified `prometheus::Registry` and encodes via `prometheus::TextEncoder` (zero hand-built `writeln!` output), propagating any lock or encoding error via `HamsError`.
   - Structured logging uses `tracing` (with `features = ["log", "release_max_level_info"]` so both Rust `tracing-subscriber` hosts and FFI `ffi-log2` callers receive all events).
7. **Unified Workspace Versioning**: `hams/Cargo.toml` preserves `version.workspace = true` (per Spec 10); version bumps to `0.4.0` are executed via `scripts/bump-version.sh 0.4.0`.

---

## 2. Lifecycle & Threading Architecture

```mermaid
flowchart TD
    New["SecretWatcher::new(config)"] --> Validate{"All 6 config fields valid?"}
    Validate -->|No| Err["Return Err(WatcherError)"]
    Validate -->|Yes| Baseline["Compute initial SecretSnapshot (gen=0)"]
    Baseline --> Reg["hams.register_secret_watcher(watcher)"]
    Reg --> Start["Hams::start() (preflights -> bind -> signals -> spawn watchers)"]
    Start --> Loop{"tokio::select!"}
    Loop -->|notify event on watch_dir| Debounce["Wait config.debounce\n(drain burst events)"]
    Loop -->|poll_interval tick| Rescan["spawn_blocking: compute_directory_digest"]
    Debounce --> Rescan
    Rescan --> Diff{"digest_sha256 changed?"}
    Diff -->|No| Loop
    Diff -->|Yes| Publish["generation += 1\nchanges_total += 1\nwatch::Sender::send_replace(snapshot)"]
    Publish -->|"App Runtime: rx.changed().await"| Consumer["App probes & swaps credentials\nhandle.record_reload_result(res)?"]
    Consumer --> Metrics["Hams::render_builtin_metrics()?\n(prometheus::Registry + TextEncoder)\n-> GET /hams/metrics"]
    Loop -->|ct.cancelled()| Stop["Drop notify watcher & exit cleanly"]
```

---

## 3. Public API & Module Layout

- `hams/src/watcher/snapshot.rs`: `compute_directory_digest(watch_dir, max_walk_depth, transient_retry_delay)` and `format_digest_prefix(&[u8; 32])`.
  - Skips entries starting with `".."` (`..data`, `..data_tmp`, `..YYYY_MM_DD_*`), follows logical symlinks (`persistence -> ..data/persistence`), tracks canonicalized directories in a `HashSet<PathBuf>` up to `max_walk_depth`, retries once after `transient_retry_delay` on transient `io::ErrorKind::NotFound`, and trims ASCII whitespace before SHA-256 hashing.
- `hams/src/watcher/mod.rs`:
  - `WatcherError` (`EmptyName`, `InvalidWatchDir`, `ZeroDebounce`, `ZeroPollInterval`, `ZeroMaxWalkDepth`, `ZeroTransientRetryDelay`, `ScanFailed`, `NotifyInit`, `SystemTime`, `Metrics`, `IntegerConversion`, `TaskJoin`) wrapped transparently by `HamsError::Watcher(#[from] WatcherError)` and mapped in Axum `IntoResponse`.
  - `SecretWatcherConfig { name, watch_dir, debounce, poll_interval, max_walk_depth, transient_retry_delay }` with `validate() -> Result<(), WatcherError>`.
  - `SecretSnapshot { generation, digest_sha256, file_count, observed_at }` with `digest_prefix()`.
  - `WatcherMetricsSnapshot`, `SecretWatcherHandle` (`subscribe`, `latest`, `record_reload_result<E: std::error::Error>(Result<(), E>) -> Result<(), WatcherError>`, `metrics`, `render_prometheus() -> Result<String, WatcherError>`), and `SecretWatcher` (`new`, `handle`, `subscribe`, `run`).
- `hams/src/hams/metrics.rs` & `hams/src/hams/mod.rs`: `prometheus::Registry` + `TextEncoder` encoding for all built-in probe, drain, and secret watcher metrics; `Hams::register_secret_watcher`, watcher supervision in `start_async`, and `Hams::render_builtin_metrics() -> Result<String, HamsError>`.

---

## 4. Test & Quality Verification Strategy

- **Unit Tests (`hams/src/watcher/mod.rs` & `hams/src/hams/metrics.rs`)**:
  - Fail-fast config validation for all 6 error conditions.
  - Caller-configured `max_walk_depth` traversal bounding.
  - Deterministic SHA-256 hashing with newline trimming and `..*` skip while following logical symlinks.
  - Symlink cycle termination guard.
  - Live Kubernetes `..data` atomic symlink swap (`rename("..data_tmp", "..data")`) detection and prompt `CancellationToken` shutdown.
  - Direct file edit detection and no-op rewrite suppression.
  - Typed `record_reload_result` with custom `thiserror::Error` enum, `prometheus::TextEncoder` family grouping & deterministic sorting, and zero secret leakage assertion.
- **HTTP Integration Tests (`hams/tests/integration_tests.rs`)**:
  - Ephemeral-port (`127.0.0.1:0` + `hams.bound_port()`) live HaMS supervision + atomic `..data` swap + `AlreadyRunning` guard + `GET /hams/metrics` containing `hams_draining`, host callback metrics, and `hams_secret_watcher_*` with zero secret leakage.
  - Standalone watcher metrics on `GET /hams/metrics` without a custom Prometheus callback.
- **CI Quality Gates (`.github/workflows/rust.yml`)**:
  - `cargo fmt --all -- --check`
  - `cargo clippy --workspace --all-targets -- -D warnings`
  - `RUSTDOCFLAGS="-D warnings" cargo doc --workspace --no-deps --document-private-items`
  - `LD_LIBRARY_PATH=$PWD/target/lib cargo test --workspace`
  - `gcc -std=c11 -Wall -Wextra -Werror sample-c/hello.c ...` + polyglot SDK verification.
