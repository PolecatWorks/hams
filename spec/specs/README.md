# Specifications (Specs)

This directory contains the detailed technical specifications and Test-Driven Development (TDD) contracts derived from the Product Requirements Documents in [`spec/prds/`](../prds/README.md) and architecture contracts in [`spec/architecture/`](../architecture/README.md).

## Spec Lifecycle

*   **`draft`**: Actively being authored or refined prior to implementation. Modifications are allowed **only** while in `draft` status.
*   **`complete`**: Marked once the spec features and tests are fully implemented. **Cannot be modified** except to transition its status to `deprecated`.
*   **`deprecated`**: Marked when a historical spec is superseded by a newer spec. Preserved for auditability.

## Authoring Convention

Name new spec files sequentially as `NN-<short-kebab-title>-spec.md` (starting at `01-...-spec.md`) and include:
- Status (`draft` | `complete` | `deprecated`) and parent PRD / Architecture link.
- Concrete C-ABI signatures, Rust types/modules, memory ownership rules, and HTTP payload contracts.
- Test strategy covering unit tests, FFI boundary tests, HTTP integration tests, `Send + Sync` tests, and Miri verification where applicable.

## Index of Specifications

*   [01. C-ABI / FFI Signature Alignment & Memory-Safety Fixes](./01-ffi-signature-and-memory-safety-spec.md) - `complete`
*   [02. Millisecond Watchdog Interface & Monotonic Clock for Kick Probe](./02-kick-probe-monotonic-ms-spec.md) - `complete`
*   [03. Safe Closure-Based Prometheus Metrics & Cross-Boundary FFI Last-Error Forwarding](./03-safe-prometheus-closure-and-ffi-error-forwarding-spec.md) - `complete`
*   [04. Helm Probe Path Alignment, Self-Contained `hams.h`, & Polyglot Sample C-API Parity](./04-helm-probe-paths-and-polyglot-samples-spec.md) - `complete`
*   [05. Polyglot Sample Modernization & Automated CI Integration Tests (C, TypeScript, Kotlin)](./05-polyglot-sample-modernization-and-ci-tests-spec.md) - `complete`
*   [06. Graceful Traffic-Drain State, At-Most-Once Shutdown, & Synchronous Startup Bind Verification](./06-graceful-drain-and-synchronous-bind-spec.md) - `complete`
*   [07. Probe Architecture Simplification, Polyglot Custom Probe C-API, Shared Async HTTP Client & Dead-Code Cleanup](./07-probe-architecture-and-custom-probe-capi-spec.md) - `complete`
*   [08. Probe Observability & Resilience (Timeouts, Single-Flight TTL Caching, Verbose Diagnostics & Built-In Prometheus Metrics)](./08-probe-observability-and-resilience-spec.md) - `complete`
*   [09. Slim Dependencies, Axum HTTP Migration, Enforced CI Quality Gates, Relocatable `hams.pc`, & Release Packaging](./09-slim-deps-axum-ci-gates-and-packaging-spec.md) - `complete`
*   [10. Build-Once Container Promotion (`tree-<HASH>`), Unified Workspace Versioning, Strategy 2 Auto-Tag Release Flow, & GHCR Retention](./10-build-once-promote-ci-and-workspace-versioning-spec.md) - `complete`
*   [11. Checkout-Free `gh release` Repository Targeting Fix, `v0.3.0` Release Publication, & Top-Level `README.md` Modernization](./11-release-repo-flag-and-readme-refresh-spec.md) - `complete`
*   [12. Kubernetes-Aware Secret Directory Watcher (`hams::watcher`) & Built-In Metrics Integration](./12-secret-watcher-spec.md) - `complete`
