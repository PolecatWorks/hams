# PRD: Multi-Language Reference Samples & Integration Quickstarts

- **Status**: `active`
- **Owner**: PolecatWorks
- **Last Updated**: `2026-12-13`
- **Related Specs**: [Spec 04: Helm Probe Path Alignment, Self-Contained `hams.h`, & Polyglot Sample C-API Parity](../specs/04-helm-probe-paths-and-polyglot-samples-spec.md), [Spec 05: Polyglot Sample Modernization & Automated CI Integration Tests](../specs/05-polyglot-sample-modernization-and-ci-tests-spec.md) (see [Specs Index](../specs/README.md))
- **Canonical Contracts**: [C-ABI, FFI Ownership, Logging & HTTP Endpoint Contract](../architecture/c-abi-and-ffi-contract.md), [Build System, CI/CD, Multi-Arch Container & Helm Packaging](../architecture/ci-cd-and-packaging.md)

> [!NOTE]
> **PRD Scope Rule**: This PRD defines **Why** and **What** for HaMS's multi-language reference sample applications. Build scripts, CI matrix definitions, and Helm templates live in [`spec/architecture/ci-cd-and-packaging.md`](../architecture/ci-cd-and-packaging.md).

---

## 1. Problem Statement & Why Now

A polyglot shared library is only as usable as its concrete integration examples. Without working, end-to-end reference applications in each target ecosystem, developers adopting HaMS in Rust, C, TypeScript/Node.js, or Kotlin/JVM face guesswork around dynamic library loading, callback marshalling, logging initialization, probe registration, and graceful shutdown wiring.

Equally important, reference samples act as living compatibility tests: when the C-API evolves, sample applications surface ABI drift and integration regressions immediately before downstream production services are affected.

---

## 2. Target Personas & Access

| Persona | Goal / Job-to-be-Done | Trust / Responsibility Boundary |
| :--- | :--- | :--- |
| **New Service Integrator (Rust / C / TypeScript / Kotlin)** | Copy a minimal, proven integration pattern to bootstrap HaMS in a new or existing Kubernetes service quickly. | Runs sample locally or in Kubernetes to observe health, metrics, logging, and shutdown flows end-to-end. |
| **HaMS Maintainer** | Validate that C-API changes remain ergonomic and unbroken across multiple language runtimes and linking models. | Executes sample builds and smoke tests during development and release verification. |

---

## 3. Core Capabilities & User Journeys

```mermaid
flowchart TD
    Dev["Developer Evaluating HaMS"] --> Choice{"Target Language & Linking Model"}
    Choice -->|Rust + Shared Object| RustShared["Rust Shared Sample\n(via hamsrs safe wrapper + unified logging)"]
    Choice -->|Rust Direct / Static| RustStatic["Rust Static Sample\n(direct core integration + closures)"]
    Choice -->|C / Native| CSample["C Sample\n(generated C headers + direct C-API)"]
    Choice -->|Node.js / TypeScript| TSSample["TypeScript Sample\n(dynamic FFI binding + callbacks)"]
    Choice -->|JVM / Kotlin| KotlinSample["Kotlin Sample\n(JNA / native library binding)"]

    RustShared --> Verify["End-to-End Verification\n(Health Probes, Metrics, Version, Logging, Graceful Shutdown)"]
    RustStatic --> Verify
    CSample --> Verify
    TSSample --> Verify
    KotlinSample --> Verify
```

### Key Capabilities
- **Rust Shared-Library Reference Consumer**: Demonstrates the recommended production Rust pattern using the safe wrapper library over the shared object—covering configuration loading, unified host logging initialization, Manual and Kick probe registration, startup/shutdown tasks, Prometheus metrics callbacks, client self-verification, and cancellation-driven graceful shutdown.
- **Rust Direct/Static Reference Consumer**: Demonstrates direct in-process Rust usage with native closures for teams comparing static linking versus shared-library deployment.
- **C Reference Consumer**: Demonstrates direct C consumption of the generated headers, native logging callback wiring, and HaMS lifecycle control.
- **TypeScript / Node.js Reference Consumer**: Demonstrates dynamic shared-library loading, structured log-record callback marshalling, and lifecycle orchestration from a Node.js CLI.
- **Kotlin / JVM Reference Consumer**: Demonstrates native library loading and C-struct mapping from the JVM ecosystem.
- **Minimal Self-Contained Quickstart Flows**: Each sample stays small and focused on integration mechanics so developers can reproduce a working service and inspect live health/metrics endpoints quickly.

---

## 4. Product Invariants & Caller / Operator Edge States

### Behavioral Invariants
- **True End-to-End Demonstration**: Reference samples must exercise real lifecycle startup, live HTTP probe/metrics responses, unified logging, and clean shutdown—not trivial stubs.
- **Contract Alignment**: Samples must stay aligned with the current C-API contract; stale symbols or outdated initialization signatures indicate a regression to be resolved.
- **Minimal Boilerplate**: Samples remain intentionally concise so integrators can distinguish HaMS wiring from incidental application logic.

### Edge, Failure & Degraded States
| Scenario | Expected Consumer / Operator Experience |
| :--- | :--- |
| **Shared Library Not Built or Not on Search Path** | Quickstart instructions clearly direct the developer to build and stage the shared library before running the sample. |
| **Configuration File Invalid** | Sample supports a pre-start validation mode so operators (or Kubernetes init checks) catch bad configuration before starting the service. |
| **Non-Rust Sample Lags Behind C-API Changes** | Automated validation flags the drift explicitly rather than letting broken samples silently rot in the repository. |
| **Shutdown Signal Sent During Execution** | Sample catches the shutdown notification from HaMS, drains cleanly, frees handles, and exits with status zero. |

---

## 5. Measurable Success Metrics & Benchmarks

| Metric / Benchmark | Target | How Measured |
| :--- | :--- | :--- |
| **Fresh-Environment Quickstart Time** | Working sample running and responding on health/metrics endpoints in < 10 minutes | Fresh checkout walkthrough |
| **Language Coverage** | Working reference sample maintained for Rust (shared & static), C, TypeScript, and Kotlin | Repository inventory & sample smoke checks |
| **ABI Drift Detection** | 100% of active samples verified against current C-API headers/exports before release | Automated CI smoke tests |

---

## 6. Explicit Non-Goals / Out of Scope

- Production-hardened business logic, persistence layers, or authentication inside sample applications.
- Shipping full-featured idiomatic wrapper SDK packages for TypeScript, Kotlin, or Python within the samples themselves (samples demonstrate binding patterns rather than published multi-language SDKs).

---

## 7. Risks, Trade-offs & Open Questions

- **Risks & Mitigations**:
  - *Sample rot in non-Rust languages*: C, TypeScript, and Kotlin reference consumers are kept aligned with the current C-API and verified automatically on every pull request against the compiled shared library. Mitigate future ecosystem drift (Node.js/JDK/compiler upgrades) by keeping CI runtimes pinned to active LTS releases.
  - *Toolchain weight for multi-language CI*: Mitigate by running path-filtered or containerized sample smoke jobs.
- **Key Trade-offs**:
  - *Maintaining multiple language samples in one monorepo vs. separate repos*: Keeping samples in-repo makes atomic C-API + sample updates possible, at the cost of managing multiple language toolchains.
- **Open Questions**:
  - [ ] Which non-Rust samples (C, TypeScript, Kotlin, Python, Go) are Tier-1 supported targets that must block PR merges in CI?
  - [ ] Should the Rust static sample remain permanently supported alongside the C-API shared sample, or be archived once C-API closure wrappers reach full parity?

---

## 8. Cross-Repo Boundaries

| Dependency / Consumer | Direction | Canonical Contract |
| :--- | :--- | :--- |
| HaMS Core (`hams`) & Safe Wrapper (`hamsrs`) | Upstream (Same Repo) | [C-ABI, FFI Ownership, Logging & HTTP Endpoint Contract](../architecture/c-abi-and-ffi-contract.md) |
| Kubernetes Sample Deployment Chart | Companion Artifact (Same Repo) | [Build System, CI/CD, Multi-Arch Container & Helm Packaging](../architecture/ci-cd-and-packaging.md) |

---

## PRD Quality Gate (Pre-Review Checklist)

- [x] Metadata header (`Status`, `Owner`, `Last Updated`, `Related Specs`, `Canonical Contracts`) is complete.
- [x] Problem statement, personas, measurable metrics, explicit non-goals, and risks are filled in.
- [x] Contains **zero** source code, structs/interfaces, C signatures, CLI flags, CI/CD YAML, or file paths.
- [x] Indexed in [`spec/prds/README.md`](./README.md) with relative Markdown links.
