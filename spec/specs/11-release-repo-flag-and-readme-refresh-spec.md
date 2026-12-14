# Spec 11: Checkout-Free `gh release` Repository Targeting Fix, `v0.3.0` Release Publication, & Top-Level `README.md` Modernization

- **Status**: `complete`
- **Derived From**: [Build System, CI/CD, Multi-Arch Container & Helm Packaging](../architecture/ci-cd-and-packaging.md), [C-ABI, FFI Ownership, Logging & HTTP Endpoint Contract](../architecture/c-abi-and-ffi-contract.md)

## Objective

Fix the post-merge `gh release` checkout-free repository lookup failure in `.github/workflows/release.yml`, publish the verified `v0.3.0` GitHub Release assets produced by CI run `49265233477`, and modernize the top-level `README.md` so external developers and operators have an accurate reference aligned with Specs 01–10:

1. **Checkout-Free `gh release` Repository Targeting & Self-Healing Release Completion (`.github/workflows/release.yml`)**:
   - Pass `-R "${GITHUB_REPOSITORY}"` on every `gh release` command (`gh release view`, `gh release upload`, `gh release edit`, and `gh release create`) and `--verify-tag` on `gh release create` so `publish` never attempts to inspect a local `.git` directory and always attaches strictly to the annotated release tag.
   - Make `check-release` self-healing when `refs/tags/v<version>` already exists on `origin`: query `gh release view "v<version>" -R "${GITHUB_REPOSITORY}" --json isDraft --jq '.isDraft'`. If a non-draft GitHub Release already exists (`false`), exit as a ~5s no-op; if missing or still in draft (e.g. if a previous release run created the tag and failed before finishing publication, as occurred for `v0.3.0`), automatically complete container tag promotion, tagged-commit SDK packaging (`ref: refs/tags/v<version>`), and GitHub Release publication on the next `push` to `main` (including the merge of this PR).
   - Add an optional `publish` boolean input (`default: false`) to `workflow_dispatch` so maintainers can also re-run release publication on demand for an existing tag matching `[workspace.package] version`.
2. **Top-Level `README.md` Modernization**:
   - Remove duplicate headings and outdated `0.1.0` / port `8080` / legacy JSON snippets.
   - Document the current architecture and `Stopped → Running → Draining → Stopped` lifecycle (with Mermaid diagrams), default port `8079` (ephemeral `0` + `hams_bound_port`), all `/hams/*` HTTP endpoints (`alive`, `alive_verbose`, `ready`, `ready_verbose`, `startup`, `startup_verbose`, `version`, `metrics`, and `GET | POST /hams/shutdown`), built-in `hams_draining` and `hams_probe_*` Prometheus metrics, all 6 probe families + `ProbeOptions` (timeouts and single-flight TTL caching), `hamsrs` safe Rust usage, polyglot C/TypeScript/Kotlin SDK consumption (`hams.pc`, GHCR `ghcr.io/polecatworks/hams`, and release tarballs), and the `./scripts/bump-version.sh` release workflow.

---

## Architecture Diagrams

### Checkout-Free Release Publication & Self-Healing Recovery Flow

```mermaid
flowchart LR
    Trigger["push main\nOR push tag v*\nOR workflow_dispatch(publish=true)"] --> Check["check-release\nVerify Cargo.toml [workspace.package].version\nEnsure refs/tags/vX.Y.Z exists\nSkip ONLY if non-draft GitHub Release exists"]
    Check --> Promote["promote-container\ndocker-publish.yml(promote_tag=vX.Y.Z)\n:tree-HASH -> :vX.Y.Z, :vX.Y"]
    Check --> Package["package matrix (checkout refs/tags/vX.Y.Z)\nlinux-x86_64, linux-aarch64, macos-aarch64\npackage-release.sh --check-version --verify"]
    Promote & Package --> Publish["publish (no git checkout needed)\nSHA256SUMS.txt + gh release -R GITHUB_REPOSITORY\nview -> upload --clobber OR create --verify-tag"]
```

---

## Detailed Design & Contracts

### 1. `.github/workflows/release.yml` Changes

- **`on.workflow_dispatch.inputs`**:
  - Keep `version` (`required: false`, `type: string`).
  - Add `publish` (`description: "Publish container promotion and GitHub Release for existing tag matching Cargo.toml"`, `required: false`, `type: boolean`, `default: false`).
- **`check-release`**:
  - On `push` to `main` when `refs/tags/v<ver>` already exists on `origin`: check `gh release view "v<ver>" -R "${GITHUB_REPOSITORY}" --json isDraft --jq '.isDraft'`. Only skip (`should_release=false`, `should_package=false`) when `isDraft == false`; otherwise set `should_release=true`, `should_package=true`, `tag=v<ver>` so an unpublished tag (such as `v0.3.0`) self-heals automatically on merge.
  - On `workflow_dispatch`:
    - When `INPUT_PUBLISH == "true"`, assert `TARGET_TAG == EXPECTED_TAG` (`v<workspace.package.version>`) and `refs/tags/${TARGET_TAG}` exists on `origin`, then emit `should_release=true`, `should_package=true`, `tag=${TARGET_TAG}`.
    - When `INPUT_PUBLISH != "true"` (default), emit `should_release=false`, `should_package=true`, `tag=${TARGET_TAG}` (safe packaging dry-run).
- **`package`**:
  - Check out `ref: ${{ needs.check-release.outputs.should_release == 'true' && format('refs/tags/{0}', needs.check-release.outputs.tag) || '' }}` so release tarballs always build from the exact tagged commit.
- **`publish` (`Upload tarballs and checksums to GitHub Release` step)**:
  ```bash
  if gh release view "${RELEASE_TAG}" -R "${GITHUB_REPOSITORY}" >/dev/null 2>&1; then
    gh release upload "${RELEASE_TAG}" dist/* --clobber -R "${GITHUB_REPOSITORY}"
    gh release edit "${RELEASE_TAG}" --draft=false -R "${GITHUB_REPOSITORY}"
  else
    gh release create "${RELEASE_TAG}" dist/* \
      -R "${GITHUB_REPOSITORY}" \
      --verify-tag \
      --title "${RELEASE_TAG}" \
      --generate-notes
  fi
  ```

### 2. Top-Level `README.md` Structure

- **Badges & Overview**: Accurate description of `libhams` (`cdylib` + `rlib`), `hamsrs`, `ffi-log2`, polyglot samples (`sample-c`, `sample-ts`, `sample-kotlin`, `sample-rust-shared`, `sample-rust-static`), and `helm/hams-sample`.
- **Architecture & Graceful Drain Lifecycle Diagrams**: Mermaid architecture graph (`axum` 0.8 operational server, probe registry with timeouts/TTL cache, `ffi-log2` bridge, Prometheus merger) + sequence diagram covering startup tasks, synchronous bind, health probes, `SIGTERM` / `/hams/shutdown` → `Draining` (`/hams/ready` `503` while `/hams/alive` stays `200`), and clean teardown.
- **Operational HTTP API & Built-In Prometheus Metrics Reference**: Default `0.0.0.0:8079`, complete endpoint table, real `*_verbose` JSON schema (`duration_ms`, optional `error`, optional `cached`), and built-in `hams_draining` + `hams_probe_*` metrics table.
- **Consumption & Quickstarts**:
  - Safe Rust (`hamsrs`) example including `ProbeManual`, `ProbeCustom`, `ProbeOptions`, and safe closure `register_prometheus`.
  - C/C++ & Polyglot SDK installation via relocatable release tarballs (`hams-vX.Y.Z-<platform>.tar.gz` + `PKG_CONFIG_PATH`), multi-stage Docker `COPY --from=ghcr.io/polecatworks/hams:v0.3.0`, Node.js/TypeScript (`koffi`), and Kotlin/JVM (JNA).
  - Workspace build, test, and Strategy 2 release instructions (`./scripts/bump-version.sh <X.Y.Z>`).
  - Relative links into [`spec/prds/`](../prds/README.md), [`spec/architecture/`](../architecture/README.md), and [`spec/specs/`](./README.md).

---

## Verification Strategy

1. **Workflow YAML & Inline Shell Validation**:
   - Parse all `.github/workflows/*.yml` via PyYAML and validate all `run:` blocks with `bash -n`.
2. **Markdown Link & Hygiene Check**:
   - Confirm zero absolute local-filesystem URI links in `README.md` and `spec/**`, and verify all relative Markdown links resolve to existing files on disk.
3. **Post-Merge Self-Healing `v0.3.0` Release Verification**:
   - Verify SHA-256 checksums of CI run `49265233477` artifacts (`hams-v0.3.0-{linux-x86_64,linux-aarch64,macos-aarch64}.tar.gz`), and verify that merging this PR triggers `release.yml` on `main` to detect the unpublished `v0.3.0` tag and publish GitHub Release `v0.3.0` via `gh release create -R "${GITHUB_REPOSITORY}" --verify-tag`.
