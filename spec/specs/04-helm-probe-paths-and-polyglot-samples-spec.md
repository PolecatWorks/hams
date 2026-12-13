# Spec 04: Helm Probe Path Alignment, Self-Contained `hams.h`, & Polyglot Sample C-API Parity

- **Status**: `complete`
- **Derived From**: [Build System, CI/CD, Multi-Arch Container & Helm Packaging](../architecture/ci-cd-and-packaging.md), [C-ABI, FFI Ownership, Logging & HTTP Endpoint Contract](../architecture/c-abi-and-ffi-contract.md)
- **Related PRDs**: [Multi-Language Reference Samples & Integration Quickstarts](../prds/samples-prd.md), [Cross-Language C-API & Unified Host Logging Aggregation](../prds/c-api-and-logging-prd.md)

## Objective

1. Align `helm/hams-sample` Kubernetes probes and `preStop` lifecycle hook from legacy `/health/*` paths to HaMS's actual `/hams/*` operational endpoints (including adding `startupProbe`).
2. Fix `hams/cbindgen.toml` so generated `hams.h` declares opaque `BoxedHealthProbe` and compiles cleanly in ISO C.
3. Replace all removed legacy symbols (`hello_world`, `hello_node`, `hello_callback`, `hams_init`) across `sample-c`, `sample-ts`, and `sample-kotlin` with the current C-API contract (`hams_version`, `hams_last_error_*`, `hams_logger_init`, `hams_new`, `hams_start`, `hams_stop`, `hams_free`, `hams_register_prometheus`, `probe_manual_*`, `probe_kick_*`).
4. Add an automated `sample-c` compile-and-run smoke test to `.github/workflows/rust.yml` to guard C-ABI header and binary compatibility on every PR.

---

## Scope & Concrete Requirements

### 1. Helm Chart Probe Alignment (`helm/hams-sample/`)
- Add `health.prefix: /hams` alongside `health.port: 8079` in `helm/hams-sample/values.yaml`.
- Update `helm/hams-sample/templates/deployment.yaml`:
  - `lifecycle.preStop.httpGet.path`: `{{ .Values.health.prefix }}/shutdown` (renders `/hams/shutdown`)
  - `livenessProbe.httpGet.path`: `{{ .Values.health.prefix }}/alive` (renders `/hams/alive`)
  - `readinessProbe.httpGet.path`: `{{ .Values.health.prefix }}/ready` (renders `/hams/ready`)
  - Add `startupProbe.httpGet`: `path: {{ .Values.health.prefix }}/startup`, `port: health-http` (renders `/hams/startup`).

### 2. Self-Contained C Header Generation (`hams/cbindgen.toml`)
- Add `after_includes = "\ntypedef struct BoxedHealthProbe BoxedHealthProbe;"` in `hams/cbindgen.toml` so `hams/target/hams.h` compiles directly with `gcc`/`clang` without undeclared-type errors for `BoxedHealthProbe *`.

### 3. C Sample (`sample-c/`)
- Update `sample-c/hello.c`:
  - Guard `#include <config.h>` behind `#ifdef HAVE_CONFIG_H` so `hello.c` builds both standalone with `gcc` and via autotools.
  - Remove legacy `hello_world()` and `hams_init()`.
  - Demonstrate the full current C-API end-to-end:
    1. Initialize host logging via `hams_logger_init(LogParam)` (respecting `RustStr`/`RustString` `len` bounds and null `module_path`).
    2. Query and free `hams_version()` / `hams_version_free()`.
    3. Create HaMS via `hams_new("sample-c", "0.1.0", "127.0.0.1:18088", true)` (printing `hams_last_error_*` diagnostics on failure).
    4. Register a Prometheus metrics callback (`hams_register_prometheus` + `free` deallocator).
    5. Create Manual (`probe_manual_new`) and Kick (`probe_kick_new(..., 5000)`) probes, box them, and insert into alive/ready/startup tiers (`hams_alive_insert`, `hams_ready_insert`, `hams_startup_insert`).
    6. Start HaMS (`hams_start`), verify `probe_manual_check` and `probe_kick_kick`, stop HaMS (`hams_stop`), deregister Prometheus (`hams_deregister_prometheus`), and free all handles (`probe_manual_free`, `probe_kick_free`, `hams_free`).
- Update `sample-c/Makefile.am` to support Linux (`libhams.so`) alongside macOS (`libhams.dylib`).

### 4. TypeScript / Node.js Sample (`sample-ts/`)
- Update `sample-ts/src/commands/start.ts`:
  - Remove all legacy `hello_world`, `hello_node`, `hams_init` calls and dead snippets.
  - Fix `ffi-log2` struct layout (`ExternCLevel` / `ExternCLevelFilter` as `size_t` / `uint64`, `RustStr` / `RustString` `ptr` as raw pointer sliced to `len` bytes rather than NUL-terminated `CString`).
  - Pass `LogParam` by value to `hams_logger_init` (`['int', [LogParam]]`).
  - Bind and exercise `hams_version`/`hams_version_free`, `hams_last_error_*`, `hams_new`, `hams_start`, `hams_stop`, `hams_free`, `hams_alive_insert`, `hams_ready_insert`, `hams_startup_insert`, `probe_manual_*`, and `probe_kick_*` (`uint64` milliseconds).

### 5. Kotlin / Java Sample (`sample-kotlin/`)
- Remove all legacy `hello_world`, `hello_node`, `hello_callback`, `hello_callback$my_cb`, and dummy `HamsJni` references across:
  - `sample-kotlin/src/main/kotlin/com/polecatworks/kotlin/samples/hams.kt`: Align `CHams` JNA interface with current `libhams` C-API exports (`hams_version`, `hams_last_error_*`, `hams_new`, `hams_start`, `hams_stop`, `hams_free`, `hams_*_insert`, `probe_manual_*`, `probe_kick_*` with `Long` ms).
  - `sample-kotlin/src/main/kotlin/com/polecatworks/kotlin/samples/Hello.kt`: Exercise the current `CHams` lifecycle (version, create, probes, start, stop, free) alongside `MyJava` and `HamsForeign`.
  - `sample-kotlin/src/main/kotlin/com/polecatworks/kotlin/samples/HamsForeign.kt`: Keep the Panama / `jextract` `hams_logger_init` bridge clean and length-bounded without removed `hello_*` symbols.
  - `sample-kotlin/src/main/java/MyJava.java`: Replace `hams_h.hello_world()` with `hams_h.hams_version()` / `hams_h.hams_version_free(...)`.

### 6. CI Smoke Validation (`.github/workflows/rust.yml`)
- Add a `Compile and run sample-c` step in `.github/workflows/rust.yml` that compiles `sample-c/hello.c` with `gcc -Wall -Wextra -Werror` against `hams/target`, `ffi-log2/target`, and `target/lib/libhams.so`, then executes the binary to verify end-to-end C-API compatibility on every PR.

---

## Test Strategy

1. **Header & C Sample End-to-End Smoke Test**:
   - Rebuild `hams` (`cargo build -p hams`), stage `target/lib/libhams.so`, verify `hams/target/hams.h` declares `typedef struct BoxedHealthProbe BoxedHealthProbe;`.
   - Compile `sample-c/hello.c` with `gcc -Wall -Wextra -Werror -Ihams/target -Iffi-log2/target sample-c/hello.c -Ltarget/lib -Wl,-rpath,$PWD/target/lib -lhams -o /tmp/hello_c` and execute `/tmp/hello_c`, asserting exit code `0` and forwarded log output.
2. **Legacy Symbol Audit**:
   - Verify `rg -n "hello_world|hello_node|hello_callback|hams_init" sample-c/ sample-ts/ sample-kotlin/` returns zero matches.
   - Verify `rg -n "/health/" helm/hams-sample/` returns zero matches and `/hams/{alive,ready,startup,shutdown}` are configured in `helm/hams-sample/templates/deployment.yaml`.
3. **Workspace Regression Gate**:
   - Run `cargo test`, `cargo fmt --all -- --check`, `cargo clippy --all-targets`, and `cargo doc --no-deps --document-private-items`.
