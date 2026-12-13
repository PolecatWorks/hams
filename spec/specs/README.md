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

*No implementation specs have been authored yet — the existing codebase baseline is captured in [`spec/prds/`](../prds/README.md) and [`spec/architecture/`](../architecture/README.md). Add numbered specs here before implementing new features or contract fixes.*
