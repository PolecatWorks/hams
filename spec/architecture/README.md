# Architecture, Contracts & Platform Standards (`hams`)

This directory holds cross-cutting technical architecture documents, canonical C-ABI / FFI contracts, HTTP operational endpoint specifications, and CI/CD & packaging standards for **HaMS**. Product capabilities belong in [`spec/prds/`](../prds/README.md); ephemeral TDD implementation plans live in [`spec/specs/`](../specs/README.md).

## Architecture & Platform Documents

| Document | Scope |
| :--- | :--- |
| [c-abi-and-ffi-contract.md](./c-abi-and-ffi-contract.md) | Canonical C-ABI shared object contract (`libhams.so` / `libhams.dylib`), `cbindgen` headers (`hams.h`, `ffi-log2.h`), opaque handle ownership, `FFIEnum` / `ffi_helpers` error protocol, opaque `Arc`-backed polymorphic probes (including custom C callbacks), `ffi-log2` logging ABI, `hamsrs` dynamic linking / `rpath`, and `/hams/*` HTTP operational endpoints. |
| [ci-cd-and-packaging.md](./ci-cd-and-packaging.md) | Rust workspace & autotools build layout, GitHub Actions PR checks (`.github/workflows/rust.yml`), multi-arch `cargo-chef` scratch container publishing to GHCR (`.github/workflows/docker-publish.yml`), and Kubernetes sample Helm chart (`helm/hams-sample/`). |

## Downstream Cross-Repo Consumers
- **`PolecatWorks/Graphrag`**: Consumes HaMS as an embedded Kubernetes health & Prometheus metrics sidecar listener (`:8079`), documented in `PolecatWorks/Graphrag` (`spec/architecture/backend-foundations.md`).
