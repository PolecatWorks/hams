# Agent Workspace Guidance & Specification Rules

> [!IMPORTANT]
> **Core Workflow Rule**:
> - **Product & Feature Changes**: **Update PRDs First** (`spec/prds/`) $\rightarrow$ **Derive Spec** (`spec/specs/`) $\rightarrow$ **Build Out** (Strict TDD Implementation).
> - **Architecture, Platform, C-ABI Contracts, CI/CD, & Pure Refactors**: **Update Architecture / Contract** (`spec/architecture/`) $\rightarrow$ **Derive Spec** (`spec/specs/`) $\rightarrow$ **Build Out**. Do **not** force non-product ops, packaging, or ABI mechanics into `spec/prds/`.
> Never jump directly into source code implementation without completing and validating the PRD/Architecture and Spec phases first.

## Repository Mission & Core Design Principle

**HaMS (Health and Monitoring System)** provides a reusable **shared object library** (`libhams.so` / `libhams.dylib`) implementing common operational capabilities required by Kubernetes applications—such as liveness/readiness/startup health probes, startup/shutdown lifecycle hooks, signal and shutdown event handling, unified host logging aggregation, and Prometheus metrics exposition.

- **C-API (FFI) First**: All core interactions MUST be exposed through a stable C-ABI (`extern "C"`) so applications written in any language (C/C++, Node.js/TypeScript, Kotlin/JVM, Python, Go, Rust, etc.) can consume the shared object library consistently.
- **Safe Rust Wrapper (`hamsrs`)**: A safe, ergonomic Rust wrapper crate wraps the `libhams` C-API so Rust consumer applications can integrate HaMS without writing unsafe FFI glue.

---

## Communication & Diagramming Standards
- **Relative Markdown Links**: Use relative Markdown links for file cross-references (e.g. `[PRD Index](./spec/prds/README.md)` or `[PRD Template](./spec/prds/PRD_TEMPLATE.md)`). Do NOT use `file:///` URLs inside Markdown files as IDE previewers cannot click them.
- **Mermaid Diagrams**: When describing domain concepts, system architectures, FFI boundaries, data flows, sequence flows, or process lifecycles, **always use Mermaid diagrams** (`mermaid` code blocks).

## Document Taxonomy & Ownership

| Document Type | Location | Owns | Lifespan |
| :--- | :--- | :--- | :--- |
| **PRD** | `spec/prds/` | **Why & What (Product)**: Problem statement, personas, user journeys, behavioral invariants, UX/caller edge & error states, measurable success metrics, explicit non-goals, and risks. **Zero** Rust structs, C headers/signatures, source code, CLI flags, CI/CD YAML, Helm YAML, or unit-test checklists. | Living (`draft` → `active` → `deprecated`); updated only when product behavior changes |
| **Architecture / Contract / ADR** | `spec/architecture/` | **Cross-cutting technical & ops decisions**: C-ABI / FFI contracts (`c-abi-and-ffi-contract.md`), cross-boundary logging ABI (`ffi-log2`), HTTP operational endpoint contracts, CI/CD pipelines, multi-arch container packaging, and Helm deployment standards (`ci-cd-and-packaging.md`). Cross-repo contracts must have **one canonical owner repo**; downstream consumers link to it rather than copy-pasting. | Living / versioned |
| **Build Spec** | `spec/specs/` | **How (Engineering & TDD)**: Rust/C structs, `extern "C"` signatures, HTTP payload contracts, module paths, memory-safety invariants, and unit/integration/Miri test strategies. | Ephemeral (`draft` → `complete` → `deprecated`); frozen once `complete` |
| **Research** | `spec/research/` | Exploratory technical evaluations, FFI/ABI benchmarks, and trade-off analyses that inform PRDs and ADRs. | Reference |

## Input Routing & Classification Rules
- **Process & Workflow Inputs**: When the user provides feedback or instructions regarding *how we work*, development workflows, file locations, or process rules, immediately capture and document them in **[AGENTS.md](./AGENTS.md)**.
- **Research Inputs**: When the user requests exploratory research, technology evaluations, or background analysis, document the findings in **[spec/research/](./spec/research/)**. Use these research documents to inform and synthesize content into PRDs or Architecture docs.
- **Architecture, C-ABI, Platform, & Ops Inputs**: When the user provides feedback or instructions regarding the C-API binary contract, memory ownership models, `cbindgen` headers, build/rpath packaging, CI/CD pipelines, Helm charts, or pure engineering refactors, capture them in **[spec/architecture/](./spec/architecture/)** (not `spec/prds/`).
- **Product, Concept, & Feature Inputs**: When the user provides feedback or instructions regarding *what HaMS does for application developers and Kubernetes operators*, new lifecycle/probe/telemetry capabilities, or consumer experience, guide and capture those inputs into **[spec/prds/](./spec/prds/)** using **[PRD_TEMPLATE.md](./spec/prds/PRD_TEMPLATE.md)**.

---

## Product & Task Workflow Rules

```mermaid
flowchart TD
    A[User Input / Request] --> B{Input Classification?}
    B -->|Process / Workflow Rule| C[Update AGENTS.md]
    B -->|Exploratory Research| D[Build Research Notes in spec/research/]
    B -->|Architecture / C-ABI / Platform / Ops| P[Update Architecture / Contract in spec/architecture/]
    B -->|Product / Feature / Concept| E[Review & Update PRDs in spec/prds/]
    D -->|Synthesize & Formalize| E
    D -->|Technical Trade-offs| P
    E --> F{PRD Too Long or Multi-Concept?}
    F -->|Yes| G[Refactor into Separate Focused PRDs]
    F -->|No| H[PRD Quality Gate & Consistency Check]
    G --> H
    H --> I[Update spec/prds/README.md]
    I --> J[Prompt User for Confirmation to Build Specs]
    P --> J
    J -->|User Approves| K[Create TDD Specs in spec/specs/]
    K --> L[Define Unit, Integration & FFI/Miri Test Strategies]
    L --> M[Update spec/specs/README.md]
    M --> N[Determine Execution Order & Run TDD Cycle]
```

### Research Phase (`spec/research/`)
1. **Build Research Base**: When research is requested, store technical evaluations, trade-offs, and exploratory findings in `spec/research/`.
2. **Indexing**: Update [spec/research/README.md](./spec/research/README.md) using relative links whenever a research document is created or updated.
3. **Synthesis**: Review research findings with the user and use them to construct or refine persistent PRDs in `spec/prds/` or Architecture docs in `spec/architecture/`.

### Phase 1: Feature Evaluation & PRD Management (`spec/prds/`)
1. **Review Existing PRDs**: When a new product capability is requested, first review existing PRDs in `spec/prds/` to determine if it fits within an existing PRD or warrants a new one.
2. **Use the Canonical Template**: All new or substantially updated PRDs MUST follow **[spec/prds/PRD_TEMPLATE.md](./spec/prds/PRD_TEMPLATE.md)** — including metadata (`Status`, `Owner`, `Last Updated`, `Related Specs`, `Canonical Contracts`), Problem Statement, Personas & Access, Core Capabilities & User Journeys, Product Invariants & Caller/Operator Edge & Error States, Measurable Success Metrics, Explicit Non-Goals, Risks/Trade-offs/Open Questions, and Cross-Repo Boundaries.
3. **PRD Status Lifecycle (`draft` -> `active` -> `deprecated`)**:
   - **`draft`**: Actively being authored or refined prior to implementation or ratification.
   - **`active`**: Represents current product truth. Updated only when product behavior, journeys, or invariants change.
   - **`deprecated`**: Superseded or retired capability; preserved with a pointer to its replacement.
4. **Strict PRD Boundary (No Implementation Leakage)**: PRDs MUST NOT contain Rust structs, C function signatures, source code, CLI flags, CI/CD YAML, Helm templates, or unit-test checklists. Keep implementation mechanics in `spec/specs/` and technical/ABI/ops standards in `spec/architecture/`.
5. **Modular PRD Structure**: Target ~100–200 lines per focused PRD. If a PRD becomes too long or begins covering multiple distinct domain concepts, split it into focused PRDs.
6. **Product Behavior Sync**: Whenever implementation updates alter user/caller-facing behavior, domain invariants, or end-to-end journeys, sync the corresponding PRD in `spec/prds/`. (Pure internal refactors or ABI internals stay in `spec/specs/` / `spec/architecture/`.)
7. **User Confirmation**: Once PRDs are updated/created and validated against the PRD Quality Gate, **explicitly ask the user** if they wish to proceed to creating build spec files (`spec/specs/`).

### Phase 2: Specification & TDD Test Planning (`spec/specs/`)
1. **Drive TDD Execution**: Spec files in `spec/specs/` are derived from PRDs or Architecture docs to serve as definitions for a Test-Driven Development (TDD) build process.
2. **Spec Status Lifecycle (`draft` -> `complete` -> `deprecated`)**:
   - **`draft`**: Spec is actively being authored or refined prior to implementation. Modifications are allowed **only** while in `draft` status.
   - **`complete`**: Marked once the spec features and tests are fully implemented. **A complete spec cannot be modified** except to transition its status to `deprecated`.
   - **`deprecated`**: Marked when a historical spec is superseded by a newer spec. Preserved for auditability.
3. **Clear Test Strategy**: Every spec file must clearly define:
   - Expected operational outcomes, C-ABI signatures / Rust types, ownership rules, and HTTP payload contracts.
   - Comprehensive test strategy (unit tests, FFI boundary tests, HTTP integration tests, thread-safety `Send + Sync` tests, and Miri/UB checks where applicable).
4. **Preservation**: Spec files are preserved in `spec/specs/` to maintain historical auditability of what was built and why design choices evolved.
5. **Indexing & Linking**: Always update `spec/prds/README.md`, `spec/architecture/README.md`, and `spec/specs/README.md` using relative Markdown links whenever documents are added or modified.

### Phase 3: Ordered Build & Implementation
1. **Dependency Sequencing**: Implement changes in dependency order: `ffi-log2` → `hams` (core + C-API) → `hamsrs` (safe Rust wrapper) → samples & Helm chart.
2. **Feature Branch & PR Workflow**: **Do NOT push directly to the `main` branch**. Always create a dedicated feature branch (e.g. `feat/grpc-health-probe`), commit changes to the feature branch, push the feature branch to `origin`, and open a Pull Request (PR) using `gh pr create`.
3. **Strict TDD Execution**: Build out code using a strict TDD approach (Write failing unit/FFI/integration test -> Implement code -> Verify test passes -> Refactor).
4. **Per-Spec Verification Gate**: After completing implementation of a spec file, build the `libhams` shared object, run all workspace tests (`hams`, `hamsrs`, samples), check `cargo fmt` and `cargo clippy`, and run Miri checks on FFI memory paths before transitioning spec status to `complete`.
5. **Pull Request Validation Checks**: Every PR must pass all required GitHub Actions checks (`.github/workflows/rust.yml` and `.github/workflows/docker-publish.yml` when core crates change).

---

## C-API (FFI) & Memory Safety Standards

- **C-ABI Parity Rule**: Any new core capability added to `hams` (probes, lifecycle tasks, event hooks, configuration options, telemetry hooks) MUST be exposed through `#[unsafe(no_mangle)] pub extern "C"` entry points and exported into the `cbindgen`-generated C header (`hams.h`) so non-Rust consumers have first-class access.
- **Zero Panics Across FFI**: Every `extern "C"` function MUST wrap fallible logic in `ffi_helpers::catch_panic!` (or explicit `Result` handling) so Rust panics never unwind across the C-ABI boundary.
- **Explicit Null Checks & Error Reporting**: Validate all incoming raw pointers with `ffi_helpers::null_pointer_check!` before dereferencing. Populate thread-local last-error state via `ffi_helpers::update_last_error` and return documented `FFIEnum` status codes or null pointers on failure.
- **Explicit Ownership & Pairing**: Every constructor returning a heap-allocated pointer (`*_new`, `*_boxed`, or owned C string) MUST have a paired deallocator (`*_free`). Clearly document ownership transfer semantics (e.g., whether `*_insert` takes ownership of a boxed probe or expects a cloned handle).
- **Thread Safety & Runtime Isolation**: Probes and shared state crossing into the HaMS background Tokio runtime MUST be `Send + Sync`. Keep the HaMS async runtime isolated on its dedicated background thread so foreign host languages do not need to manage a Rust async runtime.
- **Safe Wrapper Parity (`hamsrs`)**: Every C-API capability exposed by `hams` MUST be wrapped safely in `hamsrs` using opaque handle structs, RAII `Drop` implementations, `Arc`-backed `Send + Sync` handles, and zero raw pointers exposed in the public safe API.

## Cross-Boundary Logging Standards (`ffi-log2`)

- **Unified Host Logging**: Internal logs emitted by `libhams` MUST flow through the host application's logging backend via `ffi-log2` (`LogParam` callbacks for `enabled`, `log`, and `flush`) rather than printing directly to `stdout`/`stderr`.
- **Single Initialization**: `hams_logger_init` should be invoked once during host startup before instantiating HaMS instances so startup and preflight diagnostics are captured cleanly.

## Error Handling & Configuration Standards

- **Typed Error Enums (`thiserror`)**: Domain errors in `hams` and `hamsrs` MUST use typed error enums deriving `thiserror::Error` (`HamsError`), avoiding ad-hoc `Result<_, String>` returns. Propagate errors with `?` and never silently swallow fallible results.
- **Parse, Don't Validate**: Parse network addresses (`SocketAddr`), URLs (`Url`), durations, and C strings (`CStr` / `CString`) into strong domain types at the API/FFI boundary.
- **Graceful Shutdown Integrity**: Shutdown triggers (OS signals `SIGTERM`/`SIGINT`/`SIGQUIT`/`SIGHUP`, `POST /hams/shutdown`, or explicit `stop()`) MUST cancel the internal `CancellationToken`, invoke any registered host shutdown callback, execute configured shutdown tasks/checks, and stop the embedded HTTP server cleanly.

## Build, Test & Verification Commands

Because `hamsrs` and `sample-rust-shared` dynamically link against `libhams`, build the shared object into `target/lib/` before running workspace tests:

```bash
# 1. Build the libhams shared object and stage it for dynamic linking
cargo build -p hams
mkdir -p target/lib
# Linux:
cp target/debug/libhams.so target/lib/libhams.so
# macOS (adjust rpath ID before copying):
# install_name_tool -id @rpath/../lib/libhams.dylib target/debug/libhams.dylib
# cp target/debug/libhams.dylib target/lib/libhams.dylib

# 2. Build and run all workspace tests
cargo build
cargo test

# 3. Formatting, linting, and documentation
cargo fmt --all -- --check
cargo clippy
cargo doc --no-deps --document-private-items

# 4. Undefined behavior & memory-safety verification (where supported)
cargo miri test
```
