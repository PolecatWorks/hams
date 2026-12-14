# Spec 10: Build-Once Container Promotion (`tree-<HASH>`), Unified Workspace Versioning, Strategy 2 Auto-Tag Release Flow, & GHCR Retention

- **Status**: `complete`
- **Derived From**: [Build System, CI/CD, Multi-Arch Container & Helm Packaging](../architecture/ci-cd-and-packaging.md)

## Objective

Eliminate redundant multi-architecture container rebuilds across Rebase-merged pull requests and release tags, unify Cargo crate versions under a single workspace source of truth, and automate zero-secret tag creation, container tag promotion, SDK tarball packaging, and GHCR garbage collection:

1. **Unified Workspace Metadata (`[workspace.package]`)**: Define `version = "0.3.0"`, `edition = "2024"`, and `authors` once in root `Cargo.toml`, with all 5 workspace crates (`ffi-log2`, `hams`, `hamsrs`, `sample-rust-shared`, `sample-rust-static`) inheriting `version.workspace = true` and `authors.workspace = true` (`ffi-log2` retains `edition = "2021"`). Verify cross-crate version parity via unit test (`hamsrs::hams_version() == format!("hams:{}", hamsrs::VERSION)`).
2. **Workspace-Aware Release Packaging & Version Bump CLI**:
   - Update `scripts/package-release.sh` to parse `[workspace.package] version` from root `Cargo.toml` and support `--check-version` to enforce `VERSION == v<workspace_version>`.
   - Add `scripts/bump-version.sh <X.Y.Z> [--no-branch]` to validate strict SemVer, cut a `release/v<X.Y.Z>` branch, update root `Cargo.toml` `[workspace.package] version` and `helm/hams-sample/Chart.yaml` `appVersion`, and verify all 5 crates via `cargo metadata`.
3. **Option A — Build-Once & Promote Container Pipeline (`.github/workflows/docker-publish.yml`)**:
   - Compute a deterministic 16-hex-character `CONTENT_HASH` from `git ls-tree -r HEAD` across core build inputs (`Cargo.toml`, `hams`, `hamsrs`, `ffi-log2`, `Dockerfile`, `.github/workflows/docker-publish.yml`), surviving GitHub's Rebase-and-Merge commit SHA rewrite unchanged.
   - Publish all OCI artifacts to `ghcr.io/polecatworks/hams` (retiring the separate `/dev` repository) using per-arch registry build caches (`:buildcache-linux-amd64`, `:buildcache-linux-arm64`) with GitHub Actions cache fallback.
   - Build multi-arch (`linux/amd64`, `linux/arm64`) **once** onto `:tree-<CONTENT_HASH>`. When `:tree-<CONTENT_HASH>` already exists on a `push` to `main` or release promotion, skip compilation and promote `:main`, `:latest`, `:sha-<GITHUB_SHA>`, `:vX.Y.Z`, and `:vX.Y` in ~15 seconds via `docker buildx imagetools create`.
   - Preserve the required `CI Success` branch-protection status check job name and verify all execution branches.
4. **Strategy 2 — Auto-Tag & Zero-Rebuild Release Pipeline (`.github/workflows/release.yml`)**:
   - On `push` to `main`, compare root `Cargo.toml` `[workspace.package] version` against `refs/tags/v<version>` on `origin`. Exit in ~5 seconds if the tag already exists; otherwise create and push annotated tag `v<version>` using `GITHUB_TOKEN`, promote `:tree-<CONTENT_HASH>` to `:vX.Y.Z` / `:vX.Y` via `workflow_call` to `docker-publish.yml`, build and `--verify` relocatable SDK tarballs across `linux-x86_64`, `linux-aarch64`, and `macos-aarch64`, and publish the GitHub Release with `SHA256SUMS.txt`.
   - On manual `push.tags: ["v*"]`, fail fast unless `v<workspace_version> == GITHUB_REF_NAME`, then run container promotion, SDK packaging, and GitHub Release publication.
5. **CI Cache Modernization & GHCR Retention (`.github/workflows/rust.yml`, `.github/workflows/cleanup-dev-packages.yml`)**:
   - Migrate `rust.yml` from raw `actions/cache` over `**/target` to `Swatinem/rust-cache@v2` and add `bash -n` syntax validation for `scripts/*.sh` (preserving the required `build` job identifier).
   - Add daily + manual `cleanup-dev-packages.yml` using `snok/container-retention-policy@v2.2.1` (`account-type: org`) to prune unpromoted `tree-*` / `sha-*` images older than 2 weeks while preserving `main`, `latest`, `buildcache-*`, `*.*.*`, `v*.*`, and `v*.*.*`.

---

## Architecture Diagrams

### `docker-publish.yml` Build-Once & Promote Job Graph

```mermaid
flowchart TD
    Trigger["pull_request | push main | push tag v* | workflow_call(promote_tag)"] --> CheckPaths["check-paths\n(dorny/paths-filter OR promote_tag != '')"]
    CheckPaths -->|"backend != 'true'"| CISuccess["ci-success ('CI Success')"]
    CheckPaths -->|"backend == 'true'"| CheckImage["check-image\nCONTENT_HASH = git ls-tree -r HEAD | sha256sum | cut -c1-16\ndocker manifest inspect :tree-CONTENT_HASH"]

    CheckImage -->|"exists != 'true' (Cache Miss)"| BuildMatrix["build matrix\nlinux/amd64 (ubuntu-24.04)\nlinux/arm64 (ubuntu-24.04-arm)\npush-by-digest + :buildcache-arch"]
    BuildMatrix --> Merge["merge\nimagetools create :tree-CONTENT_HASH\n(+ :main, :latest, :sha on main;\n+ :vX.Y.Z, :vX.Y on promote_tag)"]
    Merge --> CISuccess

    CheckImage -->|"exists == 'true' on pull_request"| CISuccess
    CheckImage -->|"exists == 'true' on push main OR promote_tag != ''"| Retag["retag ('Promote existing image tags')\nimagetools create from :tree-CONTENT_HASH\n-> :main, :latest, :sha OR :vX.Y.Z, :vX.Y"]
    Retag --> CISuccess
```

### `release.yml` Strategy 2 Auto-Tag, Container Promotion & SDK Release Flow

```mermaid
sequenceDiagram
    autonumber
    participant Main as push -> main / tag v* / dispatch
    participant Check as check-release (release.yml)
    participant Git as GitHub Git Refs (GITHUB_TOKEN)
    participant Docker as promote-container -> docker-publish.yml
    participant Matrix as package (linux-x64, linux-arm64, macos-arm64)
    participant Pub as publish (gh release)

    Main->>Check: Read root Cargo.toml [workspace.package].version
    alt push -> main & refs/tags/vX.Y.Z already exists
        Check-->>Main: should_release=false, should_package=false (~5s no-op)
    else push -> main & refs/tags/vX.Y.Z absent
        Check->>Git: git tag -a vX.Y.Z && git push origin refs/tags/vX.Y.Z
        Check->>Docker: workflow_call(promote_tag = vX.Y.Z)
        Check->>Matrix: scripts/package-release.sh --version vX.Y.Z --check-version --verify
        Docker-->>Pub: :tree-CONTENT_HASH promoted to :vX.Y.Z & :vX.Y
        Matrix-->>Pub: 3 verified .tar.gz + .sha256 artifacts
        Pub->>Git: Generate SHA256SUMS.txt & gh release create vX.Y.Z
    else push tag vX.Y.Z
        Check->>Check: Assert v<workspace.version> == GITHUB_REF_NAME
        Check->>Docker: workflow_call(promote_tag = vX.Y.Z)
        Check->>Matrix: scripts/package-release.sh --version vX.Y.Z --check-version --verify
        Docker-->>Pub: Promoted container tags
        Matrix-->>Pub: 3 verified .tar.gz + .sha256 artifacts
        Pub->>Git: Generate SHA256SUMS.txt & gh release create/upload vX.Y.Z
    else workflow_dispatch (dry-run)
        Check->>Matrix: should_release=false, should_package=true (package + --verify only)
    end
```

---

## Detailed Design & Contracts

### 1. Unified Workspace Manifest Schema

- **Root `Cargo.toml`**:
  ```toml
  [workspace]
  members = [
      "ffi-log2",
      "hams",
      "hamsrs",
      "sample-rust-shared",
      "sample-rust-static",
  ]
  resolver = "2"

  [workspace.package]
  version = "0.3.0"
  edition = "2024"
  authors = ["Ben Greene <BenJGreene@gmail.com>"]
  ```
- **Member Crate Manifests**:
  - `hams/Cargo.toml`, `hamsrs/Cargo.toml`, `sample-rust-shared/Cargo.toml`, `sample-rust-static/Cargo.toml`:
    - `version.workspace = true`
    - `edition.workspace = true`
    - `authors.workspace = true`
  - `ffi-log2/Cargo.toml`:
    - `version.workspace = true`
    - `authors.workspace = true`
    - `edition = "2021"` (retained intentionally for standalone C-logging FFI crate compatibility).
- **Cross-Boundary Version Parity Test (`hamsrs/src/lib.rs`)**:
  - Add a `#[cfg(test)]` unit test asserting `hams_version() == format!("hams:{VERSION}")`, proving that `libhams` (`hams` C-ABI `hams_version()`) and `hamsrs::VERSION` always report the identical `[workspace.package]` version.

### 2. Tree Content Hash Contract

Because the `main` branch ruleset enforces Rebase-and-Merge (`allowed_merge_methods: ["rebase"]`) and strict up-to-date status checks (`strict_required_status_checks_policy: true`), merging a PR rewrites the commit SHA while preserving the exact Git tree entries for all build inputs. `CONTENT_HASH` is defined canonically as:

```bash
CONTENT_HASH="$(git ls-tree -r HEAD -- Cargo.toml hams hamsrs ffi-log2 Dockerfile .github/workflows/docker-publish.yml | sha256sum | cut -c1-16)"
```

- Any change to root workspace metadata/version (`Cargo.toml`), Rust library crates (`hams`, `hamsrs`, `ffi-log2`), `Dockerfile`, or `docker-publish.yml` produces a new 16-hex-char `CONTENT_HASH` and triggers a single multi-arch build to `ghcr.io/polecatworks/hams:tree-${CONTENT_HASH}`.
- Changes restricted to documentation (`spec/**`, `README.md`), samples (`sample-*`), or Helm charts (`helm/**`) leave `CONTENT_HASH` unchanged (and are short-circuited by `check-paths`).

### 3. Release & Version Helper Scripts (`scripts/`)

#### `scripts/package-release.sh`
- Replace `hams/Cargo.toml` `sed` lookup with `read_workspace_version()` parsing `[workspace.package]` in root `Cargo.toml` via `awk`. Fail fast with a non-zero exit code if `[workspace.package] version` cannot be read.
- Add `--check-version`: asserts `VERSION == "v${WORKSPACE_VERSION}"`, exiting with status `1` and a descriptive diagnostic on mismatch.
- Retain existing flags `--version <ver>`, `--platform <plat>`, `--output-dir <dir>`, `--verify`, and `-h|--help`.

#### `scripts/bump-version.sh` (New, executable `0755`)
- **CLI**: `scripts/bump-version.sh <X.Y.Z[-prerelease]> [--no-branch]`
- **Behavior**:
  1. Validate `<X.Y.Z>` against `^[0-9]+\.[0-9]+\.[0-9]+(-[0-9A-Za-z.-]+)?$`.
  2. Read current `[workspace.package] version` from root `Cargo.toml`; fail if unreadable or equal to target version.
  3. Unless `--no-branch` is passed, verify `git status --porcelain` is clean and create branch `release/v<new_version>` via `git checkout -b`.
  4. Update `version = "<new_version>"` strictly within the `[workspace.package]` section of root `Cargo.toml` and update `appVersion: "<new_version>"` in `helm/hams-sample/Chart.yaml`.
  5. Run `cargo metadata --no-deps --format-version 1` to verify all 5 workspace crates resolve to `<new_version>`.
  6. Print next-step `git commit`, `git push`, and `gh pr create` instructions.

### 4. GitHub Actions Workflow Specifications

#### `.github/workflows/rust.yml`
- Preserve workflow trigger (`pull_request` -> `main`) and required status check job key `build`.
- Replace `actions/cache@v4` over `**/target` with `Swatinem/rust-cache@v2`.
- Add shell syntax gate `bash -n scripts/package-release.sh scripts/bump-version.sh`.
- Preserve all existing quality gates (`cargo fmt --check`, SDK staging, `clippy -D warnings`, `rustdoc -D warnings`, `cargo test --workspace`, `sample-c` via `pkg-config`, `sample-ts`, `sample-kotlin`, and `helm lint` + `helm template`).

#### `.github/workflows/docker-publish.yml`
- **Triggers**: `push` (`branches: ["main"]`, `tags: ["v*"]`), `pull_request` (`branches: ["main"]`), and `workflow_call` (`inputs.promote_tag`: optional `string`).
- **Concurrency**: `group: docker-publish-${{ github.ref }}-${{ inputs.promote_tag || 'default' }}`, `cancel-in-progress: ${{ github.event_name == 'pull_request' }}`.
- **Jobs & Minimal Permissions** (compatible with `workflow_call` from `release.yml`):
  - `check-paths` (`contents: read`): resolves `promote_tag` (`inputs.promote_tag`, or `github.ref_name` on `refs/tags/v*`, else `""`); runs `dorny/paths-filter@v3` over `Cargo.toml`, `hams/**`, `hamsrs/**`, `ffi-log2/**`, `Dockerfile`, `.github/workflows/docker-publish.yml`; sets `backend = 'true'` when `promote_tag != ''` or filter matches.
  - `check-image` (`contents: read`, `packages: read`): computes lowercase `image_name` (`polecatworks/hams`, no `/dev` suffix), computes `content_hash`, logs into `ghcr.io`, checks `docker manifest inspect ghcr.io/${image_name}:tree-${content_hash}`, and outputs `exists` (`true` | `false`), `content_hash`, and `image_name`.
  - `build` (`contents: read`, `packages: write`, `id-token: write`): runs on `ubuntu-24.04` (`linux/amd64`) and `ubuntu-24.04-arm` (`linux/arm64`) when `backend == 'true' && exists != 'true'`; pushes by digest to `ghcr.io/polecatworks/hams` with `type=registry,ref=ghcr.io/polecatworks/hams:buildcache-<platform-pair>,mode=max,image-manifest=true,oci-mediatypes=true` and `type=gha` fallback; uploads per-platform digest artifact.
  - `merge` (`contents: read`, `packages: write`, `id-token: write`): runs when `backend == 'true' && exists != 'true'`; combines per-arch digests via `docker buildx imagetools create` onto `:tree-${content_hash}` (plus `:main`, `:latest`, `:sha-${GITHUB_SHA}` when pushing to `main`; plus `:${promote_tag}` and `:v<major>.<minor>` for stable SemVer when `promote_tag != ''`), with OCI index annotations and annotation-free fallback, then inspects `:tree-${content_hash}`.
  - `retag` (`name: Promote existing image tags`, `contents: read`, `packages: write`, `id-token: write`): runs when `backend == 'true' && exists == 'true' && ((github.event_name == 'push' && github.ref == 'refs/heads/main') || promote_tag != '')`; promotes `:tree-${content_hash}` to `:main`/`:latest`/`:sha-${GITHUB_SHA}` and/or `:${promote_tag}`/`:v<major>.<minor>` via `docker buildx imagetools create`.
  - `ci-success` (`name: CI Success`, `contents: read`, `if: always()`): required status check aggregator validating `check-paths`, `check-image`, `merge`, and `retag` across all 4 execution paths.

#### `.github/workflows/release.yml`
- **Triggers**: `push` (`branches: ["main"]`, `tags: ["v*"]`) and `workflow_dispatch` (optional `version` string input).
- **Concurrency**: `group: ${{ github.workflow }}-${{ github.ref }}`, `cancel-in-progress: false`.
- **Jobs**:
  - `check-release` (`contents: write`): parses `[workspace.package] version` from root `Cargo.toml`.
    - On `push` to `main`: checks `git ls-remote --exit-code --tags origin "refs/tags/v${ver}"`. If found, outputs `should_release=false`, `should_package=false`. If absent, creates and pushes annotated tag `v${ver}` as `github-actions[bot]` and outputs `should_release=true`, `should_package=true`, `tag=v${ver}`.
    - On `push` tag `v*`: asserts `v${ver} == ${GITHUB_REF_NAME}` (failing fast on mismatch) and outputs `should_release=true`, `should_package=true`, `tag=${GITHUB_REF_NAME}`.
    - On `workflow_dispatch`: outputs `should_release=false`, `should_package=true`, `tag=${inputs.version || v<ver>}`.
  - `promote-container` (`if: needs.check-release.outputs.should_release == 'true'`, `permissions: contents: read, packages: write, id-token: write`): invokes `./.github/workflows/docker-publish.yml` with `promote_tag: ${{ needs.check-release.outputs.tag }}`.
  - `package` (`if: needs.check-release.outputs.should_package == 'true'`): matrix over `linux-x86_64` (`ubuntu-24.04`), `linux-aarch64` (`ubuntu-24.04-arm`), and `macos-aarch64` (`macos-latest`), running `./scripts/package-release.sh --version "${TAG}" --platform "${{ matrix.platform }}" --output-dir dist --verify` (adding `--check-version` when `should_release == 'true'`).
  - `publish` (`needs: [check-release, promote-container, package]`, `if: needs.check-release.outputs.should_release == 'true'`, `permissions: contents: write`): merges artifacts, writes sorted `SHA256SUMS.txt`, and creates or updates GitHub Release `${{ needs.check-release.outputs.tag }}` via `gh release`.

#### `.github/workflows/cleanup-dev-packages.yml` (New)
- **Triggers**: `schedule` (`cron: '0 0 * * *'`) and `workflow_dispatch`.
- **Permissions**: `packages: write`.
- **Retention**: Runs `snok/container-retention-policy@v2.2.1` (`account-type: org`, `cut-off: 2 weeks ago UTC`, `timestamp-to-use: updated_at`, `keep-at-least: 1`, `skip-tags: main,latest,buildcache-*,*.*.*,v*.*,v*.*.*`) against `hams` and legacy `hams/dev` (`continue-on-error: true`).

---

## Verification & Test Strategy

1. **Workflow YAML & Shell Syntax Validation**:
   - Parse all `.github/workflows/*.yml` with PyYAML (`yaml.safe_load`) and validate `check-paths`, `CI Success`, and `build` job keys.
   - Run `bash -n scripts/package-release.sh scripts/bump-version.sh`.
2. **Workspace Version Unification & Rust Quality Gates**:
   - Verify `cargo metadata --no-deps --format-version 1` reports `0.3.0` for all 5 workspace crates (`ffi-log2`, `hams`, `hamsrs`, `sample-rust-shared`, `sample-rust-static`).
   - Run `cargo fmt --all -- --check`, build/stage `libhams.so` + headers + `hams.pc`, run `cargo clippy --workspace --all-targets -- -D warnings`, run `RUSTDOCFLAGS="-D warnings" cargo doc --workspace --no-deps --document-private-items`, and run `cargo test --workspace` (including the new `hamsrs` cross-crate version parity test).
3. **Script & Release Packaging Verification**:
   - Verify `scripts/package-release.sh --version v9.9.9 --check-version` fails non-zero as expected.
   - Verify `scripts/package-release.sh --check-version --verify --output-dir /tmp/hams-rel-check` builds, packages, extracts, verifies `pkg-config --modversion hams == 0.3.0`, and runs `sample-c/hello.c`.
   - In an isolated temporary clone (`/tmp/hams-bump-test`), verify `scripts/bump-version.sh invalid` fails non-zero and `scripts/bump-version.sh 0.4.0 --no-branch` updates root `Cargo.toml`, `helm/hams-sample/Chart.yaml`, and all 5 crates in `cargo metadata`.
   - Verify the `CONTENT_HASH` `git ls-tree` pipeline outputs a deterministic 16-char hex digest.
4. **Polyglot & Helm Verification**:
   - Compile and run `sample-c/hello.c` via `pkg-config` (`gcc -Werror`), run `sample-ts` (`npm test`), run `sample-kotlin` (`mvn -o test`), and lint/render `helm/hams-sample`.
