#!/usr/bin/env bash
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO_ROOT="$(cd "${SCRIPT_DIR}/.." && pwd)"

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

WORKSPACE_VERSION="$(read_workspace_version)"
if [[ -z "${WORKSPACE_VERSION}" ]]; then
    echo "Failed to read [workspace.package] version from ${REPO_ROOT}/Cargo.toml" >&2
    exit 1
fi

DEFAULT_VERSION="v${WORKSPACE_VERSION}"
VERSION="${DEFAULT_VERSION}"
PLATFORM=""
OUTPUT_DIR="dist"
VERIFY=false
CHECK_VERSION=false

usage() {
    cat <<'EOF'
Usage: scripts/package-release.sh [OPTIONS]

Build and package relocatable HaMS SDK release artifacts (shared library,
C headers, and relocatable pkg-config metadata).

Options:
  --version <ver>      Release version tag/prefix (default: v<workspace.package.version>)
  --platform <plat>    Target platform slug (linux-x86_64, linux-aarch64, macos-aarch64)
  --output-dir <dir>   Output directory for .tar.gz and .sha256 (default: dist)
  --check-version      Assert --version matches v<workspace.package.version> in Cargo.toml
  --verify             Extract generated archive and run pkg-config + sample-c smoke test
  -h, --help           Show this help message
EOF
}

while [[ $# -gt 0 ]]; do
    case "$1" in
        --version)
            VERSION="${2:-}"
            shift 2
            ;;
        --platform)
            PLATFORM="${2:-}"
            shift 2
            ;;
        --output-dir)
            OUTPUT_DIR="${2:-}"
            shift 2
            ;;
        --check-version)
            CHECK_VERSION=true
            shift
            ;;
        --verify)
            VERIFY=true
            shift
            ;;
        -h|--help)
            usage
            exit 0
            ;;
        *)
            echo "Unknown option: $1" >&2
            usage >&2
            exit 1
            ;;
    esac
done

if [[ "${CHECK_VERSION}" == "true" ]] && [[ "${VERSION}" != "v${WORKSPACE_VERSION}" ]]; then
    echo "Version mismatch: requested --version '${VERSION}' does not match Cargo.toml [workspace.package] version 'v${WORKSPACE_VERSION}'" >&2
    exit 1
fi

detect_platform() {
    local os arch
    os="$(uname -s)"
    arch="$(uname -m)"
    case "${os}:${arch}" in
        Linux:x86_64|Linux:amd64) echo "linux-x86_64" ;;
        Linux:aarch64|Linux:arm64) echo "linux-aarch64" ;;
        Darwin:arm64|Darwin:aarch64) echo "macos-aarch64" ;;
        Darwin:x86_64) echo "macos-x86_64" ;;
        *)
            echo "Unsupported host OS/arch combination: ${os}/${arch}" >&2
            exit 1
            ;;
    esac
}

if [[ -z "${PLATFORM}" ]]; then
    PLATFORM="$(detect_platform)"
fi

if [[ "${PLATFORM}" == macos-* ]] || [[ "$(uname -s)" == "Darwin" ]]; then
    LIB_NAME="libhams.dylib"
else
    LIB_NAME="libhams.so"
fi

cd "${REPO_ROOT}"

echo "Building release libhams for ${PLATFORM} (${VERSION})..."
cargo build --release -p hams

TARGET_ROOT="${CARGO_TARGET_DIR:-${REPO_ROOT}/target}"
HAMS_GEN_DIR="${CARGO_TARGET_DIR:-${REPO_ROOT}/hams/target}"
FFI_LOG2_GEN_DIR="${CARGO_TARGET_DIR:-${REPO_ROOT}/ffi-log2/target}"

LIB_SRC="${TARGET_ROOT}/release/${LIB_NAME}"
HAMS_H_SRC="${HAMS_GEN_DIR}/hams.h"
HAMS_PC_SRC="${HAMS_GEN_DIR}/hams.pc"
FFI_LOG2_H_SRC="${FFI_LOG2_GEN_DIR}/ffi-log2.h"

for required in "${LIB_SRC}" "${HAMS_H_SRC}" "${HAMS_PC_SRC}" "${FFI_LOG2_H_SRC}"; do
    if [[ ! -f "${required}" ]]; then
        echo "Expected build artifact missing: ${required}" >&2
        exit 1
    fi
done

WORK_DIR="$(mktemp -d)"
cleanup() {
    rm -rf "${WORK_DIR}"
}
trap cleanup EXIT

ARCHIVE_STEM="hams-${VERSION}-${PLATFORM}"
STAGE_DIR="${WORK_DIR}/${ARCHIVE_STEM}"
mkdir -p "${STAGE_DIR}/include" "${STAGE_DIR}/lib/pkgconfig"

cp "${HAMS_H_SRC}" "${STAGE_DIR}/include/hams.h"
cp "${FFI_LOG2_H_SRC}" "${STAGE_DIR}/include/ffi-log2.h"
cp "${LIB_SRC}" "${STAGE_DIR}/lib/${LIB_NAME}"
cp "${HAMS_PC_SRC}" "${STAGE_DIR}/lib/pkgconfig/hams.pc"

if [[ "$(uname -s)" == "Darwin" ]]; then
    install_name_tool -id "@rpath/${LIB_NAME}" "${STAGE_DIR}/lib/${LIB_NAME}"
fi

mkdir -p "${OUTPUT_DIR}"
ABS_OUTPUT_DIR="$(cd "${OUTPUT_DIR}" && pwd)"
TARBALL_NAME="${ARCHIVE_STEM}.tar.gz"
TARBALL_PATH="${ABS_OUTPUT_DIR}/${TARBALL_NAME}"

COPYFILE_DISABLE=1 tar -C "${WORK_DIR}" -czf "${TARBALL_PATH}" "${ARCHIVE_STEM}"

if command -v sha256sum >/dev/null 2>&1; then
    (cd "${ABS_OUTPUT_DIR}" && sha256sum "${TARBALL_NAME}" > "${TARBALL_NAME}.sha256")
else
    (cd "${ABS_OUTPUT_DIR}" && shasum -a 256 "${TARBALL_NAME}" > "${TARBALL_NAME}.sha256")
fi

echo "Packaged: ${TARBALL_PATH}"
cat "${TARBALL_PATH}.sha256"

if [[ "${VERIFY}" == "true" ]]; then
    echo "Verifying unpacked archive via pkg-config and sample-c/hello.c..."
    VERIFY_DIR="${WORK_DIR}/verify"
    mkdir -p "${VERIFY_DIR}"
    tar -C "${VERIFY_DIR}" -xzf "${TARBALL_PATH}"

    PKG_DIR="${VERIFY_DIR}/${ARCHIVE_STEM}/lib/pkgconfig"
    export PKG_CONFIG_PATH="${PKG_DIR}"
    pkg-config --exists --print-errors hams
    echo "pkg-config version: $(pkg-config --modversion hams)"

    CFLAGS_AND_LIBS=()
    while IFS= read -r token; do
        CFLAGS_AND_LIBS+=("${token}")
    done < <(pkg-config --cflags --libs hams | tr ' ' '\n' | grep -v '^$')

    cc -std=c11 -Wall -Wextra -Werror \
        "${REPO_ROOT}/sample-c/hello.c" \
        "${CFLAGS_AND_LIBS[@]}" \
        -o "${VERIFY_DIR}/hello_c"
    "${VERIFY_DIR}/hello_c"
    echo "Archive verification succeeded."
fi
