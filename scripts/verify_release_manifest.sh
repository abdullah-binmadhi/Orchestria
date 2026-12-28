#!/usr/bin/env bash
# Verifies packaged Orchestria release archives, SHA256SUMS manifest coverage across all
# five supported target builds, and optional/required Minisign Ed25519 signature.
#
# Usage:
#   bash scripts/verify_release_manifest.sh --archive dist/orchestria-linux-arm64.tar.gz [--smoke-run]
#   bash scripts/verify_release_manifest.sh <release_artifacts_dir> [--require-minisig]

set -euo pipefail

PUBLIC_KEY="RWQoxXAAqo6ZNmIo4jcnQER2kQq5TbsafoxxljDBJ94yl1OLYLPfqEHs"
MIN_BIN_BYTES=1000000

verify_single_archive() {
    local archive="$1"
    local smoke_run="$2"

    if [[ ! -f "$archive" ]]; then
        echo "[MANIFEST FAIL] Archive not found: $archive"
        exit 1
    fi

    local base
    base="$(basename "$archive")"
    local tmpdir
    tmpdir="$(mktemp -d)"
    local ret=0
    if [[ "$base" == *.zip ]]; then
        if command -v unzip >/dev/null 2>&1; then
            unzip -q "$archive" -d "$tmpdir" || ret=$?
        elif command -v python3 >/dev/null 2>&1 && python3 -c "import zipfile" >/dev/null 2>&1; then
            python3 -m zipfile -e "$archive" "$tmpdir" || ret=$?
        elif command -v python >/dev/null 2>&1 && python -c "import zipfile" >/dev/null 2>&1; then
            # Git Bash on Windows ships GNU tar, which cannot read ZIP archives.
            python -m zipfile -e "$archive" "$tmpdir" || ret=$?
        elif command -v bsdtar >/dev/null 2>&1; then
            bsdtar -xf "$archive" -C "$tmpdir" || ret=$?
        elif command -v powershell >/dev/null 2>&1; then
            powershell -NoProfile -Command "Expand-Archive -LiteralPath '$archive' -DestinationPath '$tmpdir' -Force" || ret=$?
        else
            echo "[MANIFEST FAIL] ZIP verification requires unzip, Python, bsdtar, or PowerShell." >&2
            ret=1
        fi
    else
        tar -xzf "$archive" -C "$tmpdir" || ret=$?
    fi
    if [[ "$ret" -ne 0 ]]; then
        rm -rf "$tmpdir"
        echo "[MANIFEST FAIL] Failed to extract $base"
        exit 1
    fi

    local expected_bin="orchestria"
    local expected_installer="install.sh"
    if [[ "$base" == *windows* ]]; then
        expected_bin="orchestria.exe"
        expected_installer="install.ps1"
    fi

    for req in "$expected_bin" "$expected_installer" "README.md" "LICENSE"; do
        if [[ ! -f "$tmpdir/$req" ]]; then
            rm -rf "$tmpdir"
            echo "[MANIFEST FAIL] $base missing required payload file: $req"
            exit 1
        fi
    done

    if [[ "$base" == *macos* ]] && [[ ! -d "$tmpdir/OrchestriaAudio.driver" ]]; then
        rm -rf "$tmpdir"
        echo "[MANIFEST FAIL] $base missing bundled OrchestriaAudio.driver"
        exit 1
    fi

    local bin_size
    bin_size="$(wc -c < "$tmpdir/$expected_bin" | tr -d ' ')"
    if [[ "$bin_size" -lt "$MIN_BIN_BYTES" ]]; then
        rm -rf "$tmpdir"
        echo "[MANIFEST FAIL] $base binary too small (${bin_size} bytes < ${MIN_BIN_BYTES})"
        exit 1
    fi

    echo "[ARCHIVE OK] $base payload verified (${expected_bin}=${bin_size} bytes)"

    if [[ "$smoke_run" == "1" ]]; then
        chmod +x "$tmpdir/$expected_bin" 2>/dev/null || true
        local ver_out
        if ! ver_out="$("$tmpdir/$expected_bin" --version)"; then
            rm -rf "$tmpdir"
            echo "[MANIFEST FAIL] Smoke execution failed for $base"
            exit 1
        fi
        echo "[SMOKE OK] $base -> $ver_out"
        if [[ "$ver_out" != *orchestria* ]]; then
            rm -rf "$tmpdir"
            echo "[MANIFEST FAIL] Unexpected --version output: $ver_out"
            exit 1
        fi
    fi

    rm -rf "$tmpdir"
}

if [[ "${1:-}" == "--archive" ]]; then
    ARCHIVE="${2:-}"
    SMOKE=0
    if [[ "${3:-}" == "--smoke-run" ]]; then
        SMOKE=1
    fi
    verify_single_archive "$ARCHIVE" "$SMOKE"
    exit 0
fi

DIR="${1:-}"
REQUIRE_SIG=0
if [[ "${2:-}" == "--require-minisig" ]]; then
    REQUIRE_SIG=1
fi

if [[ -z "$DIR" || ! -d "$DIR" ]]; then
    echo "Usage: $0 <release_artifacts_dir> [--require-minisig]"
    echo "       $0 --archive <archive_path> [--smoke-run]"
    exit 1
fi

EXPECTED_ARCHIVES=(
    "orchestria-macos-arm64.tar.gz"
    "orchestria-macos-x86_64.tar.gz"
    "orchestria-windows-x64.zip"
    "orchestria-linux-x86_64.tar.gz"
    "orchestria-linux-arm64.tar.gz"
)

for art in "${EXPECTED_ARCHIVES[@]}"; do
    if [[ ! -f "$DIR/$art" ]]; then
        echo "[MANIFEST FAIL] Missing expected packaged release build: $DIR/$art"
        exit 1
    fi
    verify_single_archive "$DIR/$art" 0
done

if [[ ! -f "$DIR/SHA256SUMS" ]]; then
    echo "[MANIFEST FAIL] Missing $DIR/SHA256SUMS"
    exit 1
fi

for art in "${EXPECTED_ARCHIVES[@]}"; do
    if ! grep -Eq "^[0-9a-fA-F]{64}[[:space:]]+\*?${art}$" "$DIR/SHA256SUMS"; then
        echo "[MANIFEST FAIL] SHA256SUMS missing valid digest entry for $art"
        exit 1
    fi
done

(
    cd "$DIR"
    if command -v sha256sum >/dev/null 2>&1; then
        sha256sum -c SHA256SUMS
    elif command -v shasum >/dev/null 2>&1; then
        shasum -a 256 -c SHA256SUMS
    else
        echo "[MANIFEST FAIL] Neither sha256sum nor shasum is available."
        exit 1
    fi
)
echo "[MANIFEST OK] All 5 packaged builds match SHA256SUMS."

if [[ -f "$DIR/SHA256SUMS.minisig" ]]; then
    if command -v minisign >/dev/null 2>&1; then
        minisign -V -P "$PUBLIC_KEY" -m "$DIR/SHA256SUMS" -x "$DIR/SHA256SUMS.minisig"
        echo "[SIGNATURE OK] SHA256SUMS.minisig verified against embedded public key."
    else
        echo "[SIGNATURE UNAVAILABLE] minisign CLI not installed on host."
        if [[ "$REQUIRE_SIG" == "1" ]]; then
            exit 1
        fi
    fi
else
    echo "[SIGNATURE NOTICE] SHA256SUMS.minisig not present."
    if [[ "$REQUIRE_SIG" == "1" ]]; then
        echo "[MANIFEST FAIL] --require-minisig specified, but SHA256SUMS.minisig is missing."
        exit 1
    fi
fi

echo "Release manifest verification PASSED."
