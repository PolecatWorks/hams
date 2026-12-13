# Spec 09: Slim Dependencies, Axum HTTP Migration, Enforced CI Quality Gates, Relocatable `hams.pc`, & Release Packaging

- **Status**: `complete`
- **Derived From**: [Build System, CI/CD, Multi-Arch Container & Helm Packaging](../architecture/ci-cd-and-packaging.md), [C-ABI, FFI Ownership, Logging & HTTP Endpoint Contract](../architecture/c-abi-and-ffi-contract.md)

## Objective

Slim workspace dependencies, modernize the embedded operational HTTP server onto `axum` 0.8, eliminate all Rust/Clippy/Rustdoc warnings across all workspace crates, enforce strict formatting/linting/doc/Helm gates in CI, and package self-contained relocatable SDK artifacts (`libhams`, C headers, and `hams.pc`):

1. **Workspace Consolidation & Profile Hygiene**: Include `ffi-log2` in root `Cargo.toml` `[workspace] members` and hoist `[profile.dev]` / `[profile.release]` out of `hams/Cargo.toml` into root `Cargo.toml` so LTO, debuginfo stripping, and single-codegen-unit release builds take effect cleanly with zero ignored-profile warnings.
2. **Dependency Slimming**: Remove unused/heavy dependencies (`cargo-tarpaulin` dev-dependency pulling duplicate `hyper 0.14`/`http 0.2`/`openssl`/`reqwest 0.11`, `aquamarine` triggering `proc-macro-error2` future-incompat warnings, `warp` and its extra crates, full `futures`, and unused crate dependencies in `sample-rust-shared` / `sample-rust-static`). Trim `tokio` and `reqwest` feature flags to minimal required subsets.
3. **Axum 0.8 HTTP Server Migration**: Migrate `hams/src/hams/webservice.rs`, `hams/src/hams/check.rs`, and `hams/src/hams/mod.rs` from `warp` 0.4 to `axum` 0.8 (`default-features = false`, `features = ["http1", "tokio", "json"]`) using `axum::serve(listener, router).with_graceful_shutdown(ct.cancelled_owned())`, preserving 100% of `/hams/*` routes, status codes, JSON shapes, `GET` + `POST /hams/shutdown`, and Prometheus `text/plain; version=0.0.4` responses.
4. **Thread-Safe `ffi-log2` `OnceLock` & Zero-Warning Hygiene**: Replace `static mut LOGPARAM` in `ffi-log2/src/lib.rs` with `std::sync::OnceLock<LogParam>`, modernize `From` impls and lifetimes, and resolve every `rustc`, `clippy`, `missing_docs`, and `rustdoc` warning across all 5 crates so `-D warnings` gates pass cleanly.
5. **Relocatable `hams.pc`, `Dockerfile` SDK Exports, & Multi-Platform Releases**: Emit relocatable `hams/target/hams.pc` (`prefix=${pcfiledir}/../..`) in `hams/build.rs`, export headers + `hams.pc` from `Dockerfile` `FROM scratch`, fix `helm/hams-sample/templates/deployment.yaml` `checksum/config` scoping, enforce `fmt`/`clippy`/`doc`/`pkg-config`/`helm` checks in `.github/workflows/rust.yml`, and automate `linux-x86_64`, `linux-aarch64`, and `macos-aarch64` SDK release tarballs via `scripts/package-release.sh` and `.github/workflows/release.yml`.

---

## Architecture Diagrams

### Axum 0.8 Embedded HTTP Server & Graceful Shutdown Flow

```mermaid
flowchart TB
    Start["Hams::start()"] --> Bind["tokio::net::TcpListener::bind(address)"]
    Bind -->|"Synchronous Result -> Hams::bound_address"| Serve["axum::serve(listener, hams_service(hams))"]
    CT["CancellationToken ct.cancelled_owned()"] -->|"Graceful Shutdown Signal"| Serve

    subgraph Router["axum::Router (mounted at /hams)"]
        Version["GET /hams/version -> Json(VersionReply)"]
        Shutdown["GET | POST /hams/shutdown -> trigger_drain() + VersionReply"]
        Alive["GET /hams/alive -> HealthCheckResult::into_response"]
        AliveV["GET /hams/alive_verbose -> HealthCheckResult::into_response"]
        Ready["GET /hams/ready -> 503 if draining else ready.check()"]
        ReadyV["GET /hams/ready_verbose -> 503 + draining detail if draining"]
        Startup["GET /hams/startup -> HealthCheckResult::into_response"]
        StartupV["GET /hams/startup_verbose -> HealthCheckResult::into_response"]
        Metrics["GET /hams/metrics -> text/plain; version=0.0.4"]
        Fallback["Fallback -> 404 Not Found JSON"]
    end

    Serve --> Router
    Shutdown -->|"IntoResponse for HamsError on drain failure"| ErrMap["HTTP 400/406/409/500/503 JSON"]
```

### CI Quality Gates & Relocatable Packaging Pipeline

```mermaid
flowchart LR
    Fmt["cargo fmt --all -- --check"] --> BuildLib["cargo build -p hams\n(emits hams.h + hams.pc & ffi-log2.h)"]
    BuildLib --> Stage["Stage target/lib/libhams.so,\ntarget/include/*.h, target/lib/pkgconfig/hams.pc"]
    Stage --> Clippy["cargo clippy --workspace --all-targets -- -D warnings"]
    Clippy --> Rustdoc["RUSTDOCFLAGS='-D warnings'\ncargo doc --workspace --no-deps --document-private-items"]
    Rustdoc --> WSTest["cargo test --workspace"]
    WSTest --> Polyglot["sample-c (pkg-config + gcc -Werror)\nsample-ts (Node 22 + koffi)\nsample-kotlin (JDK 21 + JNA)"]
    Polyglot --> Helm["helm lint helm/hams-sample\nhelm template validation"]

    Tag["Tag v* / workflow_dispatch"] --> PkgScript["scripts/package-release.sh --verify\n(linux-x86_64, linux-aarch64, macos-aarch64)"]
    PkgScript --> Tar["hams-version-platform.tar.gz + .sha256\n(include/*.h + lib/libhams.* + lib/pkgconfig/hams.pc)"]
    Tar --> Verify["Extract to temp dir -> pkg-config --cflags --libs hams -> sample-c"]
    Verify --> Release["GitHub Release + SHA256SUMS.txt"]
```

---

## Detailed Design & Contracts

### 1. Workspace & `Cargo.toml` Changes

- **Root `/Cargo.toml`**:
  - `[workspace] members = ["ffi-log2", "hams", "hamsrs", "sample-rust-shared", "sample-rust-static"]`, `resolver = "2"`.
  - Define `[profile.dev]` (`rpath = true`) and `[profile.release]` (`rpath = true`, `lto = true`, `strip = "debuginfo"`, `codegen-units = 1`).
- **`hams/Cargo.toml`**:
  - Remove `[features]` (`warp`), `[profile.dev]`, `[profile.release]`, `warp`, `aquamarine`, `futures`, and `cargo-tarpaulin`.
  - `[dependencies]`:
    - `async-trait = "~0.1"`
    - `axum = { version = "0.8", default-features = false, features = ["http1", "tokio", "json"] }`
    - `ffi-log2 = { path = "../ffi-log2" }`
    - `ffi_helpers = "~0.3"`
    - `futures-util = { version = "~0.3", default-features = false, features = ["alloc"] }`
    - `libc = "~0.2"`
    - `log = { version = "~0.4", features = ["release_max_level_info"] }`
    - `reqwest = { version = "^0.12", default-features = false }`
    - `serde = { version = "~1.0", features = ["std", "derive"] }`
    - `serde_json = "~1.0"`
    - `thiserror = "~2.0"`
    - `tokio = { version = "^1", features = ["rt", "net", "signal", "time", "sync", "macros"] }`
    - `tokio-util = "~0.7"`
    - `url = { version = "2", features = ["serde"] }`
  - `[dev-dependencies]`:
    - `criterion = { version = "~0.5", features = ["html_reports"] }`
    - `http-body-util = "0.1"`
    - `reqwest = { version = "^0.12", default-features = false, features = ["json"] }`
    - `tokio = { version = "^1", features = ["io-util", "rt-multi-thread"] }`
    - `tower = { version = "0.5", features = ["util"] }`
- **`sample-rust-shared/Cargo.toml` & `sample-rust-static/Cargo.toml`**:
  - Remove unused dependencies (`libc`, `ffi_helpers`, `futures`, `serde_json`, plus `ffi-log2` and `tokio-util` in `sample-rust-static`).
  - Slim `reqwest = { version = "^0.12", default-features = false, features = ["json"] }` and `tokio = { version = "^1", features = ["rt", "net", "time"] }`.
  - Replace `use futures::Future;` with `use std::future::Future;` in `hams/src/tokio_tools.rs` and `sample-rust-*/src/client/tokio_tools.rs`.
  - Replace `use futures::future::join_all;` with `use futures_util::future::join_all;` in `hams/src/hams/check.rs` and `hams/src/hams/mod.rs`.

### 2. Axum 0.8 Operational Server Contract

- `HealthCheckResult` (`hams/src/hams/check.rs`) becomes purely transport-agnostic (remove `impl warp::Reply`).
- `hams/src/hams/webservice.rs`:
  - `impl IntoResponse for HealthCheckResult`: returns `(StatusCode::OK, Json(self))` when `self.valid`, else `(StatusCode::SERVICE_UNAVAILABLE, Json(self))`.
  - `impl IntoResponse for HamsError`: preserves HTTP error status codes (`Message` -> `400 BAD_REQUEST`, `ProbeNotGood` -> `406 NOT_ACCEPTABLE`, `AlreadyRunning` -> `409 CONFLICT`, `Cancelled` -> `503 SERVICE_UNAVAILABLE`, others -> `500 INTERNAL_SERVER_ERROR`) with JSON message bodies.
  - `pub fn hams_service(hams: Hams) -> Router` mounts under `/hams`:
    - `GET /hams/version`
    - `GET | POST /hams/shutdown` (`get(handlers::shutdown_handler).post(handlers::shutdown_handler)`)
    - `GET /hams/alive`
    - `GET /hams/alive_verbose`
    - `GET /hams/ready`
    - `GET /hams/ready_verbose`
    - `GET /hams/startup`
    - `GET /hams/startup_verbose`
    - `GET /hams/metrics` with header `Content-Type: text/plain; version=0.0.4`
    - Unknown paths return `404 NOT FOUND` JSON; unsupported methods on known routes return `405 METHOD NOT ALLOWED`.
- `hams/src/hams/mod.rs`:
  - `pub async fn webservice(hams: Hams, ct: CancellationToken) -> Result<(SocketAddr, tokio::task::JoinHandle<()>), HamsError>` removes `#[cfg(feature = "warp")]`, binds `tokio::net::TcpListener::bind(hams.address).await?`, and runs `axum::serve(listener, router).with_graceful_shutdown(ct.cancelled_owned())`.
  - Replace complex closure/handle types with `pub type LifecycleTaskList` and `type WorkerThreadHandle`, release the `MutexGuard` before `join_all(futures).await` in `run_tasks`, and add missing doc comments.

### 3. `ffi-log2` Thread-Safe `OnceLock` & Workspace Zero-Warning Hygiene

- `ffi-log2/src/lib.rs`:
  - Replace `static mut LOGPARAM: Option<LogParam> = None;` with `static LOGPARAM: OnceLock<LogParam> = OnceLock::new();`.
  - `logger_init(param: LogParam)` sets `LOGPARAM` once without `unsafe`, printing `log should only init once` on repeat calls without overwriting the initialized backend.
  - Convert `Into<Level>` / `Into<LevelFilter>` into `From<ExternCLevel>` / `From<ExternCLevelFilter>`, specify `Metadata<'_>` / `RecordBuilder<'_>`, and simplify `format_args!` match.
- Clean all remaining `clippy`, `missing_docs`, dead-code, and `rustdoc` warnings across `hams`, `hamsrs`, `sample-rust-shared`, and `sample-rust-static`.

### 4. Relocatable `hams.pc`, `Dockerfile`, Helm Fix, & Release Packaging

- **`hams/build.rs`**: Emit `hams/target/hams.pc` alongside `hams/target/hams.h`:
  ```ini
  prefix=${pcfiledir}/../..
  exec_prefix=${prefix}
  libdir=${exec_prefix}/lib
  includedir=${prefix}/include

  Name: hams
  Description: HaMS (Health and Monitoring System) C-ABI shared library
  Version: <CARGO_PKG_VERSION>
  Libs: -L${libdir} -Wl,-rpath,${libdir} -lhams
  Libs.private: -lpthread -ldl -lm
  Cflags: -I${includedir}
  ```
- **`Dockerfile`**: Export `/usr/local/lib/libhams.so`, `/usr/local/include/hams.h`, `/usr/local/include/ffi-log2.h`, and `/usr/local/lib/pkgconfig/hams.pc` in `FROM scratch AS runtime`.
- **`helm/hams-sample/templates/deployment.yaml`**: Move `checksum/config: {{ toYaml .Values.config | sha256sum }}` outside `{{- with .Values.podAnnotations }}` so ConfigMap changes always roll Pods cleanly and `podAnnotations` renders properly without template scope failure.
- **`scripts/package-release.sh` & `.github/workflows/release.yml`**: Build release `libhams` on `linux-x86_64`, `linux-aarch64`, and `macos-aarch64`; package `hams-<version>-<platform>.tar.gz` + `.sha256`; run `--verify` extraction + `pkg-config` + `sample-c/hello.c` smoke tests; publish artifacts and `SHA256SUMS.txt` on `v*` tag pushes.
- **`.github/workflows/rust.yml` & `.github/workflows/docker-publish.yml`**: Enforce `cargo fmt --all -- --check`, `cargo clippy --workspace --all-targets -- -D warnings`, `RUSTDOCFLAGS="-D warnings" cargo doc --workspace --no-deps --document-private-items`, `pkg-config` C compilation, `sample-ts`, `sample-kotlin`, and `helm lint` + `helm template`; include `Cargo.toml` and `Cargo.lock` in `docker-publish.yml` path filters.

---

## Verification & TDD Strategy

1. **Unit & Router Tests (`hams` & `ffi-log2`)**:
   - Write `ffi-log2` `OnceLock` idempotency test (`test_logger_init_once_lock_is_idempotent`).
   - Rewrite `hams::hams::webservice::handlers::tests` using `tower::ServiceExt::oneshot` + `http_body_util::BodyExt` to verify all 9 `/hams/*` routes (healthy & degraded/draining), both `GET` and `POST /hams/shutdown`, `Content-Type: text/plain; version=0.0.4` on `/hams/metrics`, `404` fallback, and `405` on unsupported methods.
2. **Workspace Zero-Warning Gates**:
   - `cargo fmt --all -- --check`
   - `cargo clippy --workspace --all-targets -- -D warnings`
   - `RUSTDOCFLAGS="-D warnings" cargo doc --workspace --no-deps --document-private-items`
   - Verify `proc-macro-error2` future-incompat warning is gone and `Cargo.lock` package count is reduced.
3. **Full Integration & Polyglot Verification**:
   - `env -u LD_LIBRARY_PATH cargo test --workspace` (all unit, integration, and doctests across all 5 crates).
   - `PKG_CONFIG_PATH="$PWD/target/lib/pkgconfig" pkg-config --cflags --libs hams` + `gcc -std=c11 -Wall -Wextra -Werror sample-c/hello.c` live run.
   - `./scripts/package-release.sh --verify` archive build, unpack into temp dir, and C sample execution.
   - `HAMS_LIB_PATH="$PWD/target/lib/libhams.so" npm --prefix sample-ts test` + `npm --prefix sample-ts start`.
   - `mvn -f sample-kotlin/pom.xml -B -o -s sample-kotlin/maven-settings.xml test -Djna.library.path="$PWD/target/lib"`.
4. **Helm Validation**:
   - `helm lint helm/hams-sample` and `helm template hams-sample helm/hams-sample` (default values and with `--set podAnnotations.example=true`).
