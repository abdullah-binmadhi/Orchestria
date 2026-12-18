#!/usr/bin/env bash
# Syncs the globally installed `orchestria` binary (~/.local/bin/orchestria)
# with the current repository HEAD release build.
#
# Usage:
#   scripts/sync-local.sh                  # rebuild & install if stale
#   scripts/sync-local.sh --if-stale       # same, used by .githooks/pre-push
#   scripts/sync-local.sh --force          # always rebuild & install
#   scripts/sync-local.sh --install-hooks  # activate .githooks/ + sync now
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO_ROOT="$(cd "$SCRIPT_DIR/.." && pwd)"

FORCE=0
INSTALL_HOOKS=0

for arg in "$@"; do
    case "$arg" in
        --force|-f) FORCE=1 ;;
        --if-stale) FORCE=0 ;;
        --install-hooks) INSTALL_HOOKS=1 ;;
        -h|--help)
            echo "Usage: $0 [--if-stale | --force | --install-hooks]"
            exit 0
            ;;
    esac
done

if [ "$INSTALL_HOOKS" -eq 1 ]; then
    git -C "$REPO_ROOT" config core.hooksPath .githooks
    chmod +x "$REPO_ROOT/.githooks/pre-push" "$REPO_ROOT/scripts/sync-local.sh"
    echo "[orchestria] Git hooks enabled (core.hooksPath = .githooks)."
fi

INSTALL_DIR="$HOME/.local/bin"
if [ -w "/usr/local/bin" ] && [ -f "/usr/local/bin/orchestria" ] && [ ! -f "$HOME/.local/bin/orchestria" ]; then
    INSTALL_DIR="/usr/local/bin"
fi
mkdir -p "$INSTALL_DIR"
TARGET_BIN="$INSTALL_DIR/orchestria"

HEAD_SHA="$(git -C "$REPO_ROOT" rev-parse --short=7 HEAD 2>/dev/null || echo unknown)"
INSTALLED_VER=""
if [ -x "$TARGET_BIN" ]; then
    INSTALLED_VER="$("$TARGET_BIN" --version 2>/dev/null || true)"
fi

LOCAL_RELEASE_BIN="$REPO_ROOT/target/release/orchestria"
LOCAL_RELEASE_VER=""
if [ -x "$LOCAL_RELEASE_BIN" ]; then
    LOCAL_RELEASE_VER="$("$LOCAL_RELEASE_BIN" --version 2>/dev/null || true)"
fi

DIRTY_TREE=0
if [ -n "$(git -C "$REPO_ROOT" status --porcelain 2>/dev/null || true)" ]; then
    DIRTY_TREE=1
fi

if [ "$FORCE" -eq 0 ] && [ "$DIRTY_TREE" -eq 0 ] && [ "$HEAD_SHA" != "unknown" ]; then
    if [[ "$INSTALLED_VER" == *"($HEAD_SHA)"* ]]; then
        echo "[orchestria] Global binary at $TARGET_BIN is already up to date ($INSTALLED_VER)."
        exit 0
    fi
fi

# Rebuild release binary if missing, dirty, forced, or built at a different SHA
NEED_BUILD=1
if [ "$FORCE" -eq 0 ] && [ "$DIRTY_TREE" -eq 0 ] && [ "$HEAD_SHA" != "unknown" ]; then
    if [[ "$LOCAL_RELEASE_VER" == *"($HEAD_SHA)"* ]]; then
        NEED_BUILD=0
    fi
fi

if [ "$NEED_BUILD" -eq 1 ]; then
    echo "[orchestria] Building release binary for commit $HEAD_SHA..."
    cargo build --release --manifest-path "$REPO_ROOT/Cargo.toml"
fi

if [ ! -x "$LOCAL_RELEASE_BIN" ]; then
    echo "[orchestria] Error: release binary not found at $LOCAL_RELEASE_BIN" >&2
    exit 1
fi

atomic_install() {
    local src="$1"
    local dst="$2"
    local dir
    dir="$(dirname "$dst")"
    mkdir -p "$dir"
    local tmp="$dst.new.$$"
    install -m 0755 "$src" "$tmp"
    mv -f "$tmp" "$dst"
}

atomic_install "$LOCAL_RELEASE_BIN" "$TARGET_BIN"
echo "[orchestria] Installed $("$TARGET_BIN" --version 2>/dev/null || echo orchestria) -> $TARGET_BIN"

# Keep ~/.cargo/bin/orchestria synced too if it exists as a regular file (avoid PATH shadowing)
CARGO_BIN="$HOME/.cargo/bin/orchestria"
if [ -f "$CARGO_BIN" ] && [ ! -L "$CARGO_BIN" ] && [ "$CARGO_BIN" != "$TARGET_BIN" ]; then
    atomic_install "$LOCAL_RELEASE_BIN" "$CARGO_BIN"
    echo "[orchestria] Also synced duplicate binary at $CARGO_BIN"
fi

# Refresh macOS HAL driver bundle alongside binary if built
if [ "$(uname -s)" = "Darwin" ]; then
    xattr -dr com.apple.quarantine "$TARGET_BIN" 2>/dev/null || true
    if [ -d "$REPO_ROOT/drivers/orchestria_hal/OrchestriaAudio.driver" ]; then
        rm -rf "$INSTALL_DIR/OrchestriaAudio.driver"
        cp -R "$REPO_ROOT/drivers/orchestria_hal/OrchestriaAudio.driver" "$INSTALL_DIR/"
        xattr -dr com.apple.quarantine "$INSTALL_DIR/OrchestriaAudio.driver" 2>/dev/null || true
    fi
fi
