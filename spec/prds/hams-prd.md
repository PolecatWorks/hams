# PRD: HaMS Core — Kubernetes Application Lifecycle, Health Probes & Telemetry

- **Status**: `active`
- **Owner**: PolecatWorks
- **Last Updated**: `2026-12-13`
- **Related Specs**: None yet (reverse-engineered baseline from existing implementation; see [Specs Index](../specs/README.md))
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

    App->>HaMS: Configure identity, operational port, probes & tasks
    App->>HaMS: Register shutdown & metrics callbacks
    App->>HaMS: Start HaMS

    rect rgb(220, 245, 220)
        Note over HaMS,Deps: Startup Gate
        HaMS->>Deps: Run preflight checks & parallel startup tasks (with retries/timeouts)
        Deps-->>HaMS: Dependencies healthy
    end

    HaMS->>HaMS: Start dedicated operational HTTP server

    loop Steady State
        Orchestrator->>HaMS: Query liveness, readiness, or startup health
        HaMS->>Deps: Evaluate registered probes concurrently
        HaMS-->>Orchestrator: Healthy (200) or Unhealthy (503) + optional probe breakdown
        Orchestrator->>HaMS: Scrape metrics or service version
        HaMS->>App: Invoke host metrics callback (when scraping metrics)
        HaMS-->>Orchestrator: Prometheus metrics or version metadata
    end

    alt OS Signal (SIGTERM/SIGINT/SIGQUIT/SIGHUP) or HTTP Shutdown Trigger or Host Stop
        Orchestrator->>HaMS: Signal or shutdown request
        HaMS->>App: Trigger registered host shutdown callback
        rect rgb(250, 225, 225)
            Note over HaMS,Deps: Graceful Teardown
            HaMS->>Deps: Run parallel shutdown tasks & final shutdown checks
            Deps-->>HaMS: Teardown complete
        end
        HaMS->>HaMS: Stop operational HTTP server cleanly
    end
```

### Key Capabilities
- **Dedicated Operational Listener**: Runs an embedded, lightweight HTTP server on its own configurable network address, decoupled from the host application's primary business-logic port so health and telemetry remain responsive even while the main service boots or drains.
- **Three-Tier Kubernetes Probe Registry**: Supports independent probe collections for **Liveness** (is the process healthy?), **Readiness** (can the pod accept traffic?), and **Startup** (has initialization completed?), with dynamic probe registration and removal at runtime.
- **Summary & Diagnostic Verbose Health Reporting**: Provides fast pass/fail aggregate health endpoints for orchestrators alongside verbose endpoints that enumerate every registered probe's name and individual pass/fail status for rapid incident triage.
- **Built-In & Extensible Probe Types**:
  - **Manual Probe**: Explicitly enabled, disabled, or toggled by host code (e.g., marking readiness only after caches or database pools initialize).
  - **Watchdog (Kick) Probe**: Dead-man's-handle timer that transitions to unhealthy if the host application fails to refresh ("kick") it within a configured margin.
  - **HTTP Dependency Probe**: Verifies reachability and expected status codes of an upstream HTTP endpoint.
  - **DNS Resolution Probe**: Verifies that a target hostname resolves cleanly.
  - **TCP Socket Probe**: Verifies TCP connectivity to a target host and port within a timeout.
  - **Custom Host Probes**: Allows host applications to supply domain-specific health logic that integrates seamlessly alongside built-in probes.
- **Lifecycle Event Hooks & Parallel Tasks**:
  - **Preflight & Startup Tasks**: Executes prerequisite checks and parallel retryable startup tasks (each with configurable retry count, backoff delay, and per-attempt timeout) before opening the operational server.
  - **Signal & Remote Shutdown Orchestration**: Listens for standard Unix termination signals (terminate, interrupt, quit, hangup) as well as an explicit HTTP shutdown trigger and programmatic stop calls.
  - **Host Shutdown Event Callback**: Notifies the host application immediately upon shutdown so it can drain traffic and cancel background workers.
  - **Shutdown Tasks & Final Checks**: Runs parallel retryable teardown tasks and final shutdown checks before releasing the operational listener.
- **Service Identity & Metrics Exposition**: Reports both the host application's name/version and the embedded HaMS library's name/version, and serves Prometheus-formatted metrics produced dynamically by a host-registered callback.

---

## 4. Product Invariants & Caller / Operator Edge States

### Behavioral Invariants
- **All-or-Nothing Aggregate Health**: A health tier (alive, ready, or startup) reports healthy if and only if *every* probe registered in that tier succeeds concurrently.
- **Unique Probe Identity per Tier**: Each probe is identified by its name within a health tier; duplicate insertions of the same probe name are rejected cleanly rather than creating redundant checks.
- **Isolated Execution Runtime**: HaMS manages its own background execution thread and asynchronous runtime so host applications do not need to supply or manage an async runtime.
- **Single Active Lifecycle per Instance**: Starting an already-running instance is rejected explicitly; stopping an already-stopped instance reports a clear non-running state rather than hanging or corrupting state.
- **Fail-Fast Startup Gates**: If any preflight check or startup task exhausts its retries without succeeding, startup fails visibly rather than silently advertising a broken service as healthy.

### Edge, Failure & Degraded States
| Scenario | Expected Consumer / Operator Experience |
| :--- | :--- |
| **No Probes Registered** | Health tiers with zero registered probes evaluate as healthy so minimal services work out of the box. |
| **No Metrics Callback Registered** | Metrics endpoint responds gracefully with a clear message indicating no metrics provider is registered rather than crashing. |
| **Single Probe Fails or Times Out** | Aggregate health endpoint returns Service Unavailable (`503`); verbose endpoint identifies the exact failing probe while still evaluating remaining probes. |
| **Startup Task Fails Transiently** | Task retries according to its configured retry count, sleep interval, and per-attempt timeout; if all attempts fail, startup aborts with an error. |
| **Shutdown Task or Final Check Fails** | Failure is logged prominently, but shutdown proceeds deterministically without deadlocking pod termination. |
| **Double Start or Double Stop** | Returns an explicit conflict or not-running error without corrupting the running server or leaking threads. |
| **Invalid Network Address or Config** | Fails immediately at instance creation with an actionable diagnostic error. |

---

## 5. Measurable Success Metrics & Benchmarks

| Metric / Benchmark | Target | How Measured |
| :--- | :--- | :--- |
| **Concurrent Probe Scrape Stability** | 100% success across 50+ concurrent callers issuing repeated liveness/readiness scrapes with zero panics or deadlocks | Automated HTTP integration tests |
| **Core Probe Overhead** | Sub-millisecond evaluation for in-memory probes (Manual, Kick) | Microbenchmark suite |
| **Lifecycle Start/Stop Repeatability** | Clean repeated start/stop cycles with zero leaked threads or dangling listeners | Lifecycle unit & integration tests |
| **Test Coverage** | >= 80% coverage across core lifecycle, webservice, and probe logic | Automated coverage reporting |

---

## 6. Explicit Non-Goals / Out of Scope

- Serving the host application's primary business-logic APIs or replacing its web framework.
- Acting as an out-of-process network sidecar binary or service mesh proxy (HaMS is embedded in-process as a library).
- Storing historical time-series metrics or replacing a metrics collector like Prometheus (HaMS only exposes the scrape endpoint via host callback).
- Implementing application-level authentication, authorization, or TLS termination on the internal operational port.

---

## 7. Risks, Trade-offs & Open Questions

- **Risks & Mitigations**:
  - *Slow or blocking network probes delaying health scrapes*: Mitigated by evaluating probes concurrently on dedicated blocking/async worker pools with per-probe timeouts.
  - *Port binding conflicts during rapid restarts or tests*: Mitigated by explicit bind address configuration and deterministic thread join on stop.
- **Key Trade-offs**:
  - *In-process library vs. out-of-process sidecar*: Embedding in-process enables zero-overhead in-memory probes (Manual, Kick, Custom), direct shutdown callbacks, and unified logging without extra container overhead, at the cost of requiring a clean C-ABI boundary for polyglot languages.
- **Open Questions**:
  - [ ] Should the HTTP operational route prefix become configurable so deployments expecting custom health paths can adopt HaMS without path translation?
  - [ ] Should the HTTP probe support configurable HTTP request methods and per-probe timeouts across all consumers?
  - [ ] Should startup and preflight failures surface synchronously to the caller initiating startup versus asynchronously?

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
