# PRD: Safe Rust Consumer Wrapper (`hamsrs`)

- **Status**: `active`
- **Owner**: PolecatWorks
- **Last Updated**: `2026-12-13`
- **Related Specs**: [01-ffi-signature-and-memory-safety-spec.md](../specs/01-ffi-signature-and-memory-safety-spec.md), [02-kick-probe-monotonic-ms-spec.md](../specs/02-kick-probe-monotonic-ms-spec.md), [03-safe-prometheus-closure-and-ffi-error-forwarding-spec.md](../specs/03-safe-prometheus-closure-and-ffi-error-forwarding-spec.md), [06-graceful-drain-and-synchronous-bind-spec.md](../specs/06-graceful-drain-and-synchronous-bind-spec.md), [07-probe-architecture-and-custom-probe-capi-spec.md](../specs/07-probe-architecture-and-custom-probe-capi-spec.md), [08-probe-observability-and-resilience-spec.md](../specs/08-probe-observability-and-resilience-spec.md)
- **Canonical Contracts**: [C-ABI, FFI Ownership, Logging & HTTP Endpoint Contract](../architecture/c-abi-and-ffi-contract.md)

> [!NOTE]
> **PRD Scope Rule**: This PRD defines **Why** and **What** for the safe Rust wrapper library (`hamsrs`). Rust struct definitions, trait bounds, and dynamic-linker build mechanics live in [`spec/architecture/`](../architecture/README.md) and [`spec/specs/`](../specs/README.md).

---

## 1. Problem Statement & Why Now

Although HaMS exposes its full operational engine over a C-API shared library for polyglot interoperability, calling raw C-ABI functions directly from Rust requires verbose `unsafe` blocks, manual C-string marshalling, explicit pointer deallocation, and careful tracking of ownership and thread safety.

Rust application developers—including PolecatWorks' own Rust microservices—need a safe, idiomatic, batteries-included Rust library that consumes the HaMS shared library through its C-API while hiding raw pointers, enforcing automatic cleanup, integrating natively with Rust async cancellation and logging ecosystems, and guaranteeing thread safety across multi-threaded services.

---

## 2. Target Personas & Access

| Persona | Goal / Job-to-be-Done | Trust / Responsibility Boundary |
| :--- | :--- | :--- |
| **Rust Microservice Developer** | Integrate Kubernetes health probes, startup/shutdown lifecycle hooks, metrics, and unified logging into a Rust service in minutes with zero `unsafe` boilerplate. | Interacts solely with safe, typed Rust APIs, builders, and standard error results. |
| **Platform Library Maintainer** | Verify that the C-API shared library is ergonomic, complete, and memory-safe by dogfooding it through the official Rust wrapper. | Maintains parity between the core C-API and the safe wrapper surface. |

---

## 3. Core Capabilities & User Journeys

```mermaid
sequenceDiagram
    actor Dev as Rust Host Service
    participant Wrapper as Safe Rust Wrapper (hamsrs)
    participant SharedLib as HaMS Shared Library (C-API)

    Dev->>Wrapper: Initialize host logging bridge
    Wrapper->>SharedLib: Forward host logger callbacks
    Dev->>Wrapper: Build configuration & create HaMS with cancellation token
    Wrapper->>SharedLib: Allocate HaMS handle & bind shutdown cancellation callback
    Dev->>Wrapper: Construct probes (Manual, Kick, HTTP, DNS, TCP, Custom closure over C-API)
    Dev->>Wrapper: Register probes, startup/shutdown tasks & metrics provider
    Wrapper->>SharedLib: Transfer boxed probes & register callbacks safely
    Dev->>Wrapper: Start HaMS
    Wrapper->>SharedLib: Run startup gates & bind listener synchronously
    SharedLib-->>Dev: Start succeeded (bound port queryable)
    SharedLib-->>Dev: Enter draining (readiness -> 503) & cancel token once when signal or HTTP shutdown fires
    Dev->>Wrapper: Drain main service while HaMS keeps liveness active, then call stop
    Dev->>Wrapper: Drop HaMS & probe handles (automatic RAII cleanup)
    Wrapper->>SharedLib: Free underlying native resources automatically
```

### Key Capabilities
- **Memory-Safe RAII Resource Management**: Encapsulates every native HaMS and probe handle inside safe Rust abstractions that automatically release underlying shared-library memory when dropped, eliminating manual free calls and preventing leaks or double-frees.
- **Thread-Safe Shared Probe Handles**: Probe handles are cheaply cloneable and safely shareable across threads and async tasks, enabling background workers to toggle readiness flags or kick watchdog timers without manual synchronization boilerplate.
- **Idiomatic Configuration & Builder Experience**: Supports both deserialization from standard application configuration files (such as YAML) and a fluent builder pattern containing only active service identity and operational listen address fields with sensible operational defaults (no inert logging toggle).
- **Synchronous Startup & Bound Port Discovery**: Surfaces startup-gate and socket-bind failures synchronously from start, and lets host services query the actual bound operational port (including OS-assigned ephemeral ports).
- **Native Async Shutdown & Graceful Drain Coordination**: Accepts a standard async cancellation token during initialization and automatically wires HaMS's shutdown hook to cancel that token once whenever an OS termination signal, HTTP shutdown trigger, or programmatic drain call occurs—allowing the host's main web server to drain traffic while HaMS advertises unready (`503`) and alive (`200`) until the host calls stop.
- **Full Probe Suite + Custom Rust Probes & Per-Probe Resilience Options**: Exposes safe wrappers for all built-in probes (Manual, Kick, HTTP, DNS, TCP) alongside an extensible custom probe wrapper that accepts a safe, thread-safe Rust health-check closure backed directly by the shared library's custom-probe C-API—with panic containment and automatic closure drop once both the Rust handle and HaMS release all references—and typed registration helpers accepting optional per-probe evaluation timeouts and result cache lifetimes.
- **One-Line Host Logging Bridge**: Provides a safe initializer that connects the host Rust application's active logger to the shared library so all HaMS logs appear seamlessly in the host's log output.
- **Typed Error Propagation**: Translates C-API status codes, null returns, and string-conversion failures into structured Rust error values suitable for standard `?` propagation.

---

## 4. Product Invariants & Caller / Operator Edge States

### Behavioral Invariants
- **Zero Public Raw Pointers**: Safe consumer workflows (lifecycle management, probe creation/mutation, probe registration, startup/shutdown tasks, and logging initialization) must never expose raw pointers or require `unsafe` in application code.
- **Automatic Cleanup on Scope Exit**: Dropping a HaMS instance or probe handle must deterministically free its native counterpart once the final clone is released.
- **Safe Cross-Thread Sharing**: All wrapper handles and probes must be safe to send and share across threads so multi-threaded Rust services can update health state from any worker task.
- **C-API Dogfooding**: The wrapper consumes the shared library via the public C-API rather than bypassing it, ensuring the C-ABI remains complete and production-proven.

### Edge, Failure & Degraded States
| Scenario | Expected Consumer / Operator Experience |
| :--- | :--- |
| **Duplicate Probe Insertion or Missing Probe Removal** | Returns a typed error rather than silently ignoring the mismatch or panicking. |
| **Zero or Unset Probe Timeout / Cache Lifetime Options** | Omitting options or passing zero durations disables tier timeout guards or caching respectively, preserving immediate live evaluation semantics. |
| **Invalid Strings (Embedded Null Bytes) or Malformed Config** | Rejected immediately at construction time with a typed conversion or configuration error. |
| **Shared Library Missing at Runtime** | Fails loudly at startup via standard dynamic-linker resolution rather than exhibiting silent partial behavior. |
| **Concurrent Probe Updates from Multiple Threads** | State transitions (enable, disable, toggle, kick) execute safely without data races. |
| **Custom Rust Probe Closure Panics** | Panic is caught safely before crossing the shared-library boundary, logged, and reported as unhealthy (`503`) without crashing the operational server. |
| **Host Drops Probe Clone While Registered in HaMS** | HaMS retains its own boxed reference safely; native probe memory is only released when all references are gone. |
| **Host Drops Custom Probe Handle While Registered in HaMS** | The Rust closure stays alive safely inside the shared library until HaMS removes the probe or shuts down and all in-flight checks finish, then drops exactly once. |

---

## 5. Measurable Success Metrics & Benchmarks

| Metric / Benchmark | Target | How Measured |
| :--- | :--- | :--- |
| **Rust Onboarding Speed** | A Rust service can integrate HaMS probes, lifecycle, and logging in < 10 minutes | Quickstart walkthrough & reference sample |
| **Wrapper Parity with C-API** | 100% of core C-API lifecycle, probe, and telemetry capabilities safely wrapped (including safe closure-based metrics registration) | Wrapper API audit against core C-API |
| **Concurrency & Memory Safety** | Zero data races or memory safety violations across multi-threaded wrapper tests | Automated `Send`/`Sync` & lifecycle test suite |

---

## 6. Explicit Non-Goals / Out of Scope

- Re-implementing HaMS core logic natively inside the wrapper crate (all core logic belongs in the shared library).
- Replacing the host service's primary web server framework, CLI parser, or full application configuration loader.
- Supporting static Rust-only shortcuts that diverge in behavior from the C-API shared library contract.

---

## 7. Risks, Trade-offs & Open Questions

- **Risks & Mitigations**:
  - *Wrapper error granularity*: Currently several C-API failures map to generic message errors instead of retrieving the full diagnostic string from the shared library's last-error buffer; propagating detailed diagnostics is a key reliability improvement.
  - *Unsafe metrics callback registration*: Metrics callback registration currently still requires an `unsafe` C-function pointer signature in the wrapper; wrapping it with a safe Rust closure adapter will eliminate the last `unsafe` call site for Rust consumers.
  - *Dynamic library discovery (`rpath`) across macOS and Linux*: Mitigated by documented packaging and linker conventions in the architecture contract.
- **Key Trade-offs**:
  - *Dynamically linking via C-API vs. direct Rust crate dependency*: Dynamically linking through `libhams` adds shared-library deployment coordination, but validates the polyglot ABI continuously and keeps binary semantics uniform across languages.
- **Open Questions**:
  - [x] Should `hamsrs` provide a completely safe closure-based Prometheus metrics registration API (eliminating the current `unsafe` function-pointer entry point)? *(Resolved in Spec 03.)*
  - [x] Should `hamsrs` map thread-local FFI diagnostic strings into typed error variants automatically? *(Resolved in Spec 03.)*
  - [ ] What is the target release cadence and readiness checklist for publishing `hamsrs` to crates.io?

---

## 8. Cross-Repo Boundaries

| Dependency / Consumer | Direction | Canonical Contract |
| :--- | :--- | :--- |
| HaMS Core Shared Library (`hams`) | Upstream (Same Repo) | [C-ABI, FFI Ownership, Logging & HTTP Endpoint Contract](../architecture/c-abi-and-ffi-contract.md) |
| Rust Kubernetes Microservices (e.g., `PolecatWorks/Graphrag`, Rust reference samples) | Downstream Consumers | [C-ABI, FFI Ownership, Logging & HTTP Endpoint Contract](../architecture/c-abi-and-ffi-contract.md) |

---

## PRD Quality Gate (Pre-Review Checklist)

- [x] Metadata header (`Status`, `Owner`, `Last Updated`, `Related Specs`, `Canonical Contracts`) is complete.
- [x] Problem statement, personas, measurable metrics, explicit non-goals, and risks are filled in.
- [x] Contains **zero** source code, structs/interfaces, C signatures, CLI flags, CI/CD YAML, or file paths.
- [x] Indexed in [`spec/prds/README.md`](./README.md) with relative Markdown links.
