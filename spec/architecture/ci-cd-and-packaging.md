# Build System, CI/CD, Multi-Arch Container & Helm Packaging

- **Status**: `active`
- **Owner**: PolecatWorks (`hams`)
- **Last Updated**: `2026-12-13`
- **Related PRDs**: [HaMS Core](../prds/hams-prd.md), [Safe Rust Wrapper (`hamsrs`)](../prds/hamsrs-prd.md), [Multi-Language Reference Samples](../prds/samples-prd.md)

## Overview

This document captures the repository's build architecture, workspace dependency layout, GitHub Actions CI/CD quality gates and release pipelines, `pkg-config` + multi-architecture OCI/tarball packaging for `libhams`, and Kubernetes Helm deployment chart (`helm/hams-sample/`). Per [`AGENTS.md`](../../AGENTS.md), CI/CD, build tooling, and Helm packaging live in `spec/architecture/` rather than `spec/prds/`.

---

## End-to-End Build, Quality Gates & Release Pipeline

```mermaid
flowchart TD
    subgraph Triggers["GitHub Event Triggers"]
        PR["pull_request -> main"]
        PushMain["push -> main"]
        TagRelease["push tag v* / workflow_dispatch"]
    end

    subgraph RustCI["PR Quality Gates & Polyglot CI - rust.yml"]
        FmtGate["cargo fmt --all -- --check"]
        BuildSO["cargo build -p hams\nStage target/lib/libhams.so + hams.pc"]
        ClippyDoc["cargo clippy --workspace --all-targets -- -D warnings\nRUSTDOCFLAGS='-D warnings' cargo doc --workspace"]
        TestWS["cargo test --workspace"]
        PolyTest["Polyglot Integration\nC via pkg-config + gcc -Werror\nTypeScript via koffi\nKotlin via JNA"]
        HelmGate["helm lint helm/hams-sample\nhelm template validation"]
    end

    subgraph DockerPipeline["Multi-Arch Container Publish - docker-publish.yml"]
        PathFilter["dorny/paths-filter\n(hams, hamsrs, ffi-log2, Cargo.toml, Dockerfile)"]
        MatrixBuild["Matrix: linux/amd64 + linux/arm64\ncargo-chef + cargo test -p hams -p hamsrs\nFROM scratch: libhams.so + headers + hams.pc"]
        MergeManifest["docker buildx imagetools create\nghcr.io/polecatworks/hams (:main, :latest, :sha)"]
    end

    subgraph ReleasePipeline["Tagged Release Artifacts - release.yml"]
        RelMatrix["Matrix: linux-x86_64, linux-aarch64, macos-aarch64\nscripts/package-release.sh"]
        SmokeArchive["Extract archive & smoke-test\npkg-config + sample-c/hello.c"]
        UploadGH["Attach hams-tag-platform.tar.gz + .sha256 + SHA256SUMS.txt\nto GitHub Release"]
    end

    PR --> FmtGate --> BuildSO --> ClippyDoc --> TestWS --> PolyTest --> HelmGate
    PR --> PathFilter
    PushMain --> PathFilter
    PathFilter -->|"Core or workspace changed"| MatrixBuild --> MergeManifest
    TagRelease --> RelMatrix --> SmokeArchive --> UploadGH
```

---

## 1. Repository & Workspace Layout

### Cargo Workspace (`Cargo.toml`)
- **Workspace Members**: `ffi-log2`, `hams`, `hamsrs`, `sample-rust-shared`, and `sample-rust-static` are all unified under root `[workspace] members` so `cargo fmt --all`, `cargo clippy --workspace`, `cargo test --workspace`, and `cargo doc --workspace` enforce uniform zero-warning hygiene across every crate.
- **Consolidated Workspace Profiles**: `[profile.dev]` (`rpath = true`) and `[profile.release]` (`rpath = true`, `lto = true`, `strip = "debuginfo"`, `codegen-units = 1`) live in root `Cargo.toml` (avoiding Cargo's ignored non-root profile warnings).
- **Crate Responsibilities & Dependency Slimming**:
  - `hams` — Core library compiled as both `cdylib` (`libhams.so` / `libhams.dylib`) and `rlib`. `hams/build.rs` generates both `hams/target/hams.h` via `cbindgen` and relocatable `hams/target/hams.pc`. Includes Criterion benchmark (`hams/benches/access.rs`) and HTTP integration tests (`hams/tests/integration_tests.rs`).
    - Embedded HTTP server uses `axum` 0.8 (`default-features = false`, `features = ["http1", "tokio", "json"]`, using `axum::serve(...).with_graceful_shutdown(...)` over the `hyper` 1.x / `hyper-util` stack shared with `reqwest 0.12`, eliminating `warp`).
    - Minimal targeted feature flags: `tokio` trimmed from `"full"` to exact required library features (`rt`, `net`, `signal`, `time`, `sync`, `macros`, with `io-util` and `rt-multi-thread` in `[dev-dependencies]`); `futures` replaced by `futures-util` (feature `alloc`) and `std::future::Future`; `reqwest` kept slim (`default-features = false` in `hams` lib, `default-features = false` + `features = ["json"]` in `hams` dev-deps and `sample-rust-*`).
    - Removed heavy/obsolete dependencies: removed `aquamarine` (`proc-macro-error2` future-incompat warning eliminated; architectural Mermaid diagrams live cleanly in `spec/`) and removed `cargo-tarpaulin` from `hams` `[dev-dependencies]` (eliminating the duplicate `hyper 0.14` / `http 0.2` / `openssl` / `reqwest 0.11` graph when running workspace tests).
  - `ffi-log2` — Cross-FFI logging bridge using thread-safe `std::sync::OnceLock<LogParam>` (eliminating `static mut` UB warnings) and generating `ffi-log2/target/ffi-log2.h` via `cbindgen`.
  - `hamsrs` — Safe Rust wrapper crate dynamically linked against `libhams`, with `Send + Sync` tests (`hamsrs/tests/send_sync.rs`).
  - `sample-rust-shared` — Reference Rust service consuming `hamsrs` + `ffi-log2` with YAML configuration (`figment`), `clap` CLI (`start`, `validate`, `test`), and slimmed runtime dependencies.
  - `sample-rust-static` — Reference Rust service consuming `hams` directly as an `rlib` with native Rust closures and slimmed runtime dependencies.

### Autotools & Polyglot Samples (`configure.ac`, `Makefile.am`, `buildFromClean.sh`)
- `sample-c/` — C11 consumer compiling against generated headers and `hams.pc` (`PKG_CONFIG_PATH`), with live POSIX HTTP probe & Prometheus verification.
- `sample-ts/` — Node.js 22 / TypeScript 5 consumer using `koffi` with `node:test` integration tests against live HaMS HTTP endpoints.
- `sample-kotlin/` — Kotlin 2.x / JDK 21 Maven project using JNA with JUnit integration tests covering `ffi-log2` logging, Java interop, Prometheus callbacks, and live HTTP probes.
- `Makefile.am` provides local developer targets (`cargo-build`, `cargo-test`, `cargo-fmt`, `cargo-clippy`, `cargo-miri-watch`, `cargo-criterion`, `docker`, `dockerx`).

---

## 2. Multi-Stage `cargo-chef` Container Build (`Dockerfile`)

The root `Dockerfile` packages the compiled Linux shared object, headers, and `pkg-config` metadata for downstream multi-stage container builds:
1. **`chef` / `planner`**: Uses `lukemathwalker/cargo-chef:latest-rust-1` to generate `recipe.json`.
2. **`dev`**: Installs `cargo-watch` and cooks debug dependencies for containerized development.
3. **`buildcacherelease`**: Cooks release dependencies (`cargo chef cook --release`).
4. **`build`**: Copies source, builds `hams` (generating `hams/target/hams.h`, `hams/target/hams.pc`, and `ffi-log2/target/ffi-log2.h`), stages `target/lib/libhams.so`, runs `LD_LIBRARY_PATH=/app/target/lib cargo test -p hams -p hamsrs`, and builds `cargo build --release -p hams` (LTO enabled, debuginfo stripped, `codegen-units = 1`).
5. **`runtime` (`FROM scratch`)**: Exports:
   - `/usr/local/lib/libhams.so`
   - `/usr/local/include/hams.h`
   - `/usr/local/include/ffi-log2.h`
   - `/usr/local/lib/pkgconfig/hams.pc`
   Existing downstream Dockerfiles doing `COPY --from=ghcr.io/polecatworks/hams:latest /usr/local/lib/libhams.so /usr/local/lib/` continue working unchanged, while C/C++ containers can copy `/usr/local/include` and `/usr/local/lib/pkgconfig/hams.pc` directly.

---

## 3. Relocatable `hams.pc` (`pkg-config`) & Release Archive Layout

### `hams.pc` Specification
`hams/build.rs` emits `hams/target/hams.pc` alongside `hams/target/hams.h` (re-running when `Cargo.toml` version metadata changes) using a relocatable `pcfiledir` prefix:

```ini
prefix=${pcfiledir}/../..
exec_prefix=${prefix}
libdir=${exec_prefix}/lib
includedir=${prefix}/include

Name: hams
Description: HaMS (Health and Monitoring System) C-ABI shared library
Version: 0.3.0
Libs: -L${libdir} -Wl,-rpath,${libdir} -lhams
Libs.private: -lpthread -ldl -lm
Cflags: -I${includedir}
```

### Relocatable Release Tarball Layout (`scripts/package-release.sh`)
`scripts/package-release.sh` builds/stages a self-contained relocatable archive `hams-<version>-<platform>.tar.gz` and matching `<tarball>.sha256` with this layout:

```text
hams-<version>-<platform>/
├── include/
│   ├── ffi-log2.h
│   └── hams.h
└── lib/
    ├── libhams.so          (or libhams.dylib on macOS with @rpath install_name)
    └── pkgconfig/
        └── hams.pc
```

- Because `prefix=${pcfiledir}/../..`, extracting the archive anywhere (e.g., `/opt/hams` or `/tmp/hams-sdk`) and pointing `PKG_CONFIG_PATH=<extracted>/lib/pkgconfig` lets C/C++ build systems compile and link seamlessly via `pkg-config --cflags --libs hams`, matching standard `/usr/local` container installations with zero path rewriting.
- When staging in a local workspace (`target/lib/libhams.so` + `target/lib/pkgconfig/hams.pc` + copied headers in `target/include/`), `PKG_CONFIG_PATH=$PWD/target/lib/pkgconfig pkg-config --cflags --libs hams` resolves against the exact same relocatable layout.

---

## 4. GitHub Actions Workflows (`.github/workflows/`)

- **`rust.yml`**: Runs on `pull_request` to `main` on `ubuntu-latest`:
  1. Enforces `cargo fmt --all -- --check`.
  2. Builds `hams`, stages `target/lib/libhams.so`, `target/include/{hams,ffi-log2}.h`, and `target/lib/pkgconfig/hams.pc`.
  3. Enforces `cargo clippy --workspace --all-targets -- -D warnings`.
  4. Enforces `RUSTDOCFLAGS="-D warnings" cargo doc --workspace --no-deps --document-private-items`.
  5. Builds and executes `cargo test --workspace --verbose`.
  6. Exercises `pkg-config --cflags --libs hams` to compile and run `sample-c/hello.c` (`gcc -std=c11 -Wall -Wextra -Werror`), runs `sample-ts` (`npm ci && npm test` on Node 22), and runs `sample-kotlin` (`mvn -B -s maven-settings.xml test` on Temurin JDK 21).
  7. Validates the Helm chart with `helm lint helm/hams-sample` and `helm template hams-sample helm/hams-sample`.
- **`docker-publish.yml`**: Runs on `push` and `pull_request` to `main`:
  - Uses `dorny/paths-filter@v3` watching `Cargo.toml`, `hams/**`, `hamsrs/**`, `ffi-log2/**`, `Dockerfile`, and `.github/workflows/docker-publish.yml`.
  - Builds natively on `ubuntu-24.04` (`linux/amd64`) and `ubuntu-24.04-arm` (`linux/arm64`) with GitHub Actions Buildx cache (`type=gha`).
  - Pushes digests to `ghcr.io/polecatworks/hams/dev` on PRs and `ghcr.io/polecatworks/hams` on `main`, then merges a multi-arch OCI manifest index tagged with `main`, `latest`, and full commit `sha`.
- **`release.yml`**: Runs on `push.tags: ["v*"]` and `workflow_dispatch`:
  - Builds native release artifacts across a 3-target matrix: `linux-x86_64` (`ubuntu-24.04`), `linux-aarch64` (`ubuntu-24.04-arm`), and `macos-aarch64` (`macos-latest`).
  - Packages `hams-<tag>-<platform>.tar.gz` + `.sha256` via `scripts/package-release.sh`, extracts each archive into a fresh temp directory to run a `pkg-config` + `sample-c/hello.c` compile/execute smoke test, and uploads tarballs + combined `SHA256SUMS.txt` on tag pushes (`softprops/action-gh-release` / `gh release`).

---

## 5. Reference Kubernetes Helm Chart (`helm/hams-sample/`)

Provides a starter application chart demonstrating how a Kubernetes workload integrates with HaMS:
- **Config Validation Init Container**: Runs `sample-rust-shared --config /config/config.yaml validate` in `initContainers` to fail fast on malformed ConfigMaps before the main container starts.
- **Dedicated Health Port & Prefix**: Exposes business traffic on `service.internalPort` (`8080`) and HaMS operational endpoints on `health.port` (`8079`, named `health-http`) with configurable `health.prefix` (default `/hams`).
- **Kubernetes Probes & Lifecycle Hooks**: Configures `startupProbe` (`{{ .Values.health.prefix }}/startup`), `livenessProbe` (`{{ .Values.health.prefix }}/alive`), `readinessProbe` (`{{ .Values.health.prefix }}/ready`), and `lifecycle.preStop` (`{{ .Values.health.prefix }}/shutdown`) `httpGet` against `health-http`.
- **Standard K8s Resources**: Includes `Deployment`, `Service`, `ConfigMap` (with config checksum annotation), `ServiceAccount`, optional `Ingress`, and optional `HorizontalPodAutoscaler`.

---

## 6. Known Packaging & CI Gaps to Track via Future Specs

1. **Helm probe path alignment** *(resolved in [Spec 04](../specs/04-helm-probe-paths-and-polyglot-samples-spec.md))*: `helm/hams-sample` defaults `health.prefix` to `/hams` and configures `startupProbe`, `livenessProbe`, `readinessProbe`, and `preStop` against `/hams/{startup,alive,ready,shutdown}`.
2. **Polyglot CI verification** *(resolved in [Spec 05](../specs/05-polyglot-sample-modernization-and-ci-tests-spec.md))*: `.github/workflows/rust.yml` executes live end-to-end integration tests for `sample-c`, `sample-ts` (Node 22 + `koffi`), and `sample-kotlin` (JDK 21 + JNA) on every pull request.
3. **Slimmed dependencies, Axum HTTP migration, enforced CI quality gates, `hams.pc`, & release tarballs** *(resolved in [Spec 09](../specs/09-slim-deps-axum-ci-gates-and-packaging-spec.md))*: Dropped `cargo-tarpaulin` dev-dep, `aquamarine`, and `warp` (migrating embedded HTTP server to `axum` 0.8 with minimal features `http1`, `tokio`, `json`); enforced `cargo fmt --check`, `cargo clippy --workspace --all-targets -- -D warnings`, `RUSTDOCFLAGS="-D warnings" cargo doc`, and `helm lint` in `rust.yml`; shipped relocatable `hams.pc` + headers in `Dockerfile` and `.github/workflows/release.yml` tarballs.
4. **Future follow-ups**: Automated crates.io publishing for `ffi-log2`, `hams`, and `hamsrs`, plus optional Miri checks once FFI test coverage under Miri expands.
