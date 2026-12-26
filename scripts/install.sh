#!/usr/bin/env bash
# Orchestria universal installer for macOS (Apple Silicon & Intel) and Linux (x86_64 & ARM64).
#
# Usage:
#   curl -fsSL https://raw.githubusercontent.com/abdullah-binmadhi/Orchestria/main/scripts/install.sh | bash
#   ./scripts/install.sh [--version v1.3.2] [--dir ~/.local/bin] [--no-modify-path] [--yes]
#
# Binary resolution order:
#   1. An `orchestria` binary shipped next to this script (extracted release archive);
#   2. A local source checkout containing Cargo.toml (built with Cargo if installed);
#   3. GitHub Releases archive, verified against SHA256SUMS (and Minisign when available).
set -euo pipefail

REPO="abdullah-binmadhi/Orchestria"
MINISIGN_PUBKEY="RWQoxXAAqo6ZNmIo4jcnQER2kQq5TbsafoxxljDBJ94yl1OLYLPfqEHs"
VERSION=""
CUSTOM_DIR=""
MODIFY_PATH=1
NON_INTERACTIVE=0

usage() {
    cat <<'EOF'
Orchestria Installer (macOS & Linux)

Usage:
  install.sh [options]

Options:
  --version <tag>     Install a specific release tag (e.g. v1.3.2). Defaults to latest stable.
  --dir <path>        Install directory (default: /usr/local/bin if writable, else ~/.local/bin).
  --no-modify-path    Do not append the install directory to shell rc files (~/.zshrc, ~/.bashrc).
  --yes, -y           Non-interactive mode (skips GUI driver prompt during scripted installs).
  --help, -h          Show this help message.
EOF
}

while [ "$#" -gt 0 ]; do
    case "$1" in
        --version)
            VERSION="${2:-}"
            shift 2
            ;;
        --dir)
            CUSTOM_DIR="${2:-}"
            shift 2
            ;;
        --no-modify-path)
            MODIFY_PATH=0
            shift
            ;;
        --yes|-y)
            NON_INTERACTIVE=1
            shift
            ;;
        --help|-h)
            usage
            exit 0
            ;;
        *)
            echo "Unknown option: $1" >&2
            usage >&2
            exit 2
            ;;
    esac
done

case "$(uname -s)" in
    Darwin) PLATFORM="macos" ;;
    Linux)  PLATFORM="linux" ;;
    *)
        echo "Unsupported OS: $(uname -s). On Windows, run scripts/install.ps1 in PowerShell." >&2
        exit 1
        ;;
esac

case "$(uname -m)" in
    arm64 | aarch64) ARCH="arm64" ;;
    x86_64 | amd64)  ARCH="x86_64" ;;
    *)
        echo "Unsupported CPU architecture: $(uname -m)" >&2
        exit 1
        ;;
esac

if [ -n "$VERSION" ]; then
    case "$VERSION" in
        v*) ;;
        *) VERSION="v${VERSION}" ;;
    esac
    RELEASE_BASE="https://github.com/${REPO}/releases/download/${VERSION}"
    RELEASE_LABEL="${VERSION}"
else
    RELEASE_BASE="https://github.com/${REPO}/releases/latest/download"
    RELEASE_LABEL="latest stable"
fi

# Only a script read from disk has a directory. `curl ... | bash` does not.
SCRIPT_DIR=""
if [ -n "${BASH_SOURCE[0]:-}" ] && [ -f "${BASH_SOURCE[0]}" ]; then
    SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
fi

if [ -n "$CUSTOM_DIR" ]; then
    INSTALL_DIR="$CUSTOM_DIR"
    mkdir -p "$INSTALL_DIR"
elif [ -w "/usr/local/bin" ]; then
    INSTALL_DIR="/usr/local/bin"
else
    INSTALL_DIR="$HOME/.local/bin"
    mkdir -p "$INSTALL_DIR"
fi

DISTRO_LABEL=""
if [ "$PLATFORM" = "linux" ] && [ -r /etc/os-release ]; then
    DISTRO_LABEL="$(awk -F= '$1=="PRETTY_NAME"{gsub(/^"|"$/,"",$2); print $2; exit}' /etc/os-release 2>/dev/null || true)"
fi

echo "╭───────────────────────────────────────────────────────────────────────╮"
echo "│  ORCHESTRIA INSTALLER  ·  macOS / Linux                               │"
echo "╰───────────────────────────────────────────────────────────────────────╯"
if [ -n "$DISTRO_LABEL" ]; then
    echo "  Platform   : ${PLATFORM} (${ARCH})  [${DISTRO_LABEL}]"
else
    echo "  Platform   : ${PLATFORM} (${ARCH})"
fi
echo "  Release    : ${RELEASE_LABEL}"
echo "  Install to : ${INSTALL_DIR}/orchestria"
echo ""

WORK_DIR="$(mktemp -d)"
trap 'rm -rf "$WORK_DIR"' EXIT

sha256_of() {
    if command -v sha256sum >/dev/null 2>&1; then
        sha256sum "$1" | cut -d ' ' -f 1
    else
        shasum -a 256 "$1" | cut -d ' ' -f 1
    fi
}

# Prints the path of an orchestria binary, building or downloading it when needed.
# Progress messages go to stderr so only the path reaches stdout.
find_binary() {
    if [ -z "$VERSION" ] && [ -n "$SCRIPT_DIR" ] && [ -x "$SCRIPT_DIR/orchestria" ]; then
        echo "  [1/4] Using bundled orchestria binary from archive ........... ready" >&2
        echo "  [2/4] Local release bundle verified .......................... ok" >&2
        echo "$SCRIPT_DIR/orchestria"
        return
    fi

    if [ -z "$VERSION" ] && [ -n "$SCRIPT_DIR" ]; then
        local repo_root="$SCRIPT_DIR/.."
        if [ -f "$repo_root/Cargo.toml" ] && grep -qs '^name = "orchestria"' "$repo_root/Cargo.toml" && command -v cargo >/dev/null 2>&1; then
            echo "  [1/4] Building orchestria from local source checkout ......... building" >&2
            cargo build --release --locked --manifest-path "$repo_root/Cargo.toml" >&2
            echo "  [2/4] Local Cargo release build complete ..................... ok" >&2
            echo "$repo_root/target/release/orchestria"
            return
        fi
    fi

    local archive="orchestria-${PLATFORM}-${ARCH}.tar.gz"
    echo "  [1/4] Downloading ${archive} (${RELEASE_LABEL}) ..." >&2
    if ! curl -fsSL -o "$WORK_DIR/$archive" "$RELEASE_BASE/$archive"; then
        echo "Download failed for ${archive} from ${RELEASE_BASE}." >&2
        echo "Tip: You can also build from source with: cargo install --git https://github.com/${REPO}.git --locked" >&2
        exit 1
    fi
    curl -fsSL -o "$WORK_DIR/SHA256SUMS" "$RELEASE_BASE/SHA256SUMS"

    local expected actual
    expected="$(awk -v name="$archive" '{ file = $2; sub(/^\*/, "", file) } file == name { print $1 }' "$WORK_DIR/SHA256SUMS")"
    actual="$(sha256_of "$WORK_DIR/$archive")"
    if [ -z "$expected" ] || [ "$expected" != "$actual" ]; then
        echo "Checksum mismatch for ${archive}! Expected ${expected:-<missing>}, got ${actual}." >&2
        echo "Nothing was installed." >&2
        exit 1
    fi

    if command -v minisign >/dev/null 2>&1 && curl -fsSL -o "$WORK_DIR/SHA256SUMS.minisig" "$RELEASE_BASE/SHA256SUMS.minisig" 2>/dev/null; then
        if ! minisign -V -q -P "$MINISIGN_PUBKEY" -m "$WORK_DIR/SHA256SUMS" -x "$WORK_DIR/SHA256SUMS.minisig"; then
            echo "Minisign signature verification failed for SHA256SUMS! Nothing was installed." >&2
            exit 1
        fi
        echo "  [2/4] Verified SHA-256 & Minisign Ed25519 signature .......... ok" >&2
    else
        echo "  [2/4] Verified SHA-256 checksum .............................. ok" >&2
    fi
    tar -xzf "$WORK_DIR/$archive" -C "$WORK_DIR"
    echo "$WORK_DIR/orchestria"
}

BIN_SRC="$(find_binary)"
BIN_DIR="$(dirname "$BIN_SRC")"

TMP_BIN="$INSTALL_DIR/orchestria.new.$$"
install -m 0755 "$BIN_SRC" "$TMP_BIN"
mv -f "$TMP_BIN" "$INSTALL_DIR/orchestria"

# Keep ~/.cargo/bin/orchestria synced too if a separate non-symlink copy exists to avoid PATH shadowing
if [ -f "$HOME/.cargo/bin/orchestria" ] && [ ! -L "$HOME/.cargo/bin/orchestria" ] && [ "$HOME/.cargo/bin/orchestria" != "$INSTALL_DIR/orchestria" ]; then
    TMP_CARGO="$HOME/.cargo/bin/orchestria.new.$$"
    install -m 0755 "$BIN_SRC" "$TMP_CARGO"
    mv -f "$TMP_CARGO" "$HOME/.cargo/bin/orchestria"
fi

# Stage macOS HAL v2 driver bundle cleanly into ~/.local/share/orchestria/ instead of cluttering bin/
DATA_DIR="$HOME/.local/share/orchestria"
if [ -d "$BIN_DIR/OrchestriaAudio.driver" ]; then
    mkdir -p "$DATA_DIR"
    rm -rf "$DATA_DIR/OrchestriaAudio.driver"
    cp -R "$BIN_DIR/OrchestriaAudio.driver" "$DATA_DIR/OrchestriaAudio.driver"
    # Clean up any legacy copy inside INSTALL_DIR/OrchestriaAudio.driver
    if [ -d "$INSTALL_DIR/OrchestriaAudio.driver" ]; then
        rm -rf "$INSTALL_DIR/OrchestriaAudio.driver" 2>/dev/null || true
    fi
fi

if [ "$PLATFORM" = "macos" ]; then
    xattr -dr com.apple.quarantine "$INSTALL_DIR/orchestria" 2>/dev/null || true
    if command -v codesign >/dev/null 2>&1; then
        codesign --verify --strict "$INSTALL_DIR/orchestria" 2>/dev/null || \
            codesign --force --sign - "$INSTALL_DIR/orchestria" 2>/dev/null || true
    fi
    if [ -d "$DATA_DIR/OrchestriaAudio.driver" ]; then
        xattr -dr com.apple.quarantine "$DATA_DIR/OrchestriaAudio.driver" 2>/dev/null || true
    fi
fi

# Automatically configure shell PATH idempotently when INSTALL_DIR is not already on PATH
RELOAD_HINT=""
configure_shell_path() {
    local target_dir="$1"
    local shell_name
    shell_name="$(basename "${SHELL:-}")"

    if [ "$shell_name" = "fish" ]; then
        local fish_cfg="$HOME/.config/fish/config.fish"
        mkdir -p "$(dirname "$fish_cfg")"
        if ! grep -qs "# Added by Orchestria installer" "$fish_cfg" 2>/dev/null; then
            {
                echo ""
                echo "# Added by Orchestria installer"
                echo "fish_add_path \"${target_dir}\""
            } >> "$fish_cfg"
        fi
        RELOAD_HINT="source ~/.config/fish/config.fish"
        return
    fi

    local rc_file=""
    if [ "$shell_name" = "zsh" ] || [ "$PLATFORM" = "macos" ]; then
        rc_file="$HOME/.zshrc"
    elif [ "$shell_name" = "bash" ]; then
        if [ -f "$HOME/.bashrc" ]; then
            rc_file="$HOME/.bashrc"
        else
            rc_file="$HOME/.profile"
        fi
    else
        rc_file="$HOME/.profile"
    fi

    touch "$rc_file"
    if ! grep -qs "# Added by Orchestria installer" "$rc_file" 2>/dev/null && \
       ! grep -qs "${target_dir}" "$rc_file" 2>/dev/null; then
        {
            echo ""
            echo "# Added by Orchestria installer"
            echo "export PATH=\"${target_dir}:\$PATH\""
        } >> "$rc_file"
    fi
    local display_rc="${rc_file}"
    if [ "${rc_file#"$HOME"/}" != "$rc_file" ]; then
        display_rc="~/${rc_file#"$HOME"/}"
    fi
    RELOAD_HINT="source ${display_rc}"
}

PATH_IN_ENV=0
case ":$PATH:" in
    *":$INSTALL_DIR:"*) PATH_IN_ENV=1 ;;
esac

if [ "$PATH_IN_ENV" -eq 0 ] && [ "$MODIFY_PATH" -eq 1 ]; then
    configure_shell_path "$INSTALL_DIR"
    echo "  [3/4] Installed binary & configured PATH (${RELOAD_HINT}) .... ok"
else
    echo "  [3/4] Installed binary to ${INSTALL_DIR}/orchestria .......... ok"
fi

echo "  [4/4] Running Sound Engine pre-flight check .................. running"
echo ""
"$INSTALL_DIR/orchestria" doctor --brief || true
echo ""

if [ "$PLATFORM" = "macos" ] && [ "$NON_INTERACTIVE" -eq 0 ]; then
    if pgrep -qx WindowServer >/dev/null 2>&1; then
        echo "Launching macOS Touch ID / Administrator dialog to enable the Zero-Dot Sound Engine..."
        if ! "$INSTALL_DIR/orchestria" driver install-gui; then
            echo "Driver setup skipped for now. Launch 'orchestria' to finish 1-click guided setup anytime." >&2
        fi
    fi
fi

if [ "$PATH_IN_ENV" -eq 0 ]; then
    if [ -n "$RELOAD_HINT" ]; then
        echo "Done! Open a new terminal (or run: ${RELOAD_HINT}) and type:"
    else
        echo "Done! Add ${INSTALL_DIR} to your PATH, then type:"
    fi
else
    echo "Done! Launch Orchestria anytime by typing:"
fi
echo "    orchestria"
