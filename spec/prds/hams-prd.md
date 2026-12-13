# PRD: HaMS Core — Kubernetes Application Lifecycle, Health Probes & Telemetry

- **Status**: `active`
- **Owner**: PolecatWorks
- **Last Updated**: `2026-12-13`
- **Related Specs**: [02-kick-probe-monotonic-ms-spec.md](../specs/02-kick-probe-monotonic-ms-spec.md), [06-graceful-drain-and-synchronous-bind-spec.md](../specs/06-graceful-drain-and-synchronous-bind-spec.md), [07-probe-architecture-and-custom-probe-capi-spec.md](../specs/07-probe-architecture-and-custom-probe-capi-spec.md), [08-probe-observability-and-resilience-spec.md](../specs/08-probe-observability-and-resilience-spec.md)
- **Canonical Contracts**: [C-ABI, FFI Ownership, Logging & HTTP Endpoint Contract](../architecture/c-abi-and-ffi-contract.md)

> [!NOTE]
> **PRD Scope Rule**: This PRD defines **Why** and **What** for HaMS's core Kubernetes operational capabilities. C-API signatures, HTTP wire schemas, and build/packaging mechanics live in [`spec/architecture/`](../architecture/README.md) and [`spec/specs/`](../specs/README.md).

---

## 1. Problem Statement & Why Now

Every service deployed to Kubernetes needs the same operational boilerplate: liveness, readiness, and startup health endpoints; dependency preflight checks; graceful shutdown hooks reacting to container signals or pre-stop triggers; service version reporting; and Prometheus metrics exposition.

Re-implementing these operational concerns independently in each microservice—and across multiple programming languages—leads to inconsistent probe semantics, brittle shutdown handling, duplicated effort, and operational blind spots when a service's primary business-logic server is overloaded or still booting. HaMS solves this by providing a single, lightweight, embeddable operational engine that isolates Kubernetes lifecycle management and health telemetry from the host application's primary business logic.

---

## 2. Target Personas & Access

| Persona | Goal / Job-to-be-Done | Trust / Responsibility Boundary |
| :--- | :--- | :--- |
| **Application Developer (Any Language)** | Embed standard Kubernetes lifecycle management, health probes, and metrics in a service without rewriting operational plumbing. | Controls service configuration, registers probes/tasks/callbacks, and consumes shutdown notifications. |
| **Kubernetes Kubelet / Orchestrator** | Determine whether a pod has started, is alive, is ready for traffic, and can shut down gracefully during rollouts or scaling. | Calls health and shutdown HTTP endpoints on the dedicated operational port. |
| **SRE / Monitoring Platform** | Scrape service metrics, inspect individual probe failures during incidents, and confirm running service and library versions. | Calls metrics, verbose probe, and version endpoints; never interacts with primary business-logic routes. |

---

## 3. Core Capabilities & User Journeys

```mermaid
sequenceDiagram
    actor Orchestrator as Kubernetes / Operator
    participant App as Host Application
    participant HaMS as HaMS Runtime
    participant Deps as External Dependencies

    App->>HaMS: Configure identity, operational address, probes & tasks
    App->>HaMS: Register shutdown & metrics callbacks
    App->>HaMS: Start HaMS

    rect rgb(220, 245, 220)
        Note over HaMS,Deps: Synchronous Startup Gate
        HaMS->>Deps: Run preflight checks & parallel startup tasks (with retries/timeouts)
        Deps-->>HaMS: Dependencies healthy
        HaMS->>HaMS: Bind dedicated operational HTTP listener
    end
    HaMS-->>App: Start succeeded (listener ready & bound port available)

    loop Steady State (Running)
        Orchestrator->>HaMS: Query liveness, readiness, or startup health
        HaMS->>Deps: Evaluate registered probes concurrently
        HaMS-->>Orchestrator: Healthy (200) or Unhealthy (503) + optional probe breakdown
        Orchestrator->>HaMS: Scrape metrics or service version
        HaMS->>App: Invoke host metrics callback (when scraping metrics)
        HaMS-->>Orchestrator: Prometheus metrics or version metadata
    end

    alt OS Signal (SIGTERM/SIGINT/SIGQUIT/SIGHUP) or HTTP Shutdown Trigger or Programmatic Drain
        Orchestrator->>HaMS: Signal or pre-stop shutdown request
        rect rgb(255, 243, 214)
            Note over App,HaMS: Graceful Traffic-Drain State
            HaMS->>HaMS: Enter draining state (readiness -> 503; liveness, metrics & version remain active)
            HaMS->>App: Trigger registered host shutdown callback (at most once)
            Orchestrator->>HaMS: Readiness probe -> 503 (pod removed from service endpoints)
            Orchestrator->>HaMS: Liveness probe -> 200 (pod stays alive while draining)
            App->>App: Drain in-flight business requests & workers
        end
        App->>HaMS: Stop HaMS
        rect rgb(250, 225, 225)
            Note over HaMS,Deps: Final Teardown
            HaMS->>HaMS: Stop operational HTTP listener gracefully
            HaMS->>Deps: Run parallel shutdown tasks & final shutdown checks
            Deps-->>HaMS: Teardown complete
        end
        HaMS-->>App: Stop completed cleanly
    end
```

### Key Capabilities
- **Dedicated Operational Listener with Synchronous Bind Verification**: Runs an embedded, lightweight HTTP server on its own configurable network address (including ephemeral port zero for dynamic allocation), decoupled from the host application's primary business-logic port. Starting HaMS completes preflight checks, startup tasks, and socket binding synchronously before returning control so startup failures fail fast and the actual bound port is immediately queryable.
- **Three-Tier Kubernetes Probe Registry**: Supports independent probe collections for **Liveness** (is the process healthy?), **Readiness** (can the pod accept traffic?), and **Startup** (has initialization completed?), with dynamic probe registration and removal at runtime.

#### Non-Blocking Probe Registry & Concurrent Evaluation

```mermaid
flowchart LR
    Scrape["Concurrent Health Scrapes"] -->|"Brief Read Lock\n(Snapshot Probe Handles)"| Registry["Tier Probe Registry"]
    Registry -->|"Release Lock Before Awaiting"| Eval["Parallel Probe Evaluation"]

    Eval -->|"Inline Evaluation"| Mem["In-Memory Probes\n(Manual & Watchdog/Kick)"]
    Eval -->|"Native Async I/O"| Net["Network Probes\n(HTTP Shared Pool, DNS, TCP)"]
    Eval -->|"Isolated Worker Pool"| Custom["Custom Host Callbacks\n(Optional Cleanup on Final Drop)"]
```

- **Summary & Diagnostic Verbose Health Reporting**: Provides fast pass/fail aggregate health endpoints for orchestrators alongside verbose endpoints that enumerate every registered probe's name, pass/fail status, evaluation latency, actionable error or timeout reason when unhealthy, and cache-hit status (plus an explicit draining indicator when shutting down) for rapid incident triage.
- **Per-Probe Timeouts & Optional Single-Flight TTL Caching**: Every probe registered in a health tier can optionally attach an evaluation timeout deadline (aborting slow or hung probes cleanly) and an optional result cache lifetime with single-flight coalescing (sharing one upstream evaluation across concurrent scrapes and negatively caching failures/timeouts to protect struggling dependencies). Both timeout wrappers and caching are opt-in and default to immediate live evaluation.

#### Resilient Probe Execution, TTL Caching & Built-In Telemetry

```mermaid
flowchart LR
    Snap["Snapshot Probe Entries"] --> Cache{"Optional TTL Cache Enabled?"}
    Cache -->|"No - Default"| Timer["Apply Optional Per-Probe Timeout"]
    Cache -->|"Yes - Single-Flight"| Fresh{"Fresh Cached Result?"}
    Fresh -->|"Cache Hit"| Hit["Return Cached Result & Increment Cache-Hit Counter"]
    Fresh -->|"Cache Miss"| Timer
    Timer -->|"Deadline Exceeded"| Timeout["Mark Unhealthy + Timeout Reason"]
    Timer -->|"Completes"| Eval["Evaluate Probe - Pass / Fail / Error"]
    Timeout & Eval --> Store["Update Cache If Enabled & Probe Telemetry"]
    Hit & Store --> Verbose["Verbose Health Response\nStatus, Latency, Diagnostic Error, Cache Flag"]
    Store --> Metrics["Built-In Probe & Drain Telemetry\nMerged With Host Metrics Callback"]
```

- **Built-In & Extensible Probe Types**:
  - **Manual Probe**: Explicitly enabled, disabled, or toggled by host code (e.g., marking readiness only after caches or database pools initialize).
  - **Watchdog (Kick) Probe**: Dead-man's-handle timer that transitions to unhealthy if the host application fails to refresh ("kick") it within a configured margin.
  - **HTTP Dependency Probe**: Verifies reachability and expected status codes of an upstream HTTP endpoint using non-blocking async execution and a shared connection-pooling client, surfacing network or unexpected status failure reasons.
  - **DNS Resolution Probe**: Verifies via non-blocking async resolution that a target hostname resolves cleanly, surfacing resolution failure reasons when unhealthy.
  - **TCP Socket Probe**: Verifies non-blocking async TCP connectivity to a target host and port within a timeout, surfacing connection failure or timeout reasons when unhealthy.
  - **Custom Host Probes**: Provides first-class polyglot support for host-supplied check and optional cleanup callbacks isolated on blocking workers so domain-specific health logic integrates seamlessly alongside built-in probes without stalling HTTP serving.
- **Lifecycle Event Hooks, Graceful Drain & Parallel Tasks**:
  - **Preflight & Startup Tasks**: Executes prerequisite checks and parallel retryable startup tasks (each with configurable retry count, backoff delay, and per-attempt timeout) before opening the operational server.
  - **Graceful Traffic-Drain Mode**: Upon receiving a Unix termination signal (terminate, interrupt, quit, hangup), an HTTP shutdown request (such as a Kubernetes pre-stop hook), or a programmatic drain call, HaMS enters a draining state where readiness immediately reports unhealthy (`503`) while liveness, metrics, and version endpoints remain available so Kubernetes can remove the pod from load balancers without killing in-flight work.
  - **At-Most-Once Host Shutdown Event Callback**: Notifies the host application immediately and at most once per lifecycle when draining or stopping begins, preventing duplicate teardown invocations when both a pre-stop hook and a termination signal arrive.
  - **Shutdown Tasks & Final Checks**: When the host invokes stop after draining, HaMS gracefully closes the operational listener and runs parallel retryable teardown tasks and final shutdown checks before returning cleanly.
- **Service Identity & Merged Prometheus Telemetry**: Reports both the host application's name/version and the embedded HaMS library's name/version, and automatically exports built-in Prometheus-compatible telemetry for draining state and every evaluated probe (current pass/fail status, outcome counts across pass/fail/error/timeout, cache hits, and live latency distribution)—merged cleanly with any host-registered Prometheus metrics output and still valid Prometheus exposition text when no host callback is registered.

---

## 4. Product Invariants & Caller / Operator Edge States

### Behavioral Invariants
- **All-or-Nothing Aggregate Health**: A health tier (alive, ready, or startup) reports healthy if and only if *every* probe registered in that tier succeeds concurrently—and for readiness, only when the instance is **not** in the draining state.
- **Unique Probe Identity per Tier**: Each probe is identified by its name within a health tier; duplicate insertions of the same probe name are rejected cleanly rather than creating redundant checks.
- **Non-Blocking Concurrent Probe Evaluation**: Concurrent health scrapes evaluate all registered probes in parallel without holding a registry lock across network or callback I/O and without blocking dynamic probe registration or removal.
- **Bounded Probe Evaluation**: When a per-probe evaluation timeout is configured on tier registration, slow or hung probes fail deterministically once the deadline expires without stalling sibling probes or the operational server.
- **Single-Flight TTL Caching & Negative Caching**: When a probe's cache lifetime is enabled, concurrent scrapes coalesce onto a single live evaluation and reuse fresh results (both healthy and failing/timed-out) for the TTL window to protect overloaded dependencies; when caching is disabled (default), every scrape evaluates live.
- **Always-Valid Prometheus Telemetry & Clean Series Lifecycle**: The metrics endpoint always emits valid Prometheus exposition format combining built-in probe and drain telemetry with any host-provided metrics, and automatically removes stale probe series when a probe is deregistered from a tier.
- **Lean Configuration Surface**: Instance configuration exposes only active operational fields (service identity and operational listen address), avoiding inert flags.
- **Isolated Execution Runtime**: HaMS manages its own background execution thread and asynchronous runtime so host applications do not need to supply or manage an async runtime.
- **Three-State Lifecycle Integrity (`Stopped` → `Running` → `Draining` → `Stopped`)**: Starting an already-active instance is rejected explicitly; stopping an already-stopped instance reports a clear non-running state; stopping a draining instance succeeds cleanly rather than failing with a not-running error.
- **Synchronous Fail-Fast Startup**: If any preflight check fails, any startup task exhausts its retries, or the operational port cannot be bound, startup returns an error synchronously and leaves zero leaked background threads or partial listeners.
- **Idempotent Drain & At-Most-Once Shutdown Notification**: Receiving multiple shutdown signals, repeated HTTP shutdown requests, or both a pre-stop request and a termination signal transitions into draining idempotently and invokes the host shutdown callback at most once per lifecycle.

### Edge, Failure & Degraded States
| Scenario | Expected Consumer / Operator Experience |
| :--- | :--- |
| **No Probes Registered** | Health tiers with zero registered probes evaluate as healthy (unless readiness is overridden by draining) so minimal services work out of the box. |
| **No Metrics Callback Registered** | Metrics endpoint responds gracefully with valid Prometheus exposition text containing HaMS's built-in probe and drain telemetry rather than crashing or returning unparseable plain text. |
| **Single Probe Fails or Times Out** | Aggregate health endpoint returns Service Unavailable (`503`); verbose endpoint identifies the failing probe along with its evaluation latency and actionable error or timeout reason while remaining probes still evaluate concurrently. |
| **Probe Exceeds Configured Per-Probe Timeout** | Evaluation aborts cleanly at the configured deadline, reports unhealthy with a timeout error on verbose endpoints, and records a timeout outcome in built-in telemetry. |
| **Concurrent Scrapes Against a Cached Probe** | Single-flight coalescing triggers a single live upstream evaluation while concurrent callers share the fresh cached result and increment cache-hit telemetry without hammering the dependency. |
| **Cached Probe Fails or Times Out** | The negative failure/timeout result and diagnostic reason are cached for the configured TTL window so struggling dependencies are not flooded during incidents. |
| **Probe Removed from a Health Tier** | Subsequent metrics scrapes omit stale telemetry series for the removed probe so metric cardinality stays bounded across runtime updates. |
| **Operational Port Already In Use or Unbindable** | Startup fails synchronously with an actionable bind error and leaves the instance cleanly stopped for retry or exit. |
| **Ephemeral Port (`0`) Configured** | Startup binds an OS-assigned port and exposes the bound port immediately upon start returning so callers and tests need no port-guessing heuristics. |
| **Startup Task Fails Transiently** | Task retries according to its configured retry count, sleep interval, and per-attempt timeout; if all attempts fail, startup aborts synchronously with an error. |
| **Kubernetes `preStop` Followed by `SIGTERM`** | First trigger enters draining (readiness returns `503`, liveness remains `200`) and invokes the host shutdown callback once; the second trigger is a safe no-op; the host's subsequent stop call tears down the server cleanly. |
| **Direct Host Stop Without Prior Drain** | Immediately marks draining, invokes the host shutdown callback once (if registered), stops the operational listener, executes shutdown tasks and final checks, and returns cleanly. |
| **Shutdown Task or Final Check Fails** | Failure is logged prominently, but shutdown proceeds deterministically without deadlocking pod termination. |
| **Double Start or Double Stop** | Returns an explicit conflict or not-running error without corrupting the running server or leaking threads. |
| **Invalid Network Address or Config** | Fails immediately at instance creation with an actionable diagnostic error. |

---

## 5. Measurable Success Metrics & Benchmarks

| Metric / Benchmark | Target | How Measured |
| :--- | :--- | :--- |
| **Concurrent Probe Scrape Stability** | 100% success across 50+ concurrent callers issuing repeated liveness/readiness scrapes with zero panics or deadlocks | Automated HTTP integration tests |
| **Cache Stampede Mitigation** | Single-flight TTL caching reduces concurrent upstream probe invocations during a scrape burst to 1 live check per TTL window | Concurrency unit & integration tests |
| **Built-In Telemetry Validity** | 100% valid Prometheus exposition text on the metrics endpoint (with and without a host callback) and deterministic cleanup on probe removal | Automated Prometheus format & integration tests |
| **Core Probe Overhead** | Sub-millisecond evaluation for in-memory probes (Manual, Kick) | Microbenchmark suite |
| **Lifecycle Start/Stop & Drain Repeatability** | Clean repeated start/drain/stop cycles with zero leaked threads, zero duplicate shutdown callbacks, and immediate readiness failover (`503`) on drain | Lifecycle unit & HTTP integration tests |
| **Startup Error Latency** | Bind and startup-gate failures reported synchronously before start returns | Automated startup-failure integration tests |
| **Test Coverage** | >= 80% coverage across core lifecycle, webservice, and probe logic | Automated coverage reporting |

---

## 6. Explicit Non-Goals / Out of Scope

- Serving the host application's primary business-logic APIs or replacing its web framework.
- Acting as an out-of-process network sidecar binary or service mesh proxy (HaMS is embedded in-process as a library).
- Storing historical time-series metrics or replacing a metrics collector like Prometheus (HaMS exposes live scrape telemetry and host callback metrics on the scrape endpoint rather than acting as a multi-target TSDB).
- Implementing application-level authentication, authorization, or TLS termination on the internal operational port.

---

## 7. Risks, Trade-offs & Open Questions

- **Risks & Mitigations**:
  - *Slow or blocking network probes delaying health scrapes*: Mitigated by evaluating probes concurrently on dedicated blocking/async worker pools with per-probe timeouts.
  - *Port binding conflicts during rapid restarts or tests*: Mitigated by synchronous bind verification, ephemeral port introspection, and deterministic thread join on stop.
  - *Host forgets to call stop after receiving shutdown notification*: Mitigated by documenting clear host stop ownership and ensuring instance cleanup always cancels and tears down the background runtime safely.
- **Key Trade-offs**:
  - *In-process library vs. out-of-process sidecar*: Embedding in-process enables zero-overhead in-memory probes (Manual, Kick, Custom), direct shutdown callbacks, and unified logging without extra container overhead, at the cost of requiring a clean C-ABI boundary for polyglot languages.
  - *Negative caching of probe failures*: Caching failed and timed-out results for the configured TTL protects degraded upstream dependencies from probe storms during outages, at the trade-off of waiting up to one TTL interval before observing dependency recovery.
  - *Zero-dependency built-in Prometheus exposition*: Formatting Prometheus text format natively inside HaMS avoids heavy metrics crate dependencies and keeps the shared library compact, while requiring strict adherence to Prometheus label-escaping and exposition rules.
  - *Keeping the operational listener alive during drain vs. immediate teardown on signal*: Keeping the listener alive while flipping readiness to `503` matches Kubernetes traffic-draining expectations (preventing premature kubelet restart loops) while relying on the host application to call stop once business traffic finishes draining.
- **Open Questions**:
  - [ ] Should the HTTP operational route prefix become configurable so deployments expecting custom health paths can adopt HaMS without path translation?
  - [ ] Should the HTTP probe support configurable HTTP request methods across all consumers?
  - [x] Should per-probe evaluation timeouts be supported uniformly across all probe types? *(Resolved: optional per-probe evaluation timeouts and TTL caches are supported uniformly at tier registration.)*
  - [x] Should startup and preflight failures surface synchronously to the caller initiating startup versus asynchronously? *(Resolved: startup, preflight, and socket-bind failures surface synchronously to the caller initiating startup.)*

---

## 8. Cross-Repo Boundaries

| Dependency / Consumer | Direction | Canonical Contract |
| :--- | :--- | :--- |
| `PolecatWorks/Graphrag` | Downstream Consumer | [C-ABI, FFI Ownership, Logging & HTTP Endpoint Contract](../architecture/c-abi-and-ffi-contract.md) |
| Other PolecatWorks Kubernetes Microservices | Downstream Consumers | [C-ABI, FFI Ownership, Logging & HTTP Endpoint Contract](../architecture/c-abi-and-ffi-contract.md) |

---

## PRD Quality Gate (Pre-Review Checklist)

- [x] Metadata header (`Status`, `Owner`, `Last Updated`, `Related Specs`, `Canonical Contracts`) is complete.
- [x] Problem statement, personas, measurable metrics, explicit non-goals, and risks are filled in.
- [x] Contains **zero** source code, structs/interfaces, C signatures, CLI flags, CI/CD YAML, or file paths.
- [x] Indexed in [`spec/prds/README.md`](./README.md) with relative Markdown links.
