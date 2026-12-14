#!/usr/bin/env bash
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO_ROOT="$(cd "${SCRIPT_DIR}/.." && pwd)"

usage() {
    cat <<'EOF'
Usage: scripts/bump-version.sh <X.Y.Z[-prerelease]> [--no-branch]

Prepare a Strategy 2 HaMS Release PR by updating the canonical workspace
version in root Cargo.toml ([workspace.package]) and Helm chart appVersion.

Arguments:
  <X.Y.Z>        Target SemVer version (without leading 'v', e.g. 0.4.0)

Options:
  --no-branch    Modify files in place without checking clean git status or creating release/v<X.Y.Z>
  -h, --help     Show this help message
EOF
}

NEW_VERSION=""
NO_BRANCH=false

while [[ $# -gt 0 ]]; do
    case "$1" in
        --no-branch)
            NO_BRANCH=true
            shift
            ;;
        -h|--help)
            usage
            exit 0
            ;;
        -*)
            echo "Unknown option: $1" >&2
            usage >&2
            exit 1
            ;;
        *)
            if [[ -n "${NEW_VERSION}" ]]; then
                echo "Unexpected extra argument: $1" >&2
                usage >&2
                exit 1
            fi
            NEW_VERSION="$1"
            shift
            ;;
    esac
done

if [[ -z "${NEW_VERSION}" ]]; then
    echo "Missing target version argument." >&2
    usage >&2
    exit 1
fi

if [[ ! "${NEW_VERSION}" =~ ^[0-9]+\.[0-9]+\.[0-9]+(-[0-9A-Za-z.-]+)?$ ]]; then
    echo "Invalid SemVer '${NEW_VERSION}'. Expected X.Y.Z or X.Y.Z-prerelease (without leading 'v')." >&2
    exit 1
fi

cd "${REPO_ROOT}"

read_workspace_version() {
    awk '
        /^\[workspace\.package\]/ { in_sec = 1; next }
        /^\[/ { in_sec = 0 }
        in_sec && /^version[[:space:]]*=/ {
            sub(/^[^"]*"/, "")
            sub(/".*$/, "")
            print
            exit
        }
    ' "${REPO_ROOT}/Cargo.toml"
}

CURRENT_VERSION="$(read_workspace_version)"
if [[ -z "${CURRENT_VERSION}" ]]; then
    echo "Failed to read current [workspace.package] version from ${REPO_ROOT}/Cargo.toml" >&2
    exit 1
fi

if [[ "${CURRENT_VERSION}" == "${NEW_VERSION}" ]]; then
    echo "Workspace version is already ${NEW_VERSION}." >&2
    exit 1
fi

BRANCH_NAME="release/v${NEW_VERSION}"

if [[ "${NO_BRANCH}" != "true" ]]; then
    if [[ -n "$(git status --porcelain)" ]]; then
        echo "Working tree has uncommitted changes. Commit or stash changes first (or pass --no-branch)." >&2
        exit 1
    fi
    git checkout -b "${BRANCH_NAME}"
fi

TMP_CARGO="$(mktemp)"
awk -v ver="${NEW_VERSION}" '
    /^\[workspace\.package\]/ { in_sec = 1; print; next }
    /^\[/ { in_sec = 0; print; next }
    in_sec && /^version[[:space:]]*=/ {
        print "version = \"" ver "\""
        next
    }
    { print }
' "${REPO_ROOT}/Cargo.toml" > "${TMP_CARGO}"
mv "${TMP_CARGO}" "${REPO_ROOT}/Cargo.toml"

CHART_FILE="${REPO_ROOT}/helm/hams-sample/Chart.yaml"
if [[ -f "${CHART_FILE}" ]]; then
    TMP_CHART="$(mktemp)"
    awk -v ver="${NEW_VERSION}" '
        /^appVersion:[[:space:]]*/ {
            print "appVersion: \"" ver "\""
            next
        }
        { print }
    ' "${CHART_FILE}" > "${TMP_CHART}"
    mv "${TMP_CHART}" "${CHART_FILE}"
fi

echo "Updated workspace version: ${CURRENT_VERSION} -> ${NEW_VERSION}"
echo "Verifying Cargo workspace metadata..."

METADATA_JSON="$(cargo metadata --no-deps --format-version 1)"
python3 - "${NEW_VERSION}" "${METADATA_JSON}" <<'PY'
import json
import sys

expected = sys.argv[1]
meta = json.loads(sys.argv[2])
packages = meta.get("packages", [])
if len(packages) < 5:
    sys.exit(f"Expected 5 workspace packages, found {len(packages)}")
mismatched = [(p["name"], p["version"]) for p in packages if p["version"] != expected]
if mismatched:
    sys.exit(f"Version mismatch in workspace packages: {mismatched}")
for p in sorted(packages, key=lambda x: x["name"]):
    print(f"  - {p['name']}: {p['version']}")
PY

cat <<EOF

Release bump ready (${CURRENT_VERSION} -> ${NEW_VERSION}). Next steps:
  git add Cargo.toml helm/hams-sample/Chart.yaml
  git commit -m "chore(release): v${NEW_VERSION}"
  git push -u origin ${BRANCH_NAME}
  gh pr create --base main --head ${BRANCH_NAME} --title "chore(release): v${NEW_VERSION}" --body "Release HaMS v${NEW_VERSION}."
EOF
