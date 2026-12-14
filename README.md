# HaMS: Health and Monitoring System

[![Rust](https://github.com/PolecatWorks/hams/actions/workflows/rust.yml/badge.svg)](https://github.com/PolecatWorks/hams/actions/workflows/rust.yml)
[![backend Docker](https://github.com/PolecatWorks/hams/actions/workflows/docker-publish.yml/badge.svg)](https://github.com/PolecatWorks/hams/actions/workflows/docker-publish.yml)
[![Release SDK Artifacts](https://github.com/PolecatWorks/hams/actions/workflows/release.yml/badge.svg)](https://github.com/PolecatWorks/hams/actions/workflows/release.yml)

**HaMS (Health and Monitoring System)** is a reusable native shared library (`libhams.so` / `libhams.dylib`) written in Rust that provides standardized Kubernetes operational capabilities—startup, liveness, and readiness health probes, graceful traffic-drain and signal handling, unified cross-FFI host logging, and Prometheus metrics exposition—through a stable C-ABI (`extern "C"`), paired with an ergonomic, 100% safe Rust wrapper (`hamsrs`).

---

## Repository Layout

| Component | Description |
| :--- | :--- |
| [`hams/`](./hams) | Core library compiled as both `cdylib` (`libhams.so` / `libhams.dylib`) and `rlib`. Emits `hams.h` (`cbindgen`) and relocatable `hams.pc` (`pkg-config`) during build. |
| [`hamsrs/`](./hamsrs) | Safe, RAII, `Send + Sync` Rust wrapper crate dynamically linked against `libhams` with zero raw pointers exposed in its public API. |
| [`ffi-log2/`](./ffi-log2) | Cross-ABI logging bridge forwarding internal `libhams` `log` records into the host process's logger (`hams_logger_init`). Emits `ffi-log2.h`. |
| [`sample-rust-shared/`](./sample-rust-shared) | Reference Rust microservice consuming `hamsrs` + `ffi-log2` with YAML configuration (`figment`) and `clap` CLI (`start`, `validate`, `test`). |
| [`sample-rust-static/`](./sample-rust-static) | Reference Rust microservice consuming `hams` directly as an `rlib`. |
| [`sample-c/`](./sample-c) | Reference C11 consumer compiling against `hams.pc` (`pkg-config`) and exercising probes, custom callbacks, FFI error diagnostics, and Prometheus exposition. |
| [`sample-ts/`](./sample-ts) | Reference Node.js 22 / TypeScript 5 consumer binding `libhams` via `koffi`. |
| [`sample-kotlin/`](./sample-kotlin) | Reference Kotlin 2 / JDK 21 consumer binding `libhams` via JNA. |
| [`helm/hams-sample/`](./helm/hams-sample) | Reference Kubernetes Helm chart configuring `startupProbe`, `livenessProbe`, `readinessProbe`, `preStop` drain hook, and config-validation `initContainer`. |
| [`spec/`](./spec) | Product Requirements ([`spec/prds/`](./spec/prds/README.md)), Architecture & ABI Contracts ([`spec/architecture/`](./spec/architecture/README.md)), and TDD Build Specs ([`spec/specs/`](./spec/specs/README.md)). |

---

## Architecture & Lifecycle

```mermaid
flowchart TD
    K8s["Kubernetes Kubelet / Prometheus"]

    subgraph HostProcess["Host Application Process (Rust, C/C++, Node.js/TS, Kotlin/JVM, Python, Go)"]
        HostApp["Host Application & Logger"]

        subgraph LibHams["libhams (Isolated Background Tokio Runtime)"]
            CABI["Stable C-ABI (hams.h + ffi-log2.h)"]
            Lifecycle["3-State Lifecycle\nStopped -> Running -> Draining -> Stopped\n+ OS Signal Handlers (INT/TERM/QUIT/HUP)"]
            Server["Embedded Axum 0.8 HTTP Server\n(/hams/*)"]
            Registry["Tiered Probe Registry (alive / ready / startup)\nPer-Probe Timeouts + Single-Flight TTL Cache"]
            Metrics["Prometheus 0.0.4 Merger\nBuilt-in hams_draining & hams_probe_*\n+ Optional Host Callback"]
        end
    end

    HostApp -->|"FFI / hamsrs"| CABI
    LibHams -.->|"Unified Logs (ffi-log2)"| HostApp
    CABI --> Lifecycle & Registry & Metrics
    Server --> Lifecycle & Registry & Metrics

    K8s -->|"GET /hams/{startup,alive,ready}"| Server
    K8s -->|"GET | POST /hams/shutdown (preStop)"| Server
    K8s -->|"GET /hams/metrics"| Server
```

### Graceful Startup, Drain, and Shutdown Sequence

```mermaid
sequenceDiagram
    autonumber
    participant Host as Host Application
    participant HaMS as libhams Runtime
    participant Tasks as Startup / Shutdown Tasks
    participant HTTP as Axum Server (:8079)
    participant K8s as Kubernetes / Prometheus

    Host->>HaMS: hams_logger_init + hams_new
    Host->>HaMS: Register probes (with optional timeout_ms & cache_ttl_ms), tasks, shutdown & metrics callbacks
    Host->>HaMS: hams_start()
    HaMS->>HTTP: Synchronous TcpListener::bind (fail-fast on bind error; queryable via hams_bound_port)
    HaMS->>Tasks: Execute startup tasks with retries/timeouts
    Tasks-->>HaMS: Startup tasks healthy -> state = Running
    HaMS-->>Host: hams_start() returns Success

    loop Normal Operation (Running)
        K8s->>HTTP: GET /hams/startup, /hams/alive, /hams/ready
        HTTP-->>K8s: 200 OK (or 503 Service Unavailable)
        K8s->>HTTP: GET /hams/metrics
        HTTP-->>K8s: Built-in hams_draining + hams_probe_* + host metrics
    end

    alt Graceful Traffic Drain (preStop /hams/shutdown, hams_drain, or OS Signal)
        K8s->>HTTP: GET /hams/shutdown (Kubernetes preStop httpGet)
        HTTP->>HaMS: Transition Running -> Draining & fire host shutdown callback (at-most-once)
        K8s->>HTTP: GET /hams/ready
        HTTP-->>K8s: 503 Service Unavailable (removes Pod from Service endpoints)
        K8s->>HTTP: GET /hams/alive
        HTTP-->>K8s: 200 OK (listener stays up so Kubelet does not kill Pod mid-drain)
    end

    Host->>HaMS: hams_stop() (after business traffic finishes draining)
    HaMS->>Tasks: Execute shutdown tasks
    HaMS->>HTTP: Graceful server shutdown & join background thread -> state = Stopped
```

---

## Operational HTTP API

Default bind address: **`0.0.0.0:8079`** (configurable via `HamsConfig::address`; bind port `0` assigns an OS ephemeral port queryable via `hams_bound_port` / `Hams::bound_port()`).

| Method & Path | Content-Type | `200 OK` Behavior | Failure / Degraded |
| :--- | :--- | :--- | :--- |
| `GET /hams/alive` | `application/json` | `{"name":"alive","valid":true}` (stays `200` during `Draining` while liveness probes pass) | `503 Service Unavailable` (`"valid":false`) |
| `GET /hams/alive_verbose` | `application/json` | Includes per-probe `details` (`name`, `valid`, `duration_ms`, optional `error`, optional `cached`) | `503 Service Unavailable` with per-probe failure/timeout diagnostics |
| `GET /hams/ready` | `application/json` | `{"name":"ready","valid":true}` (only when `Running` and all readiness probes pass) | `503 Service Unavailable` (including immediately when `Draining`) |
| `GET /hams/ready_verbose` | `application/json` | Per-probe `details` array | `503 Service Unavailable` (includes `{"name":"draining","valid":false,"duration_ms":0.0,"error":"service is draining"}` when draining) |
| `GET /hams/startup` | `application/json` | `{"name":"startup","valid":true}` | `503 Service Unavailable` |
| `GET /hams/startup_verbose` | `application/json` | Per-probe `details` array | `503 Service Unavailable` with per-probe diagnostics |
| `GET /hams/version` | `application/json` | `{"name":"<service>","version":"<ver>","hams_name":"hams","hams_version":"0.3.0"}` | `500 Internal Server Error` |
| `GET /hams/metrics` | `text/plain; version=0.0.4` | Valid Prometheus 0.0.4 exposition combining built-in `hams_*` metrics with any registered host callback | `500 Internal Server Error` |
| `GET` \| `POST /hams/shutdown` | `application/json` | Transitions into `Draining`, invokes host shutdown callback at most once, and returns version payload | `500 Internal Server Error` |

### Example Verbose Probe Payload (`GET /hams/ready_verbose`)

```json
{
  "name": "ready",
  "valid": false,
  "details": [
    {
      "name": "manual_gate",
      "valid": true,
      "duration_ms": 0.012
    },
    {
      "name": "upstream_db",
      "valid": false,
      "duration_ms": 250.41,
      "error": "probe timed out after 250ms",
      "cached": true
    }
  ]
}
```

*(Note: `"error"` is omitted when a probe succeeds, and `"cached"` is omitted when TTL caching is disabled for that probe.)*

### Built-In Prometheus Metrics (`GET /hams/metrics`)

HaMS exports built-in operational metrics out of the box—even when no host metrics callback is registered:

| Metric | Type | Labels | Description |
| :--- | :--- | :--- | :--- |
| `hams_draining` | `gauge` | *(none)* | `1` when the instance is in `Draining` state, `0` otherwise. |
| `hams_probe_status` | `gauge` | `tier`, `probe` | Most recent evaluation status (`1` healthy, `0` unhealthy). |
| `hams_probe_checks_total` | `counter` | `tier`, `probe`, `result` | Live probe evaluations partitioned by `result` (`pass`, `fail`, `error`, `timeout`). |
| `hams_probe_cache_hits_total` | `counter` | `tier`, `probe` | Evaluations served from the single-flight TTL cache without hitting upstream dependencies. |
| `hams_probe_duration_seconds` | `histogram` | `tier`, `probe`, `le` | Live evaluation latency histogram (`_bucket`, `_sum`, `_count`). |
| `hams_probe_last_duration_seconds` | `gauge` | `tier`, `probe` | Duration in seconds of the most recent live probe check. |
| `hams_secret_watcher_generation` | `gauge` | `watcher` | Latest observed secret snapshot generation (emitted per registered `SecretWatcher`). |
| `hams_secret_watcher_changes_total` | `counter` | `watcher` | Total distinct secret directory content changes detected. |
| `hams_secret_watcher_reloads_total` | `counter` | `watcher`, `status` | Consumer credential reload attempts partitioned by `status` (`success`, `failure`). |
| `hams_secret_watcher_last_reload_ok` | `gauge` | `watcher` | Whether the last consumer reload succeeded (`1` ok, `0` failed). |
| `hams_secret_watcher_last_reload_timestamp_seconds` | `gauge` | `watcher` | Unix timestamp (seconds) of the last consumer reload attempt. |

### Secret File Watcher (`hams::watcher`)

Rust services embedding `hams` directly can register a Kubernetes-aware [`SecretWatcher`](./hams/src/watcher/mod.rs) to monitor directory-mounted `Secret` / `projected` volumes (detecting atomic `..data` symlink swaps as well as local edits) with caller-configured debouncing, fallback polling, max walk depth, transient retry delay, and SHA-256 content diffing:

```rust
use std::path::PathBuf;
use std::time::Duration;
use hams::hams::{Hams, config::HamsConfig};
use hams::watcher::{SecretWatcher, SecretWatcherConfig};

let watcher = SecretWatcher::new(SecretWatcherConfig {
    name: "db-secrets".to_string(),
    watch_dir: PathBuf::from("/etc/app/secrets"),
    debounce: Duration::from_millis(300),
    poll_interval: Duration::from_secs(30),
    max_walk_depth: 8,
    transient_retry_delay: Duration::from_millis(50),
})?;

let mut hams = Hams::new(HamsConfig::default());
let handle = hams.register_secret_watcher(watcher)?;
let mut rx = handle.subscribe();
hams.start()?;

// Run network-heavy credential probes/swaps on your application's Tokio runtime:
tokio::spawn(async move {
    while rx.changed().await.is_ok() {
        // Reload config, probe DB, call pool.set_connect_options(...), etc.
        let reload_res: Result<(), MyReloadError> = reload_credentials().await;
        if let Err(err) = handle.record_reload_result(reload_res) {
            tracing::error!(error = %err, "failed to record secret reload metrics");
        }
    }
});
```

---

## Probe Families & Resilience Options

Every probe can be registered on `alive`, `ready`, or `startup` with optional **per-probe evaluation timeouts** and **single-flight TTL caching** (`ProbeOptions` in Rust, or `hams_{alive,ready,startup}_insert_with_options(..., timeout_ms, cache_ttl_ms)` in C):

- **`Manual` (`ProbeManual`)**: Lock-free `AtomicBool` gate toggled directly by application code (`enable`, `disable`, `toggle`).
- **`Kick` (`ProbeKick`)**: Monotonic millisecond watchdog timer (`margin_ms`); reports unhealthy if not kicked within its deadline window.
- **`Http` (`ProbeHttp`)**: Native async HTTP probe over a shared connection-pooling client verifying expected HTTP status codes.
- **`Dns` (`ProbeDns`)**: Native async DNS hostname resolution check.
- **`Tcp` (`ProbeTcp`)**: Native async TCP socket connect check with timeout.
- **`Custom` (`ProbeCustom`)**: Arbitrary host callback (`ProbeCustom::new("name", || -> bool)` in Rust or `probe_custom_new(name, check_cb, free_state_cb, state)` in C/TS/Kotlin) isolated on a blocking worker thread with panic containment and `Arc`-counted state teardown.

---

## Consuming HaMS

### 1. Safe Rust Wrapper (`hamsrs`)

```rust
use std::time::Duration;
use hamsrs::hams::config::HamsConfig;
use hamsrs::probes::ProbeCustom;
use hamsrs::{Hams, ProbeManual, ProbeOptions};
use tokio_util::sync::CancellationToken;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    // 1. Forward internal libhams logs to the host logger (call once at startup)
    let _ = hamsrs::hams_logger_init(ffi_log2::log_param());

    // 2. Configure and instantiate HaMS
    let ct = CancellationToken::new();
    let config = HamsConfig::default(); // binds 0.0.0.0:8079 by default
    let mut hams = Hams::new(ct.clone(), &config)?;

    // 3. Register probes (with optional per-probe timeout and single-flight TTL cache)
    let gate = ProbeManual::new("app_gate", true)?;
    let custom = ProbeCustom::new("cache_warm", || true)?;

    hams.alive_insert(gate.clone())?;
    hams.ready_insert_with_options(
        custom,
        ProbeOptions {
            timeout: Some(Duration::from_millis(500)),
            cache_ttl: Some(Duration::from_secs(2)),
        },
    )?;

    // 4. Optional safe closure for application Prometheus metrics (merged into /hams/metrics)
    hams.register_prometheus(|| {
        "# TYPE app_requests_total counter\napp_requests_total 42\n".to_string()
    })?;

    // 5. Start embedded operational HTTP server (verifies TCP bind synchronously)
    hams.start()?;
    println!("HaMS listening on port {}", hams.bound_port());

    // ... run application until ct.cancelled() ...

    hams.stop()?;
    Ok(())
}
```

### 2. Multi-Stage Container Images (GHCR)

Multi-architecture (`linux/amd64`, `linux/arm64`) `FROM scratch` SDK images are published to `ghcr.io/polecatworks/hams`:

```dockerfile
COPY --from=ghcr.io/polecatworks/hams:v0.3.0 /usr/local/lib/libhams.so /usr/local/lib/libhams.so
# Optional for C/C++ builds inside containers:
COPY --from=ghcr.io/polecatworks/hams:v0.3.0 /usr/local/include/ /usr/local/include/
COPY --from=ghcr.io/polecatworks/hams:v0.3.0 /usr/local/lib/pkgconfig/hams.pc /usr/local/lib/pkgconfig/hams.pc
```

### 3. Relocatable C/C++ & Polyglot SDK Tarballs (`pkg-config`)

Each GitHub Release publishes relocatable archives (`hams-v<X.Y.Z>-{linux-x86_64,linux-aarch64,macos-aarch64}.tar.gz` + `SHA256SUMS.txt`) containing `include/{hams.h,ffi-log2.h}`, `lib/libhams.{so,dylib}`, and `lib/pkgconfig/hams.pc` (`prefix=${pcfiledir}/../..`):

```bash
tar -xzf hams-v0.3.0-linux-x86_64.tar.gz -C /opt
export PKG_CONFIG_PATH="/opt/hams-v0.3.0-linux-x86_64/lib/pkgconfig"

cc -std=c11 -Wall -Wextra -Werror app.c $(pkg-config --cflags --libs hams) -o app
```

See [`sample-c/hello.c`](./sample-c/hello.c), [`sample-ts/`](./sample-ts), and [`sample-kotlin/`](./sample-kotlin) for complete working C11, TypeScript (`koffi`), and Kotlin (JNA) integrations.

---

## Local Development & Verification

Because `hamsrs` and the polyglot samples link dynamically against `libhams`, build `hams` and stage the shared library, headers, and `hams.pc` into `target/` first:

```bash
# 1. Build libhams and stage SDK artifacts
cargo build -p hams
mkdir -p target/lib/pkgconfig target/include
# Linux:
cp target/debug/libhams.so target/lib/libhams.so
# macOS:
# install_name_tool -id @rpath/../lib/libhams.dylib target/debug/libhams.dylib
# cp target/debug/libhams.dylib target/lib/libhams.dylib
cp hams/target/hams.h ffi-log2/target/ffi-log2.h target/include/
cp hams/target/hams.pc target/lib/pkgconfig/hams.pc

# 2. Formatting, strict lints, docs, and workspace tests
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
RUSTDOCFLAGS="-D warnings" cargo doc --workspace --no-deps --document-private-items
cargo test --workspace

# 3. Package and smoke-test a local release tarball
./scripts/package-release.sh --check-version --verify
```

---

## Versioning & Release Workflow

All five workspace crates share a single canonical version under `[workspace.package]` in root [`Cargo.toml`](./Cargo.toml), and multi-arch containers follow a **build-once, promote-by-tag** pipeline keyed by filtered Git tree hash (`:tree-<CONTENT_HASH>`):

1. Cut a Release PR bumping the workspace and Helm chart `appVersion`:
   ```bash
   ./scripts/bump-version.sh 0.4.0
   git add Cargo.toml helm/hams-sample/Chart.yaml
   git commit -m "chore(release): v0.4.0"
   git push -u origin release/v0.4.0
   gh pr create --base main --head release/v0.4.0 --title "chore(release): v0.4.0" --body "Release HaMS v0.4.0."
   ```
2. On the PR, CI runs all Rust/polyglot/Helm gates and builds `ghcr.io/polecatworks/hams:tree-<CONTENT_HASH>` once.
3. Click **Rebase and merge**:
   - `docker-publish.yml` promotes `:tree-<CONTENT_HASH>` to `:main`, `:latest`, and `:sha-<COMMIT>` in ~15 seconds with zero recompilation.
   - `release.yml` detects the new workspace version, creates annotated Git tag `v0.4.0`, promotes `:tree-<CONTENT_HASH>` to `:v0.4.0` and `:v0.4` without rebuilding, packages and smoke-tests `linux-x86_64`, `linux-aarch64`, and `macos-aarch64` SDK tarballs, and publishes the GitHub Release with `SHA256SUMS.txt`.

For full architectural details and C-ABI memory-ownership rules, see:
- [C-ABI, FFI Ownership, Logging & HTTP Endpoint Contract](./spec/architecture/c-abi-and-ffi-contract.md)
- [Build System, CI/CD, Multi-Arch Container & Helm Packaging](./spec/architecture/ci-cd-and-packaging.md)
