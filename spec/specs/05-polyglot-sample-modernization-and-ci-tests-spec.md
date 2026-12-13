# Spec 05: Polyglot Sample Modernization & Automated CI Integration Tests (C, TypeScript, Kotlin)

- **Status**: `complete`
- **Derived From**: [Build System, CI/CD, Multi-Arch Container & Helm Packaging](../architecture/ci-cd-and-packaging.md), [C-ABI, FFI Ownership, Logging & HTTP Endpoint Contract](../architecture/c-abi-and-ffi-contract.md)
- **Related PRDs**: [Multi-Language Reference Samples & Integration Quickstarts](../prds/samples-prd.md), [Cross-Language C-API & Unified Host Logging Aggregation](../prds/c-api-and-logging-prd.md)

## Objective

Modernize the polyglot reference consumers (`sample-c`, `sample-ts`, and `sample-kotlin`) so every target language builds cleanly on current LTS toolchains (GCC/C11, Node.js 22 LTS + TypeScript 5, JDK 21 LTS + Kotlin 2.x + Maven) and executes real automated end-to-end integration tests against `libhams.so` on every pull request in GitHub Actions.

---

## Scope & Concrete Requirements

### 1. TypeScript / Node.js Modernization & Tests (`sample-ts/`)
- Migrate `sample-ts` from unmaintained `ffi-napi` / `ref-napi` / `ref-struct-di` (which fail to compile natively on Node 20/22) to **`koffi`** (prebuilt N-API FFI library with full Node 18/20/22 support).
- Upgrade `typescript` to `5.x` and `@types/node` to `22.x`; keep the CLI (`src/cli.ts`, `src/commands/start.ts`, `src/commands/greet.ts`) compiling cleanly with `npm run build` (`tsc`).
- Extract a typed FFI wrapper module `sample-ts/src/hams.ts` resolving `libhams` from `HAMS_LIB_PATH` (or default search paths) and exposing safe wrappers for:
  - `hamsVersion()`, `readLastError()`
  - `Hams` lifecycle (`hams_new`, `hams_start`, `hams_stop`, `hams_free`)
  - `ManualProbe` (`probe_manual_new`, `enable`, `disable`, `toggle`, `check`, `boxed`, `free`)
  - `KickProbe` (`probe_kick_new` in milliseconds, `kick`, `boxed`, `free`)
  - Probe registration (`hams_alive_insert`, `hams_ready_insert`, `hams_startup_insert`)
  - Note on V8 thread safety: verify `koffi` behavior with `ffi-log2` callbacks when `libhams` logs from its background Tokio thread; only invoke JS callbacks safely on threads supported by `koffi`.
- Add automated integration tests (`sample-ts/test/hams.test.ts`) using Node's built-in `node:test` runner and `fetch()` (`npm test`), verifying:
  1. `hams_version()` returns a non-empty version string and frees cleanly.
  2. Invalid `hams_new` address returns `NULL` and populates a non-empty message via `hams_last_error_length()` / `hams_last_error_message()`.
  3. Live HTTP probes on an ephemeral localhost port: `/hams/alive`, `/hams/ready`, `/hams/startup` return `200` when probes are healthy, `503` when `ManualProbe` is disabled, and return to `200` when re-enabled; `KickProbe` (`5000 ms`) stays healthy after `kick()`.
  4. Clean `stop()` and handle deallocation with zero leaked handles.

### 2. Kotlin / JVM Modernization & Tests (`sample-kotlin/`)
- Upgrade `sample-kotlin/pom.xml` from JDK 19 preview + Kotlin `1.8.0-Beta` + manual macOS `jextract` tarball to **JDK 21 LTS**, **Kotlin `2.0.21`**, **JNA `5.15.0`**, and **JUnit 4/5** with Maven Surefire configured to pass `-Djna.library.path`.
- Replace the obsolete JDK 19 preview `HamsForeign.kt` (`MemorySession`/`MemoryAddress` + generated `jextract` classes) with a pure JNA implementation in `sample-kotlin`:
  - `hams.kt`: Complete JNA `CHams : Library` bindings including `LogParam.ByValue` (`EnabledCallback`, `LogCallback`, `FlushCallback`), `hams_logger_init`, `hams_version`/`hams_version_free`, `hams_last_error_*`, `hams_new`/`hams_start`/`hams_stop`/`hams_free`, `hams_register_prometheus`/`hams_deregister_prometheus` (with `PrometheusCallback` / `PrometheusFreeCallback`), `hams_{alive,ready,startup}_insert`, `probe_manual_*`, `probe_kick_*` (`margin_ms: Long`), and `probe_free`.
  - `HamsLogger.kt`: Thread-safe JNA `ffi-log2` logging bridge reading length-bounded `RustStr`/`RustString` slices (`ptr` + `len`) and buffering/forwarding messages cleanly across Rust Tokio and JVM threads.
  - `MyJava.java`: Java interop helper calling `CHams` via JNA (no `jextract` dependency).
  - `Hello.kt`: Runnable sample entry point exercising logging, Java interop, probes, Prometheus metrics, and HaMS lifecycle.
- Implement real automated JUnit integration tests in `sample-kotlin/src/test/kotlin/com/polecatworks/kotlin/samples/HelloTest.kt` (`mvn test`), verifying:
  1. `hams_logger_init` forwards logs from `libhams.so` (including background Tokio thread logs) into JVM memory via `LogParam.ByValue`.
  2. `hams_version()` returns a non-empty version string and frees cleanly.
  3. `hams_last_error_*` captures and clears error text when `hams_new` receives an invalid bind address.
  4. Live HTTP requests via `java.net.http.HttpClient` against an ephemeral localhost port verify:
     - `/hams/alive`, `/hams/ready`, `/hams/startup` return `200` when healthy, `/hams/alive` returns `503` when `Manual` probe is disabled, and `200` again when re-enabled.
     - `/hams/metrics` returns `200` and includes custom Prometheus metric text returned by a JVM `PrometheusCallback` (allocated via `Native.malloc` and freed via `Native.free` in `PrometheusFreeCallback`).
  5. Clean `hams_stop`, `hams_deregister_prometheus`, and probe/`hams_free` cleanup.

### 3. C Sample Live HTTP Verification (`sample-c/`)
- Extend `sample-c/hello.c` with a self-contained POSIX TCP socket HTTP client helper (using standard `<sys/socket.h>`, `<arpa/inet.h>`, `<unistd.h>`—zero external libraries) to verify live HTTP responses while HaMS is running:
  - `GET /hams/alive` returns `200`, flips to `503` after `probe_manual_disable(manual)`, and returns to `200` after `probe_manual_enable(manual)`.
  - `GET /hams/ready` and `GET /hams/startup` return `200`.
  - `GET /hams/metrics` returns `200` and contains `sample_c_up 1` emitted by `c_prometheus_cb` (and freed via `c_prometheus_free`).
- Verify `hams_last_error_*` explicitly by calling `hams_new` with an invalid address and checking that `hams_last_error_length() > 0` before clearing.

### 4. GitHub Actions CI Integration (`.github/workflows/rust.yml`)
- Run all three polyglot test suites on every PR against the built `target/lib/libhams.so`:
  1. **C**: Compile and run `sample-c/hello.c` (`gcc -std=c11 -Wall -Wextra -Werror`) including live HTTP assertions.
  2. **TypeScript**: Setup Node.js 22 (`actions/setup-node@v4`), `npm ci`, `npm run build`, and `HAMS_LIB_PATH=... npm test` in `sample-ts/`.
  3. **Kotlin / JVM**: Setup JDK 21 (`actions/setup-java@v4`), `mvn test -Djna.library.path=...` in `sample-kotlin/`.

---

## Test Strategy

1. **C (`sample-c`)**:
   - Compile with `gcc -std=c11 -Wall -Wextra -Werror -D_POSIX_C_SOURCE=200809L` against `hams/target`, `ffi-log2/target`, and `target/lib/libhams.so`; execute and assert exit code `0` with all HTTP/probe/Prometheus/error assertions passing.
2. **TypeScript (`sample-ts`)**:
   - Run `npm ci && npm run build && HAMS_LIB_PATH="$PWD/../target/lib/libhams.so" npm test` inside `sample-ts/` on Node 22 and assert all `node:test` cases pass.
3. **Kotlin (`sample-kotlin`)**:
   - Run `mvn test -Djna.library.path="$PWD/../target/lib"` inside `sample-kotlin/` on OpenJDK 21 and assert all JUnit tests pass.
4. **Workspace Regression Gate**:
   - Run `cargo fmt --all -- --check`, `cargo build`, `env -u LD_LIBRARY_PATH cargo test`, `cargo clippy --all-targets`, and `cargo doc --no-deps --document-private-items`.
