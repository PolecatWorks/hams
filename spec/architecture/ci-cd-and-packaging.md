# Build System, CI/CD, Multi-Arch Container & Helm Packaging

- **Status**: `active`
- **Owner**: PolecatWorks (`hams`)
- **Last Updated**: `2026-12-13`
- **Related PRDs**: [HaMS Core](../prds/hams-prd.md), [Safe Rust Wrapper (`hamsrs`)](../prds/hamsrs-prd.md), [Multi-Language Reference Samples](../prds/samples-prd.md)

## Overview

This document captures the repository's build architecture, GitHub Actions CI/CD pipelines, multi-architecture OCI container distribution for `libhams.so`, and Kubernetes Helm deployment chart (`helm/hams-sample/`). Per [`AGENTS.md`](../../AGENTS.md), CI/CD, build tooling, and Helm packaging live in `spec/architecture/` rather than `spec/prds/`.

---

## End-to-End Build & Release Pipeline

```mermaid
flowchart TD
    subgraph Triggers["GitHub Event Triggers"]
        PR["pull_request -> main"]
        PushMain["push -> main"]
    end

    subgraph RustCI["PR Build & Test (.github/workflows/rust.yml)"]
        BuildSO["cargo build -p hams\nStage target/lib/libhams.so"]
        BuildWS["cargo build (workspace)"]
        TestWS["cargo test (workspace)"]
    end

    subgraph DockerPipeline["Multi-Arch Container Publish (.github/workflows/docker-publish.yml)"]
        PathFilter["dorny/paths-filter\n(hams/**, hamsrs/**, ffi-log2/**)"]
        MatrixBuild["Matrix: linux/amd64 + linux/arm64\ncargo-chef + cargo test -p hams -p hamsrs\nFROM scratch -> /usr/local/lib/libhams.so"]
        MergeManifest["docker buildx imagetools create\nghcr.io/polecatworks/hams (:main, :latest, :sha)"]
        CISuccess["CI Success Gate"]
    end

    PR --> BuildSO --> BuildWS --> TestWS
    PR --> PathFilter
    PushMain --> PathFilter
    PathFilter -->|"Core crates changed"| MatrixBuild --> MergeManifest --> CISuccess
    PathFilter -->|"No core crate changes"| CISuccess
```

---

## 1. Repository & Workspace Layout

### Cargo Workspace (`Cargo.toml`)
- `hams` — Core library compiled as both `cdylib` (`libhams.so` / `libhams.dylib`) and `rlib`, generating `hams.h` via `cbindgen`. Includes Criterion benchmark (`hams/benches/access.rs`) and HTTP integration tests (`hams/tests/integration_tests.rs`).
- `hamsrs` — Safe Rust wrapper crate dynamically linked against `libhams`, with `Send + Sync` tests (`hamsrs/tests/send_sync.rs`).
- `sample-rust-shared` — Reference Rust service consuming `hamsrs` + `ffi-log2` with YAML configuration (`figment`) and `clap` CLI (`start`, `validate`, `test`).
- `sample-rust-static` — Reference Rust service consuming `hams` directly as an `rlib` with native Rust closures.
- `ffi-log2` (path dependency outside `[workspace] members`) — Cross-FFI logging bridge generating `ffi-log2.h` via `cbindgen`.

### Autotools & Polyglot Samples (`configure.ac`, `Makefile.am`, `buildFromClean.sh`)
- `sample-c/` — C11 consumer compiling against generated `hams.h` and `ffi-log2.h`, with live POSIX HTTP probe & Prometheus verification.
- `sample-ts/` — Node.js 22 / TypeScript 5 consumer using `koffi` with `node:test` integration tests against live HaMS HTTP endpoints.
- `sample-kotlin/` — Kotlin 2.x / JDK 21 Maven project using JNA with JUnit integration tests covering `ffi-log2` logging, Java interop, Prometheus callbacks, and live HTTP probes.
- `Makefile.am` also provides developer helper targets (`cargo-build`, `cargo-test`, `cargo-fmt`, `cargo-clippy`, `cargo-miri-watch`, `cargo-coverage`, `cargo-criterion`, `docker`, `dockerx`).

---

## 2. Multi-Stage `cargo-chef` Container Build (`Dockerfile`)

The root `Dockerfile` packages the compiled Linux shared object for downstream multi-stage container builds:
1. **`chef` / `planner`**: Uses `lukemathwalker/cargo-chef:latest-rust-1` to generate `recipe.json`.
2. **`dev`**: Installs `cargo-watch` and cooks debug dependencies for containerized development.
3. **`buildcacherelease`**: Cooks release dependencies (`cargo chef cook --release`).
4. **`build`**: Copies source, builds `hams` and stages `target/lib/libhams.so`, runs `LD_LIBRARY_PATH=/app/target/lib cargo test -p hams -p hamsrs`, and builds `cargo build --release -p hams` (LTO enabled, debuginfo stripped, `codegen-units = 1`).
5. **`runtime` (`FROM scratch`)**: Exports only `/usr/local/lib/libhams.so` as a minimal, zero-dependency multi-arch OCI artifact (`ghcr.io/polecatworks/hams`) that downstream service Dockerfiles can copy directly via `COPY --from=ghcr.io/polecatworks/hams:latest /usr/local/lib/libhams.so /usr/local/lib/`.

---

## 3. GitHub Actions Workflows (`.github/workflows/`)

- **`rust.yml`**: Runs on `pull_request` to `main` on `ubuntu-latest`. Caches `**/target`, builds `hams` and stages `target/lib/libhams.so`, runs `cargo build --verbose` and `cargo test --verbose`, and runs end-to-end polyglot integration tests against `target/lib/libhams.so` across:
  - **C (`sample-c`)**: Compiles `sample-c/hello.c` (`gcc -std=c11 -Wall -Wextra -Werror`) against generated `hams.h` / `ffi-log2.h` and executes live HTTP/probe/Prometheus assertions.
  - **TypeScript (`sample-ts`)**: Installs dependencies (`npm ci`) on Node.js 22 and runs `npm test` (`tsc` + `node --test`) via `koffi`.
  - **Kotlin / JVM (`sample-kotlin`)**: Runs `mvn -B test` on Temurin JDK 21 via JNA.
- **`docker-publish.yml`**: Runs on `push` and `pull_request` to `main`.
  - Uses `dorny/paths-filter@v3` watching `hams/**`, `hamsrs/**`, `ffi-log2/**`, `Dockerfile`, and `.github/workflows/docker-publish.yml`.
  - Builds natively on `ubuntu-24.04` (`linux/amd64`) and `ubuntu-24.04-arm` (`linux/arm64`) with GitHub Actions Buildx cache (`type=gha`).
  - Pushes digests to `ghcr.io/polecatworks/hams/dev` on PRs and `ghcr.io/polecatworks/hams` on `main`, then merges a multi-arch OCI manifest index tagged with `main`, `latest`, and full commit `sha`.

---

## 4. Reference Kubernetes Helm Chart (`helm/hams-sample/`)

Provides a starter application chart demonstrating how a Kubernetes workload integrates with HaMS:
- **Config Validation Init Container**: Runs `sample-rust-shared --config /config/config.yaml validate` in `initContainers` to fail fast on malformed ConfigMaps before the main container starts.
- **Dedicated Health Port & Prefix**: Exposes business traffic on `service.internalPort` (`8080`) and HaMS operational endpoints on `health.port` (`8079`, named `health-http`) with configurable `health.prefix` (default `/hams`).
- **Kubernetes Probes & Lifecycle Hooks**: Configures `startupProbe` (`{{ .Values.health.prefix }}/startup`), `livenessProbe` (`{{ .Values.health.prefix }}/alive`), `readinessProbe` (`{{ .Values.health.prefix }}/ready`), and `lifecycle.preStop` (`{{ .Values.health.prefix }}/shutdown`) `httpGet` against `health-http`.
- **Standard K8s Resources**: Includes `Deployment`, `Service`, `ConfigMap` (with config checksum annotation), `ServiceAccount`, optional `Ingress`, and optional `HorizontalPodAutoscaler`.

---

## 5. Known Packaging & CI Gaps to Track via Future Specs

1. **Helm probe path alignment** *(resolved in [Spec 04](../specs/04-helm-probe-paths-and-polyglot-samples-spec.md))*: `helm/hams-sample` now defaults `health.prefix` to `/hams` and configures `startupProbe`, `livenessProbe`, `readinessProbe`, and `preStop` against `/hams/{startup,alive,ready,shutdown}`.
2. **Polyglot CI verification** *(resolved in [Spec 05](../specs/05-polyglot-sample-modernization-and-ci-tests-spec.md))*: `.github/workflows/rust.yml` now executes live end-to-end integration tests for `sample-c`, `sample-ts` (Node 22 + `koffi`), and `sample-kotlin` (JDK 21 + JNA) on every pull request. Remaining CI gates to consider: `cargo fmt --check`, `cargo clippy`, `helm lint helm/hams-sample`, and Miri checks.
3. **Crate & header release automation**: Versioned publishing of `hams`, `hamsrs`, and `ffi-log2` (plus downloadable `libhams` + `hams.h` release archives) is not yet automated.
