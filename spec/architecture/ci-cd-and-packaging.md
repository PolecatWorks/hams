# Build System, CI/CD, Multi-Arch Container & Helm Packaging

- **Status**: `active`
- **Owner**: PolecatWorks (`hams`)
- **Last Updated**: `2026-12-13`
- **Related PRDs**: [HaMS Core](../prds/hams-prd.md), [Safe Rust Wrapper (`hamsrs`)](../prds/hamsrs-prd.md), [Multi-Language Reference Samples](../prds/samples-prd.md)

## Overview

This document captures the repository's build architecture, unified workspace versioning, GitHub Actions CI/CD quality gates, **Option A (build-once `tree-<HASH>` content-addressed container promotion)**, **Strategy 2 (workspace version + Release PR + auto-tag release pipeline)**, `pkg-config` + multi-architecture OCI/tarball packaging for `libhams`, and Kubernetes Helm deployment chart (`helm/hams-sample/`). Per [`AGENTS.md`](../../AGENTS.md), CI/CD, build tooling, and Helm packaging live in `spec/architecture/` rather than `spec/prds/`.

---

## End-to-End Build, Quality Gates & Release Pipeline

```mermaid
flowchart TD
    subgraph Triggers["GitHub Event Triggers"]
        PR["pull_request -> main"]
        PushMain["push -> main (Rebase & Merge)"]
        TagRelease["push tag v* / workflow_dispatch"]
        Nightly["schedule cron '0 0 * * *'"]
    end

    subgraph RustCI["PR Quality Gates & Polyglot CI - rust.yml"]
        FmtGate["cargo fmt --all -- --check\n+ Swatinem/rust-cache@v2"]
        BuildSO["cargo build -p hams\nStage target/lib/libhams.so + headers + hams.pc"]
        ClippyDoc["cargo clippy --workspace --all-targets -- -D warnings\nRUSTDOCFLAGS='-D warnings' cargo doc --workspace"]
        TestWS["cargo test --workspace"]
        PolyTest["Polyglot Integration\nC via pkg-config + gcc -Werror\nTypeScript via koffi\nKotlin via JNA"]
        HelmGate["helm lint helm/hams-sample\nhelm template validation"]
    end

    subgraph DockerPipeline["Build-Once & Promote Container Pipeline - docker-publish.yml"]
        PathFilter["dorny/paths-filter\n(Cargo.toml, hams, hamsrs, ffi-log2, Dockerfile)"]
        TreeCheck["check-image: compute CONTENT_HASH via git ls-tree\ninspect ghcr.io/polecatworks/hams:tree-CONTENT_HASH"]
        MatrixBuild["Matrix: linux/amd64 + linux/arm64 (cache miss)\nregistry :buildcache-arch + GHA cache\nFROM scratch: libhams.so + headers + hams.pc"]
        MergeManifest["merge: docker buildx imagetools create\n:tree-CONTENT_HASH (+ :main, :latest, :sha if main)"]
        RetagMain["retag (cache hit on main/tag):\n:tree-CONTENT_HASH -> :main, :latest, :sha or :vX.Y.Z, :vX.Y"]
        CISuccess["CI Success Aggregator"]
    end

    subgraph ReleasePipeline["Strategy 2 Workspace Version Auto-Tag & SDK Release - release.yml"]
        CheckVersion["check-release: compare root Cargo.toml\nworkspace.package.version vs refs/tags/vX.Y.Z"]
        CreateTag["push annotated tag vX.Y.Z via GITHUB_TOKEN\n(no-op in ~5s if tag exists)"]
        PromoteContainer["Promote container tags via\ndocker-publish.yml (workflow_call: :vX.Y.Z, :vX.Y)"]
        RelMatrix["Matrix: linux-x86_64, linux-aarch64, macos-aarch64\nscripts/package-release.sh --verify"]
        UploadGH["Attach tarballs + .sha256 + SHA256SUMS.txt\nto GitHub Release"]
    end

    subgraph Cleanup["Registry Retention - cleanup-dev-packages.yml"]
        PruneGHCR["snok/container-retention-policy@v2.2.1 (org)\nPrune hams & hams/dev > 2w\nPreserve main, latest, buildcache-*, v*.*.*, *.*.*"]
    end

    PR --> FmtGate --> BuildSO --> ClippyDoc --> TestWS --> PolyTest --> HelmGate
    PR --> PathFilter
    PushMain --> PathFilter
    PathFilter -->|"Core changed"| TreeCheck
    PathFilter -->|"No core change"| CISuccess
    TreeCheck -->|"exists != true"| MatrixBuild --> MergeManifest --> CISuccess
    TreeCheck -->|"exists == true on main"| RetagMain --> CISuccess
    TreeCheck -->|"exists == true on PR"| CISuccess

    PushMain --> CheckVersion
    CheckVersion -->|"Tag vX.Y.Z absent"| CreateTag --> PromoteContainer & RelMatrix --> UploadGH
    TagRelease -->|"Validate tag == v[workspace_version]"| PromoteContainer & RelMatrix --> UploadGH
    Nightly --> PruneGHCR
```

### Strategy 2 Release PR -> Rebase-Merge -> Auto-Tag -> Zero-Rebuild Promotion

Because `PolecatWorks/hams` enforces **`allowed_merge_methods: ["rebase"]`** and **`strict_required_status_checks_policy: true`** (without Merge Queue), clicking *Rebase and merge* rewrites committer metadata and produces a **new commit SHA** on `main` (e.g. PR #75 head `e177ca5` became `97ae612` on `main`), whereas the Git tree object (`9f534154...`) and filtered `git ls-tree` digest stay **100% identical**. Keying immutable OCI manifests on `:tree-<CONTENT_HASH>` guarantees zero-rebuild promotion across PR → `main` → `vX.Y.Z` release tags:

```mermaid
sequenceDiagram
    autonumber
    participant Dev as Developer (scripts/bump-version.sh)
    participant PR as Pull Request -> main
    participant Rust as rust.yml (CI Gates)
    participant Docker as docker-publish.yml (GHCR)
    participant Rel as release.yml (Main & Releases)

    Dev->>PR: Bump Cargo.toml [workspace.package] 0.3.0 -> 0.4.0 (release/v0.4.0)
    PR->>Rust: cargo fmt, clippy -D warnings, doc -D warnings, tests, C/TS/Kotlin, helm
    PR->>Docker: check-image computes CONTENT_HASH via git ls-tree
    Note over Docker: Cache miss -> builds linux/amd64 + linux/arm64 ONCE
    Docker->>Docker: Merge multi-arch manifest -> :tree-<CONTENT_HASH>

    Dev->>PR: Click Rebase & Merge -> main gets new commit SHA (identical tree!)
    PR->>Docker: push -> main computes exact same CONTENT_HASH -> manifest exists!
    Docker->>Docker: retag (~15s, zero compile): :tree-<CONTENT_HASH> -> :main, :latest, :sha-<MAIN_SHA>

    PR->>Rel: check-release reads workspace.package.version (0.4.0)
    Note over Rel: Tag refs/tags/v0.4.0 missing -> create annotated tag v0.4.0 in-workflow
    par Zero-Rebuild Container Promotion & Multi-OS Tarballs
        Rel->>Docker: workflow_call(promote_tag=v0.4.0): :tree-<CONTENT_HASH> -> :v0.4.0, :v0.4
        Rel->>Rel: package matrix (linux-x86_64, linux-aarch64, macos-aarch64) + --verify
    end
    Rel->>Rel: Create GitHub Release v0.4.0 with tarballs + SHA256SUMS.txt
```

---

## 1. Repository & Workspace Layout

### Cargo Workspace (`Cargo.toml`)
- **Workspace Members**: `ffi-log2`, `hams`, `hamsrs`, `sample-rust-shared`, and `sample-rust-static` are all unified under root `[workspace] members` so `cargo fmt --all`, `cargo clippy --workspace`, `cargo test --workspace`, and `cargo doc --workspace` enforce uniform zero-warning hygiene across every crate.
- **Unified Workspace Package & Version (`[workspace.package]`)**:
  - Root `Cargo.toml` defines the single authoritative version and shared metadata:
    ```toml
    [workspace.package]
    version = "0.3.0"
    edition = "2024"
    authors = ["Ben Greene <BenJGreene@gmail.com>"]
    ```
  - All 5 workspace crates (`ffi-log2`, `hams`, `hamsrs`, `sample-rust-shared`, `sample-rust-static`) inherit `version.workspace = true` (eliminating version drift across `hams_version()`, `GET /hams/version`, `hams.pc`, and `hamsrs::VERSION`). Shared Rust `edition = "2024"` / `authors` are inherited cleanly (`ffi-log2` retains `edition = "2021"`).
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

## 3. Relocatable `hams.pc` (`pkg-config`) & Release Helpers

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
`scripts/package-release.sh` reads the canonical workspace version from root `Cargo.toml` (`[workspace.package]`), validates `--version` matches `v<workspace_version>` when invoked for release packaging, and produces `hams-<version>-<platform>.tar.gz` + matching `<tarball>.sha256` with this layout:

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

### Release PR Bump Helper (`scripts/bump-version.sh`)
`scripts/bump-version.sh <X.Y.Z>` validates strict SemVer, cuts a clean `release/v<X.Y.Z>` branch (or `--no-branch` in place), updates `[workspace.package] version` in root `Cargo.toml` (and `helm/hams-sample/Chart.yaml` `appVersion`), verifies `cargo check --workspace`, and leaves a single clean Release PR ready to review and **Rebase and merge**.

---

## 4. GitHub Actions Workflows (`.github/workflows/`)

- **`rust.yml`**: Runs on `pull_request` to `main` on `ubuntu-latest`:
  1. Uses `Swatinem/rust-cache@v2` for clean incremental Cargo artifact caching.
  2. Enforces `cargo fmt --all -- --check`.
  3. Builds `hams`, stages `target/lib/libhams.so`, `target/include/{hams,ffi-log2}.h`, and `target/lib/pkgconfig/hams.pc`.
  4. Enforces `cargo clippy --workspace --all-targets -- -D warnings`.
  5. Enforces `RUSTDOCFLAGS="-D warnings" cargo doc --workspace --no-deps --document-private-items`.
  6. Builds and executes `cargo test --workspace --verbose`.
  7. Exercises `pkg-config --cflags --libs hams` to compile and run `sample-c/hello.c` (`gcc -std=c11 -Wall -Wextra -Werror`), runs `sample-ts` (`npm ci && npm test` on Node 22), and runs `sample-kotlin` (`mvn -B -s maven-settings.xml test` on Temurin JDK 21).
  8. Validates the Helm chart with `helm lint helm/hams-sample` and `helm template hams-sample helm/hams-sample`.
- **`docker-publish.yml`** *(Option A — Build-Once & Promote via `tree-<HASH>`)*:
  - Runs on `pull_request` to `main`, `push` to `main`, `push.tags: ["v*"]`, and `workflow_call` (with optional `promote_tag` input from `release.yml`).
  - `check-paths` uses `dorny/paths-filter@v3` watching `Cargo.toml`, `hams/**`, `hamsrs/**`, `ffi-log2/**`, `Dockerfile`, and `.github/workflows/docker-publish.yml` (always enabled for `v*` tag / `workflow_call` promotion).
  - `check-image` checks out full history (`fetch-depth: 0`), computes `CONTENT_HASH` over those core paths using `git ls-tree -r HEAD`, and runs `docker manifest inspect ghcr.io/polecatworks/hams:tree-${CONTENT_HASH}`.
  - All images publish directly to `ghcr.io/polecatworks/hams` (eliminating the separate `/dev` package repository).
  - On cache miss (`exists != 'true'`): `build` runs natively on `ubuntu-24.04` (`linux/amd64`) and `ubuntu-24.04-arm` (`linux/arm64`) with both registry (`type=registry,ref=ghcr.io/polecatworks/hams:buildcache-<arch>`) and GitHub Actions Buildx cache (`type=gha`), then `merge` creates a multi-arch OCI manifest index tagged with `tree-${CONTENT_HASH}` (plus `main`, `latest`, and `sha-<HEAD>` if run directly on `main`, or `vX.Y.Z` / `vX.Y` on tag/promotion).
  - On cache hit (`exists == 'true'`):
    - On `pull_request`: skips `build`, `merge`, and `retag` completely.
    - On `push` to `main` (Rebase & Merge): `retag` promotes `:tree-${CONTENT_HASH}` → `:main`, `:latest`, and `:sha-${GITHUB_SHA}` in ~15 seconds via `docker buildx imagetools create` with zero Rust compilation.
    - On `v*` tag or `workflow_call(promote_tag)`: `retag` promotes `:tree-${CONTENT_HASH}` → `:vX.Y.Z` and `:vX.Y` (plus `:X.Y.Z` if needed) with zero Rust compilation.
  - `ci-success` (`CI Success`): required branch-protection aggregator ensuring every path passes cleanly.
- **`release.yml`** *(Strategy 2 — Unified Workspace Version + Auto-Tag & SDK Release)*:
  - Runs on `push` to `main`, `push.tags: ["v*"]`, and `workflow_dispatch`.
  - **`check-release`**: Reads `[workspace.package] version` from root `Cargo.toml`:
    - On `push` to `main`: checks `git ls-remote --tags origin "refs/tags/v${VER}"`. If the tag already exists, skips cleanly in ~5s (`needs_release=false`). If absent (meaning a Release PR bumping `[workspace.package] version` was just merged), sets `needs_release=true` and creates & pushes the annotated Git tag `v${VER}` using `GITHUB_TOKEN` (note: because `GITHUB_TOKEN`-pushed tags do not trigger recursive workflows in GitHub Actions, `release.yml` executes promotion and SDK tarball publication directly in downstream jobs of the same run).
    - On manual `push.tags: ["v*"]`: verifies `v${VER} == ${GITHUB_REF_NAME}` (failing fast if `Cargo.toml` and tag disagree) and sets `needs_release=true`.
  - **`promote-container`**: Calls `docker-publish.yml` via `workflow_call` with `promote_tag: v${VER}` so the tested `:tree-${CONTENT_HASH}` image is promoted to `:v${VER}` and `:v<major>.<minor>` without rebuilding.
  - **`package`**: Runs natively across `linux-x86_64` (`ubuntu-24.04`), `linux-aarch64` (`ubuntu-24.04-arm`), and `macos-aarch64` (`macos-latest`), executing `scripts/package-release.sh --version "${RELEASE_TAG}" --platform "${{ matrix.platform }}" --output-dir dist --verify`.
  - **`publish`**: Downloads matrix tarballs, writes sorted `SHA256SUMS.txt`, and publishes/updates GitHub Release `${RELEASE_TAG}` via `gh release` (`-R "${GITHUB_REPOSITORY}" --verify-tag`) using `GITHUB_TOKEN` without requiring a `.git` checkout. `workflow_dispatch` also accepts an optional `publish: true` boolean to re-publish an existing matching release tag idempotently.
  - *(Note on Automated Release PR Creation)*: `PolecatWorks/hams` has `can_approve_pull_request_reviews: false`, and PRs opened with `GITHUB_TOKEN` do not trigger required PR status checks without a custom PAT or GitHub App token. Therefore, automated `release-plz` Release PR bots remain an optional future enhancement if a repo secret/GitHub App is added; cutting Release PRs via `scripts/bump-version.sh` and automatically tagging/promoting/releasing on merge uses zero extra secrets.
- **`cleanup-dev-packages.yml`**:
  - Runs daily (`0 0 * * *`) and via `workflow_dispatch` with `permissions: packages: write`.
  - Uses `snok/container-retention-policy@v2.2.1` (`account-type: org`, `timestamp-to-use: updated_at`, `cut-off: 2 weeks ago UTC`, `keep-at-least: 1`) across `hams` and legacy `hams/dev` container packages, skipping `main`, `latest`, `buildcache-*`, `*.*.*`, `v*.*`, and `v*.*.*` so promoted releases and build caches are never pruned.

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
4. **Build-once `tree-<HASH>` container promotion, unified `[workspace.package]` versioning, Strategy 2 auto-tag/promote release flow, & GHCR package cleanup** *(resolved in [Spec 10](../specs/10-build-once-promote-ci-and-workspace-versioning-spec.md))*: Unified workspace versions in root `Cargo.toml`; upgraded `docker-publish.yml` to build-once `:tree-<CONTENT_HASH>` + fast `retag` on Rebase-merged `main` and `v*` releases + registry `buildcache-<arch>`; upgraded `release.yml` to auto-tag `v<workspace_version>` on Release PR merge to `main`, promote container tags without rebuilding, and release verified multi-OS SDK tarballs; added `cleanup-dev-packages.yml` and `scripts/bump-version.sh`; switched `rust.yml` to `Swatinem/rust-cache@v2`.
5. **Checkout-free `gh release -R` publication fix, self-healing release completion, & root `README.md` modernization** *(resolved in [Spec 11](../specs/11-release-repo-flag-and-readme-refresh-spec.md))*: Passed `-R "${GITHUB_REPOSITORY}" --verify-tag` to `gh release` in `release.yml` (fixing checkout-free publication), added self-healing GitHub Release existence detection on `main` pushes + optional `workflow_dispatch` `publish: true` recovery, checked out `refs/tags/v<ver>` in `package` during release runs, and modernized root `README.md` to reflect current architecture, lifecycle, HTTP/metrics contracts, polyglot SDK consumption, and release workflow.
6. **Future follow-ups**: Automated `crates.io` publishing + optional automated `release-plz` PR creation (once a GitHub App token / PAT secret is added if desired), plus optional Miri checks once FFI test coverage under Miri expands.
