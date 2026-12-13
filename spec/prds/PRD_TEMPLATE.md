# PRD: <Feature or Capability Title>

- **Status**: `draft` <!-- draft | active | deprecated -->
- **Owner**: `<team or person>`
- **Last Updated**: `YYYY-MM-DD`
- **Related Specs**: `[NN-example-spec.md](../specs/NN-example-spec.md)`
- **Canonical Contracts**: <!-- Link to `spec/architecture/` or canonical owner repo docs; do NOT duplicate schemas or C-ABI signatures here -->

> [!NOTE]
> **PRD Scope Rule**: A PRD defines **Why** and **What** (product intent, user journeys, behavioral invariants, and measurable outcomes). It must **not** contain Rust structs, C headers/signatures, source code, CLI flags, CI/CD YAML, Helm YAML, or unit-test checklists — those belong in [`spec/specs/`](../specs/README.md) or [`spec/architecture/`](../architecture/README.md).

---

## 1. Problem Statement & Why Now

<!-- What developer, operator, or platform pain exists today? What fails or breaks without this capability, and why does solving it matter now? -->

---

## 2. Target Personas & Access

| Persona | Goal / Job-to-be-Done | Trust / Responsibility Boundary |
| :--- | :--- | :--- |
| `<e.g., Application Developer>` | `<Primary job-to-be-done>` | `<e.g., Embeds HaMS in host service and registers probes/hooks>` |
| `<e.g., Kubernetes / Platform Operator>` | `<Primary job-to-be-done>` | `<e.g., Scrapes health, version, and metrics endpoints>` |

---

## 3. Core Capabilities & User Journeys

<!-- Describe the high-level capabilities and end-to-end user journeys. Use Mermaid diagrams (`sequenceDiagram`, `flowchart`, or `stateDiagram-v2`) to illustrate lifecycles and multi-actor flows. -->

```mermaid
sequenceDiagram
    actor Consumer
    participant System
    Consumer->>System: Perform action
    System-->>Consumer: Observable product outcome
```

### Key Capabilities
- **Capability 1**: `<Observable consumer/operator outcome>`
- **Capability 2**: `<Observable consumer/operator outcome>`

---

## 4. Product Invariants & Caller / Operator Edge States

### Behavioral Invariants
<!-- Non-negotiable product rules (e.g., fail-fast startup gates, panic containment, zero silent fallback, graceful shutdown guarantees). -->
- **Invariant 1**: `<Rule that must always hold>`

### Edge, Failure & Degraded States
| Scenario | Expected Consumer / Operator Experience |
| :--- | :--- |
| **Empty / Default Configuration** | `<Behavior when no probes or callbacks are registered>` |
| **Long-Running Startup or Shutdown** | `<Retry, backoff, timeout, or cancellation behavior>` |
| **Invalid Input / Configuration Error** | `<Clear diagnostic error without crashing the host process>` |
| **Degraded Dependency / Probe Failure** | `<Explicit unhealthy status and per-probe diagnostic visibility>` |
| **Unexpected Signal / Shutdown Trigger** | `<Deterministic shutdown notification and clean teardown>` |

---

## 5. Measurable Success Metrics & Benchmarks

<!-- Define concrete, testable product outcomes: latency/concurrency SLAs, reliability targets, or integration onboarding KPIs. -->

| Metric / Benchmark | Target | How Measured |
| :--- | :--- | :--- |
| `<e.g., Probe response latency>` | `<e.g., p95 < 10 ms under concurrent scrapes>` | `<Benchmark / integration suite>` |
| `<e.g., Time to first working integration>` | `<e.g., < 10 minutes from fresh checkout>` | `<Quickstart smoke test>` |

---

## 6. Explicit Non-Goals / Out of Scope

<!-- Clearly state what this PRD deliberately does NOT cover or defers to future phases to prevent scope creep. -->
- `<Explicitly excluded capability or phase>`
- `<Explicitly excluded capability or phase>`

---

## 7. Risks, Trade-offs & Open Questions

- **Risks & Mitigations**: `<e.g., ABI drift across language bindings, probe blocking, memory leaks>`
- **Key Trade-offs**: `<e.g., embedded shared library vs. out-of-process sidecar, simplicity vs. extensibility>`
- **Open Questions**:
  - [ ] `<Unresolved product question to settle before moving status to active>`

---

## 8. Cross-Repo Boundaries

<!-- List upstream/downstream repositories and link to the single canonical contract doc. Do NOT copy-paste shared contracts across repos. -->

| Dependency / Consumer | Direction | Canonical Contract |
| :--- | :--- | :--- |
| `<e.g., PolecatWorks/Graphrag>` | `Downstream` | `<Link to canonical architecture/contract doc>` |

---

## PRD Quality Gate (Pre-Review Checklist)

- [ ] Metadata header (`Status`, `Owner`, `Last Updated`, `Related Specs`, `Canonical Contracts`) is complete.
- [ ] Problem statement, personas, measurable metrics, explicit non-goals, and risks are filled in.
- [ ] Contains **zero** source code, structs/interfaces, C signatures, CLI flags, CI/CD YAML, or file paths.
- [ ] Indexed in [`spec/prds/README.md`](./README.md) with relative Markdown links.
