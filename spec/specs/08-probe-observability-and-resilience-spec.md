# Spec 08: Probe Observability & Resilience (Timeouts, Single-Flight TTL Caching, Verbose Diagnostics & Built-In Prometheus Metrics)

- **Status**: `complete`
- **Derived From**: [HaMS Core PRD](../prds/hams-prd.md), [Cross-Language C-API & Unified Host Logging PRD](../prds/c-api-and-logging-prd.md), [Safe Rust Wrapper (`hamsrs`) PRD](../prds/hamsrs-prd.md), [C-ABI, FFI Ownership, Logging & HTTP Endpoint Contract](../architecture/c-abi-and-ffi-contract.md)

## Objective

Add first-class operational observability and resilience around HaMS probe execution without altering existing default registration semantics:

1. **Per-Probe Evaluation Timeouts (`ProbePolicy::timeout`)**: Guard any probe registered via `*_insert_with_options` / `*_insert_with_policy` with `tokio::time::timeout`, aborting hung probes at the configured deadline cleanly without blocking sibling probes.
2. **Optional Single-Flight TTL Caching (`ProbePolicy::cache_ttl`)**: Coalesce concurrent scrapes for a TTL-enabled probe using a per-entry `tokio::sync::Mutex<Option<CachedEvaluation>>` so bursts trigger a single live upstream check per TTL window and negatively cache failing/error/timeout results; default registration leaves caching disabled (`None`).
3. **Diagnostic `*_verbose` Payloads (`HealthProbeResult`)**: Include evaluation latency (`duration_ms`), actionable failure/timeout diagnostics (`error`, omitted when `None`), and cache indicator (`cached`, omitted when TTL caching is disabled; `false` on miss, `true` on hit) across built-in HTTP, DNS, TCP, Custom, and synthetic draining responses.
4. **Built-In Prometheus Metrics Merged into `GET /hams/metrics`**: Track live probe evaluations, outcomes (`pass`/`fail`/`error`/`timeout`), cache hits, latency histograms/last duration, and `hams_draining` natively via a zero-dependency formatter, cleanly merging with any registered host `prometheus_cb` output (replacing the legacy `"No metrics registered"` plain-text fallback) and cleaning up stale series upon probe removal.
5. **End-to-End C-ABI, `hamsrs`, & Polyglot Sample Parity**: Export additive `hams_{alive,ready,startup}_insert_with_options`, wrap safely via `hamsrs::ProbeOptions`, and exercise verbose/cached/timeout/Prometheus flows across `sample-c`, `sample-ts`, and `sample-kotlin`.

---

## Architecture Diagrams

### Resilient Evaluation & Built-In Telemetry Pipeline

```mermaid
flowchart LR
    Tier["HealthCheck Tier\nRwLock HashMap String -> Arc ProbeEntry"] -->|"Brief read guard -> Vec Arc ProbeEntry"| Policy{"cache_ttl configured?"}
    Policy -->|"No (Default)"| TimeoutCheck["Apply optional tokio::time::timeout"]
    Policy -->|"Yes"| Mutex["Acquire per-entry cache Mutex"]
    Mutex -->|"Fresh within TTL"| CacheHit["Record cache hit\nReturn cached valid & error (cached=true, duration_ms=0.0)"]
    Mutex -->|"Expired or empty"| TimeoutCheck
    TimeoutCheck -->|"Timed out"| RecordTimeout["Outcome=Timeout\nUpdate Cache & ProbeMetrics (cached=false if TTL enabled)"]
    TimeoutCheck -->|"Completed"| RecordLive["Outcome=Pass/Fail/Error\nUpdate Cache & ProbeMetrics (cached=false if TTL enabled)"]
    CacheHit & RecordTimeout & RecordLive --> Verbose["Verbose Health JSON\nname, valid, duration_ms, error?, cached?"]

    MetricsReq["GET /hams/metrics"] --> Collect["Snapshot ProbeMetrics across alive/ready/startup + hams_draining"]
    Collect --> Builtin["Render Prometheus 0.0.4 text"]
    MetricsReq --> HostCb["Invoke optional host prometheus_cb"]
    Builtin & HostCb --> Merge["Merge Built-In + Host (newline-separated)"]
```

### Concurrent Cached Scrape, Timeout Expiry & Prometheus Scrape Flow

```mermaid
sequenceDiagram
    participant C1 as Scrape Caller A
    participant C2 as Scrape Caller B
    participant Entry as ProbeEntry (Policy + Cache Mutex + Metrics)
    participant Probe as AsyncHealthProbe
    participant Prom as GET /hams/metrics

    par Concurrent Health Scrapes Against TTL-Cached Probe
        C1->>Entry: evaluate(time)
        C2->>Entry: evaluate(time)
    end
    Entry->>Entry: Caller A acquires cache Mutex (miss)
    Entry->>Probe: tokio::time::timeout(limit, probe.check(time))
    Note over C2,Entry: Caller B awaits cache Mutex (single-flight)
    alt Upstream completes in time
        Probe-->>Entry: Ok(false) / Err(msg) / Ok(true)
        Entry->>Entry: Store CachedEvaluation & record_live()
    else Timeout deadline expires
        Entry->>Entry: Timeout -> Outcome=Timeout, valid=false, error="Probe '...' timed out after ...ms"
        Entry->>Entry: Negative-cache result & record_live()
    end
    Entry-->>C1: HealthProbeResult (cached=false)
    Entry->>Entry: Caller B enters cache Mutex -> fresh hit!
    Entry->>Entry: record_cache_hit()
    Entry-->>C2: HealthProbeResult (cached=true, duration_ms=0.0)

    Prom->>Entry: snapshot(tier, probe) [only if evaluated]
    Prom-->>Prom: Emit hams_draining + sorted hams_probe_* + merge host prometheus_cb
```

---

## Core Rust Types & Contracts (`hams`)

### 1. `HealthProbeResult` (`hams/src/probe/mod.rs`)

```rust
#[derive(Serialize, PartialEq, Clone)]
pub struct HealthProbeResult {
    /// Name of health probe
    pub name: String,
    /// Return value of health probe (`true` = healthy, `false` = unhealthy)
    pub valid: bool,
    /// Evaluation latency in milliseconds (`0.0` for cached hits or synthetic draining detail)
    pub duration_ms: f64,
    /// Diagnostic failure/timeout message (omitted from JSON when `None`)
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    /// Cache status (`Some(true)` on hit, `Some(false)` on miss when TTL caching is enabled; omitted when disabled)
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cached: Option<bool>,
}
```

### 2. Enriched Network Probe Diagnostics
- **`HttpProbe` (`hams/src/probe/http.rs`)**:
  - Unexpected HTTP status: `Err(HamsError::Message(format!("HTTP probe '{}' received unexpected status {}", self.name, response.status())))`.
  - Transport error or request timeout: `Err(HamsError::Message(format!("HTTP probe '{}' request failed: {e}", self.name)))`.
- **`DnsProbe` (`hams/src/probe/dns.rs`)**:
  - Resolver error: `Err(HamsError::Message(format!("DNS probe '{}' failed resolving '{}': {e}", self.name, self.host)))`.
  - Empty address iterator: `Err(HamsError::Message(format!("DNS probe '{}' returned no addresses for '{}'", self.name, self.host)))`.
- **`TcpProbe` (`hams/src/probe/tcp.rs`)**:
  - Timeout: `Err(HamsError::Message(format!("TCP probe '{}' timed out connecting to '{}' after {}ms", self.name, self.addr, self.timeout.as_millis())))`.
  - Socket connect I/O error: `Err(HamsError::Message(format!("TCP probe '{}' failed connecting to '{}': {e}", self.name, self.addr)))`.
- Existing unit/integration assertions on HTTP/DNS/TCP unit tests update to verify descriptive `Err` messages instead of `Ok(false)`, while health checks cleanly turn `Err` into `valid: false` with `error: Some(...)` on `*_verbose`.

### 3. `ProbePolicy` (`hams/src/hams/config.rs`)

```rust
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ProbePolicy {
    pub timeout: Option<Duration>,
    pub cache_ttl: Option<Duration>,
}

impl ProbePolicy {
    /// Millisecond constructor: `0` disables the corresponding option.
    pub fn from_millis(timeout_ms: u64, cache_ttl_ms: u64) -> Self {
        Self {
            timeout: (timeout_ms > 0).then(|| Duration::from_millis(timeout_ms)),
            cache_ttl: (cache_ttl_ms > 0).then(|| Duration::from_millis(cache_ttl_ms)),
        }
    }
}
```

### 4. `ProbeEntry` & `HealthCheck` (`hams/src/hams/check.rs`)
- `HealthCheck` stores `probes: Arc<RwLock<HashMap<String, Arc<ProbeEntry>>>>` and holds `tier: String` (set from `HealthCheck::new(name)`).
- `ProbeEntry` holds:
  - `probe: Arc<dyn AsyncHealthProbe>`
  - `policy: ProbePolicy`
  - `cache: tokio::sync::Mutex<Option<CachedEvaluation>>` (`valid: bool`, `error: Option<String>`, `evaluated_at: Instant`)
  - `metrics: std::sync::Mutex<ProbeMetrics>`
- Duplicate inserts (via `insert` or `insert_with_policy`) reject without overwriting existing entry.
- `check` and `check_verbose` snapshot `Vec<Arc<ProbeEntry>>`, release the read lock prior to `join_all`, evaluate via `entry.evaluate(time)`, and sort verbose `details` by `name` for deterministic JSON responses.
- `remove` / `remove_by_name` removes the `Arc<ProbeEntry>`, ensuring deleted probes disappear immediately from `metric_snapshots()`.

### 5. Built-In Prometheus Metrics Module (`hams/src/hams/metrics.rs`)
- Fixed histogram bucket bounds:
  - Numeric (`f64`): `[0.001, 0.005, 0.01, 0.025, 0.05, 0.1, 0.25, 0.5, 1.0, 2.5, 5.0]`
  - Labels (`&str`): `["0.001", "0.005", "0.01", "0.025", "0.05", "0.1", "0.25", "0.5", "1", "2.5", "5"]` (plus `"+Inf"`)
- `ProbeMetrics`:
  - Tracks `evaluated: bool`, `last_valid: bool`, `last_duration_secs: f64`, counters per `ProbeOutcome` (`Pass`, `Fail`, `Error`, `Timeout`), `cache_enabled: bool`, `cache_hits: u64`, cumulative `bucket_counts: [u64; 11]`, `duration_sum_secs: f64`, `duration_count: u64`.
  - Cache hits increment `cache_hits` only and do **not** skew upstream latency histograms or outcome counters.
  - Only evaluated probes (`self.evaluated == true`) are emitted in snapshots.
- Exported helpers:
  - `escape_label_value(&str) -> String`: escapes `\` -> `\\`, `"` -> `\"`, `\n` -> `\n`.
  - `format_prometheus_metrics(draining: bool, snapshots: &[ProbeMetricSnapshot]) -> String`: always emits `hams_draining`, plus sorted series per `(tier, probe)` for `hams_probe_status`, `hams_probe_checks_total` (non-zero outcome counters), `hams_probe_cache_hits_total` (when any probe uses caching or has hits > 0), `hams_probe_duration_seconds`, and `hams_probe_last_duration_seconds`. Always ends with `\n`.
  - `merge_prometheus_metrics(builtin: &str, host: Option<&str>) -> String`: emits `builtin` ending cleanly with `\n`, and if `host` is `Some(s)` with non-empty `s`, appends `s` ensuring a trailing `\n`.

---

## C-ABI Exports (`hams/src/lib.rs`)

Additive exports wrapped with `null_pointer_check!` and `catch_panic!`, taking ownership of `probe: *mut BoxedHealthProbe` identically to `hams_*_insert`:
- `hams_alive_insert_with_options(ptr: *mut Hams, probe: *mut BoxedHealthProbe, timeout_ms: u64, cache_ttl_ms: u64) -> i32`
- `hams_ready_insert_with_options(ptr: *mut Hams, probe: *mut BoxedHealthProbe, timeout_ms: u64, cache_ttl_ms: u64) -> i32`
- `hams_startup_insert_with_options(ptr: *mut Hams, probe: *mut BoxedHealthProbe, timeout_ms: u64, cache_ttl_ms: u64) -> i32`

Behavior: `1` if inserted, `0` if duplicate name rejected or null pointer (box reclaimed cleanly on duplicate insert before returning `0`).

---

## Safe Rust Wrapper Parity (`hamsrs`)

1. **`hamsrs::ffi`**: Declare `hams_alive_insert_with_options`, `hams_ready_insert_with_options`, and `hams_startup_insert_with_options`.
2. **`hamsrs::hams::config::ProbeOptions`** (re-exported at `hamsrs::hams::ProbeOptions` and `hamsrs::ProbeOptions`):
   ```rust
   #[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
   pub struct ProbeOptions {
       pub timeout: Option<Duration>,
       pub cache_ttl: Option<Duration>,
   }
   ```
   With `ProbeOptions::new()`, `with_timeout(Duration)`, `with_cache_ttl(Duration)`, and millisecond clamp helper `u64::try_from(d.as_millis()).unwrap_or(u64::MAX)`.
3. **`hamsrs::Hams`**:
   - `alive_insert_with_options<T: Probe>(&self, probe: T, options: ProbeOptions) -> Result<(), HamsError>`
   - `ready_insert_with_options<T: Probe>(&self, probe: T, options: ProbeOptions) -> Result<(), HamsError>`
   - `startup_insert_with_options<T: Probe>(&self, probe: T, options: ProbeOptions) -> Result<(), HamsError>`

---

## HTTP Payload Contracts (`hams/src/hams/webservice.rs`)

- **`ready_verbose_handler`**: When draining, pushes `HealthProbeResult { name: "draining".into(), valid: false, duration_ms: 0.0, error: Some("service is draining".into()), cached: None }`.
- **`metrics` handler**: Calls `hams.render_builtin_metrics()`, invokes optional `prometheus_cb` safely, and returns `merge_prometheus_metrics(&builtin, host.as_deref())` with `Content-Type: text/plain; version=0.0.4`. When no host callback is registered (or returns null/empty), returns valid built-in Prometheus text (`hams_draining` + any evaluated `hams_probe_*`).

---

## Test Strategy (TDD Matrix)

1. **`hams/src/hams/metrics.rs` unit tests**:
   - Label escaping (`\`, `"`, `\n`) and deterministic sorted output.
   - Empty snapshot output emits valid `hams_draining` gauge only.
   - Cumulative histogram buckets + `_sum` + `_count` accuracy across multiple observations.
   - `merge_prometheus_metrics` with `None`, empty string, missing trailing newline, and normal host payload.
2. **`hams/src/hams/check.rs` unit tests**:
   - Per-probe timeout cancels slow probe, returns `valid: false` + `"timed out"` error, and records `ProbeOutcome::Timeout`.
   - Single-flight TTL cache coalesces 8 concurrent calls into 1 upstream check, emits `cached: Some(false)` then `cached: Some(true)`, and refreshes cleanly after TTL expires.
   - Negative caching retains failing/timed-out evaluation for TTL window.
   - Probe removal drops stale snapshots from `metric_snapshots()`.
3. **`hams/src/probe/{mod,http,dns,tcp}.rs` unit tests**:
   - JSON serialization checks for optional `error`/`cached` skipping and presence.
   - Rich error assertions on HTTP 500/timeout, invalid DNS host, and closed TCP listener.
4. **`hams/src/hams/webservice.rs` & `hams/src/lib.rs` unit tests**:
   - `test_metrics` verifies `hams_draining 0`.
   - Null-pointer rejection and duplicate-name rejection on `hams_*_insert_with_options`.
5. **`hams/tests/integration_tests.rs`**:
   - Update `test_http_metrics_endpoint` to verify merged built-in `hams_draining 0` + `mock_metric 42`.
   - Add integration tests for timeout diagnostics, single-flight TTL + negative caching, built-in metrics merge + drain + probe removal cleanup, network probe verbose errors, and FFI `*_insert_with_options`.
6. **`hamsrs` tests**:
   - Update `test_prometheus_safe_closure_lifecycle` for valid built-in Prometheus fallback after deregister.
   - Add live HTTP test verifying `ProbeOptions::new().with_timeout(...).with_cache_ttl(...)` through `ready_insert_with_options`.
7. **Polyglot samples (`sample-c`, `sample-ts`, `sample-kotlin`)**:
   - Bind and exercise `hams_*_insert_with_options` across C (`-std=c11 -Wall -Wextra -Werror`), TypeScript (`koffi` + `npm test`), and Kotlin (JDK 21 / JNA + `mvn test`), asserting `/hams/*_verbose` `duration_ms` / `cached` fields and merged `hams_draining` + `hams_probe_*` metrics on `/hams/metrics`.
