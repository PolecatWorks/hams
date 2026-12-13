# PRD: Cross-Language C-API & Unified Host Logging Aggregation

- **Status**: `active`
- **Owner**: PolecatWorks
- **Last Updated**: `2026-12-13`
- **Related Specs**: [01-ffi-signature-and-memory-safety-spec.md](../specs/01-ffi-signature-and-memory-safety-spec.md), [02-kick-probe-monotonic-ms-spec.md](../specs/02-kick-probe-monotonic-ms-spec.md), [03-safe-prometheus-closure-and-ffi-error-forwarding-spec.md](../specs/03-safe-prometheus-closure-and-ffi-error-forwarding-spec.md), [07-probe-architecture-and-custom-probe-capi-spec.md](../specs/07-probe-architecture-and-custom-probe-capi-spec.md), [08-probe-observability-and-resilience-spec.md](../specs/08-probe-observability-and-resilience-spec.md)
- **Canonical Contracts**: [C-ABI, FFI Ownership, Logging & HTTP Endpoint Contract](../architecture/c-abi-and-ffi-contract.md)

> [!NOTE]
> **PRD Scope Rule**: This PRD defines **Why** and **What** for HaMS's C-API shared object model and cross-boundary logging aggregation. Concrete C headers, ABI layouts, memory ownership tables, and dynamic linker conventions live in [`spec/architecture/c-abi-and-ffi-contract.md`](../architecture/c-abi-and-ffi-contract.md).

---

## 1. Problem Statement & Why Now

Modern Kubernetes platforms run polyglot workloads—services written in Rust, TypeScript/Node.js, Kotlin/Java, Python, Go, and C/C++. If HaMS were only usable as a Rust-native crate, non-Rust services would still have to re-implement Kubernetes lifecycle hooks, probe orchestration, and telemetry semantics in each language.

Furthermore, embedding a native shared library into a foreign host process creates a critical observability gap: logs produced inside the shared library typically bypass the host application's structured logger, log level filters, and formatting pipeline, resulting in fragmented or unparseable container logs. Exposing *all* HaMS interactions through a stable C-API shared object—paired with a cross-boundary logging bridge—allows any language runtime to embed HaMS safely while keeping all application and library logs unified in a single stream.

---

## 2. Target Personas & Access

| Persona | Goal / Job-to-be-Done | Trust / Responsibility Boundary |
| :--- | :--- | :--- |
| **Language Binding / Wrapper Author** | Build safe, idiomatic bindings (e.g., Rust, TypeScript, Kotlin, Python, Go) over the HaMS shared library using standard C-ABI headers. | Interacts solely through exported C symbols, opaque handles, and documented ownership/error contracts. |
| **C / C++ Application Developer** | Link directly against the HaMS shared library and generated C headers to embed health, lifecycle, and logging capabilities. | Manages handle lifetimes via paired create/free calls and supplies C callback hooks for logging, metrics, and shutdown. |
| **Platform / Observability Engineer** | Receive a single, consistently formatted and level-filtered log stream from each container regardless of whether log records originate in host code or inside HaMS. | Configures host log level and sink; expects library logs to honor host configuration automatically. |

---

## 3. Core Capabilities & User Journeys

```mermaid
flowchart LR
    subgraph HostProcess["Polyglot Host Application (Rust / C / Node.js / Kotlin / Python)"]
        HostApp["Host Business Logic & Event Loop"]
        HostLogger["Host Logging Backend & Filter"]
        Binding["Language FFI Binding / Wrapper"]
    end

    subgraph SharedLib["HaMS Shared Object Library"]
        CAPI["Stable C-ABI Boundary\n(Null Checks, Panic Containment, Last-Error Store)"]
        LogBridge["Cross-Boundary Log Forwarder"]
        CoreEngine["HaMS Core Lifecycle, Probes & HTTP Server"]
    end

    HostApp --> Binding
    Binding <-->|"Opaque Handles, Polymorphic Probes,\nCallbacks & Status Codes"| CAPI
    CAPI --> CoreEngine
    CoreEngine -->|"Internal Log Records"| LogBridge
    LogBridge -->|"Host Logging Callbacks\n(Enabled, Log, Flush)"| HostLogger
```

#### Polyglot Custom Probe Lifecycle

```mermaid
sequenceDiagram
    participant Host as Host Application (Any Language)
    participant CAPI as HaMS C-API Boundary
    participant HaMS as HaMS Engine & Tier Registry
    participant Pool as Blocking Worker Pool

    Host->>CAPI: Create custom probe (name, check callback, optional cleanup callback, state)
    CAPI-->>Host: Return opaque custom probe handle
    Host->>CAPI: Request polymorphic probe handle & insert into health tier
    CAPI->>HaMS: Register shared reference-counted probe entry
    Host->>CAPI: Free local custom probe handle (optional early release)
    Note over Host,HaMS: HaMS retains shared ownership of probe & host state

    loop Concurrent Health Scrapes
        HaMS->>Pool: Dispatch host check callback with opaque state
        Pool->>Host: Invoke check callback safely off async reactor
        Host-->>Pool: Return healthy (1), unhealthy (0), or error (<0)
        Pool-->>HaMS: Map to tier pass/fail status
    end

    Host->>CAPI: Remove probe from tier or stop HaMS
    Note over HaMS,Pool: All active evaluations complete before final reference drops
    HaMS->>Host: Invoke optional cleanup callback once to release state
```

### Key Capabilities
- **Universal C-ABI Shared Object Distribution**: Packages HaMS as a dynamically linkable shared library accompanied by auto-generated C header files so every language with C-FFI support can bind to it without Rust toolchain dependencies at runtime.
- **Complete Feature Parity via C-API**: Every core HaMS capability—instance lifecycle, probe creation and polymorphic registration (Manual, Kick, HTTP, DNS, TCP, and Custom Host Probes), additive tier registration accepting optional per-probe timeout and cache lifetime policies, startup and shutdown task scheduling, Prometheus metrics callbacks merged with built-in probe telemetry, shutdown event callbacks, and version introspection—is reachable over the C-API.
- **Opaque Handle & Polymorphic Probe Lifecycle**: Exposes HaMS instances and all probes (built-in and custom) under a single opaque polymorphic handle model with reference-counted shared ownership, deterministic create/free pairings, and guaranteed single-invocation state cleanup for custom probes.
- **Crash-Safe Boundary & Error Diagnostics**: Traps internal failures and panics at the library boundary so errors never unwind into foreign runtimes, returning structured status codes or null sentinels alongside retrievable human-readable diagnostic messages.
- **Unified Host Logging Aggregation**: Allows the host application to register a logging bridge (level filter, enabled predicate, record writer, and flush callback) at startup so all internal HaMS log records—preserving severity, target, module, source location, and formatted message—are routed directly through the host's logging framework, with logging controlled solely via the unified bridge rather than a redundant per-instance boolean.

---

## 4. Product Invariants & Caller / Operator Edge States

### Behavioral Invariants
- **Zero Unwinding Across FFI**: Under no circumstances may an internal panic escape across the C-API boundary into the host process.
- **Strict Null-Pointer Defense**: Passing a null handle, null string, or null probe pointer to any C-API entry point must fail cleanly with a documented error code and diagnostic message—never dereference null or crash the host.
- **Deterministic Memory Ownership**: Every heap allocation returned across the C-API (handles, boxed probes, version strings, or callback-allocated metric strings) has a single, unambiguous owner and paired deallocator.
- **Host-Controlled Log Sink**: Internal HaMS diagnostics must honor the host application's log level and sink once initialized, and must remain safe (no crash) if the host chooses not to initialize logging.
- **ABI-First Evolution**: No new core HaMS feature is considered complete until it is accessible through the C-API and reflected in generated C headers.

### Edge, Failure & Degraded States
| Scenario | Expected Consumer / Operator Experience |
| :--- | :--- |
| **Null Pointer or Invalid UTF-8 Input** | Call returns failure code or null handle immediately and records a descriptive last-error message for retrieval. |
| **Zero Timeout or Zero Cache Lifetime Passed on Registration** | Interpreted cleanly as disabling the tier timeout guard or cache lifetime respectively, preserving default immediate evaluation semantics. |
| **Null Check Callback or Invalid Name on Custom Probe Creation** | Construction fails immediately returning null with a diagnostic last-error message, without taking ownership of host state or calling the cleanup destructor. |
| **Custom Probe Callback Returns Negative Error Code** | Treated safely as unhealthy (`503`) with an actionable error detail on verbose endpoints without crashing or stalling the operational server. |
| **Host Frees Custom Probe Handle While Still Registered** | HaMS retains shared ownership of the probe and state; the optional cleanup destructor runs exactly once only after HaMS removes or drops its final reference and all in-flight evaluations complete. |
| **Logger Initialized More Than Once** | Subsequent initialization attempts are ignored safely without corrupting the active logger or crashing the process. |
| **Logger Never Initialized by Host** | HaMS continues operating normally without panicking, omitting forwarded logs rather than failing startup. |
| **Host Metrics Callback Returns Null** | Metrics endpoint degrades gracefully—continuing to emit valid built-in Prometheus telemetry—without dereferencing null or crashing the operational server. |
| **Internal Panic Inside Library Call** | Panic is caught at the boundary, converted into an error return code, and stored in the thread-local diagnostic buffer. |
| **Cross-Language Callback Lifetimes** | Host callbacks remain valid for the duration they are registered; deregistering stops further invocations cleanly. |

---

## 5. Measurable Success Metrics & Benchmarks

| Metric / Benchmark | Target | How Measured |
| :--- | :--- | :--- |
| **C-API Feature Coverage** | 100% of core lifecycle, probe, metrics, and logging capabilities accessible via C-API | API parity audit against core PRD |
| **Undefined Behavior & Memory Safety** | Zero memory leaks, use-after-free, or UB detected on FFI handle/probe lifecycle tests | Automated FFI unit tests & Miri verification |
| **Header Generation Consistency** | Generated C headers compile cleanly against C consumers with zero manual edits | Automated header generation & C sample build |
| **Log Forwarding Fidelity** | All five log severity levels and record metadata round-trip accurately across the boundary | Cross-boundary logging unit & integration tests |

---

## 6. Explicit Non-Goals / Out of Scope

- Requiring consumers to compile Rust code or link against unstable Rust-to-Rust ABIs.
- Bundling language-specific packaging registries or runtime bindings for every language inside the core shared library (safe language wrappers live in dedicated libraries/samples).
- Providing log shipping, centralized log storage, or external SIEM connectors (HaMS delegates final log output to the host application's existing logging pipeline).

---

## 7. Risks, Trade-offs & Open Questions

- **Risks & Mitigations**:
  - *Memory leaks or double-frees when foreign callers misuse handles*: Mitigated by explicit ownership documentation, paired free functions, and high-level safe wrappers (such as the Rust wrapper).
  - *C-ABI drift between core exports and non-Rust samples*: Mitigated by auto-generating C headers during builds and validating language samples in CI.
  - *Thread safety of host callbacks invoked from HaMS's background threads*: Mitigated by documenting thread-safety requirements for shutdown, metrics, and logging callbacks.
- **Key Trade-offs**:
  - *C-ABI boundary for all consumers (even Rust)*: Adds a thin serialization/boxing cost at boundary crossings, but guarantees a single battle-tested binary contract shared across Rust and non-Rust languages alike.
- **Open Questions**:
  - [x] Should the thread-local last-error retrieval functions also be exported directly in the public C header so non-Rust consumers can read full diagnostic error strings? *(Resolved in Spec 03.)*
  - [ ] Should future event hooks (e.g., configuration reload or readiness state-change notifications) follow the same user-data callback registration pattern as shutdown and metrics?

---

## 8. Cross-Repo Boundaries

| Dependency / Consumer | Direction | Canonical Contract |
| :--- | :--- | :--- |
| Safe Rust Wrapper (`hamsrs`) | Internal Consumer (Same Repo) | [C-ABI, FFI Ownership, Logging & HTTP Endpoint Contract](../architecture/c-abi-and-ffi-contract.md) |
| Polyglot Services (C, Node.js/TS, Kotlin/JVM, Python) | Downstream Consumers | [C-ABI, FFI Ownership, Logging & HTTP Endpoint Contract](../architecture/c-abi-and-ffi-contract.md) |

---

## PRD Quality Gate (Pre-Review Checklist)

- [x] Metadata header (`Status`, `Owner`, `Last Updated`, `Related Specs`, `Canonical Contracts`) is complete.
- [x] Problem statement, personas, measurable metrics, explicit non-goals, and risks are filled in.
- [x] Contains **zero** source code, structs/interfaces, C signatures, CLI flags, CI/CD YAML, or file paths.
- [x] Indexed in [`spec/prds/README.md`](./README.md) with relative Markdown links.
