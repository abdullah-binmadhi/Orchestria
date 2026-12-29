#!/usr/bin/env bash
# Generates reproducible per-module LLVM line coverage reports for Orchestria.
#
# Explicitly reports UNAVAILABLE when `cargo-llvm-cov` or `llvm-tools-preview`
# is not installed locally; set ORCHESTRIA_REQUIRE_COVERAGE=1 in CI to fail loudly.

set -euo pipefail

OUT_DIR="${ORCHESTRIA_COVERAGE_REPORT_DIR:-target/coverage-reports}"
REQUIRE="${ORCHESTRIA_REQUIRE_COVERAGE:-0}"
mkdir -p "$OUT_DIR"

RUSTC_VER="$(rustc --version 2>/dev/null || echo 'unknown')"
OS_INFO="$(uname -srm 2>/dev/null || echo 'unknown')"

if ! command -v cargo-llvm-cov >/dev/null 2>&1; then
    MSG="UNAVAILABLE: cargo-llvm-cov is not installed. Install via \`cargo install cargo-llvm-cov\` and \`rustup component add llvm-tools-preview\`."
    echo "[COVERAGE] $MSG"
    cat <<EOF > "$OUT_DIR/coverage_by_module.md"
# Orchestria Coverage Report by Module

- **Status:** \`UNAVAILABLE\`
- **Toolchain:** \`${RUSTC_VER}\`
- **Host:** \`${OS_INFO}\`
- **Reason:** ${MSG}
EOF
    cat <<EOF > "$OUT_DIR/coverage_by_module.json"
{
  "status": "unavailable",
  "toolchain": "${RUSTC_VER}",
  "host": "${OS_INFO}",
  "reason": "${MSG}"
}
EOF
    if [[ "$REQUIRE" == "1" ]]; then
        exit 1
    fi
    exit 0
fi

RAW_JSON="$OUT_DIR/llvm_cov_raw.json"
echo "[COVERAGE] Running cargo llvm-cov --locked --json ..."
cargo llvm-cov --locked --json --output-path "$RAW_JSON" -- --test-threads=1

python3 - "$RAW_JSON" "$OUT_DIR" "$RUSTC_VER" "$OS_INFO" <<'PY'
import json, os, sys

raw_path, out_dir, rustc_ver, os_info = sys.argv[1:5]
data = json.load(open(raw_path, encoding="utf-8"))
# Apply the same repository-relative exclusions to every bucket, including
# driver and download workers. Inline tests remain part of their source file.
def production_path(filename):
    path = os.path.relpath(filename).replace("\\", "/")
    if not path.startswith("src/") or path.endswith("/tests.rs") or "/tests/" in path:
        return None
    return "/" + path

files = []
for entry in data["data"][0]["files"]:
    path = production_path(entry["filename"])
    if path:
        files.append((path, entry["summary"]["lines"]))

buckets = [
    ("Counted application source (src/)", lambda p: "/src/" in p, 85.0),
    ("DSP subsystem (src/dsp/)", lambda p: "/src/dsp/" in p, 95.0),
    ("Audio callback (src/dsp/streamer/callback.rs)", lambda p: p.endswith("/src/dsp/streamer/callback.rs"), 95.0),
    ("Updater installation (src/harvest/updater/)", lambda p: "/src/harvest/updater/" in p, 90.0),
    ("Acquisition & harvest (src/harvest/)", lambda p: "/src/harvest/" in p, 85.0),
    ("Download worker (src/ui/downloader/worker/)", lambda p: "/src/ui/downloader/worker/" in p, 85.0),
    ("Media tagging (src/harvest/tagger.rs)", lambda p: p.endswith("/src/harvest/tagger.rs"), 85.0),
    ("Queue domain (src/queue/)", lambda p: "/src/queue/" in p, 90.0),
    ("Driver & routing (src/driver/)", lambda p: "/src/driver/" in p, 85.0),
    ("UI & modals (src/ui/)", lambda p: "/src/ui/" in p, 80.0),
]

rows = []
for label, pred, target in buckets:
    covered = 0
    total = 0
    for path, lines in files:
        if pred(path):
            covered += lines["covered"]
            total += lines["count"]
    pct = (100.0 * covered / total) if total > 0 else 0.0
    rows.append({
        "module": label,
        "covered_lines": covered,
        "total_lines": total,
        "line_coverage_pct": round(pct, 2),
        "target_pct": target,
    })

md = [
    "# Orchestria Coverage Report by Module",
    "",
    "- **Status:** `passed`",
    f"- **Toolchain:** `{rustc_ver}`",
    f"- **Host:** `{os_info}`",
    "- **Method:** LLVM source-based line coverage (`cargo llvm-cov --locked`), counting source under `src/` except `tests.rs` files and `tests/` subtrees.",
    "",
    "| Module | Covered / Total Lines | Line Coverage | Milestone Goal |",
    "|---|---:|---:|---:|",
]
for r in rows:
    md.append(
        f"| {r['module']} | {r['covered_lines']} / {r['total_lines']} | {r['line_coverage_pct']:.2f}% | {r['target_pct']:.0f}% |"
    )

with open(os.path.join(out_dir, "coverage_by_module.md"), "w", encoding="utf-8") as fh:
    fh.write("\n".join(md) + "\n")

with open(os.path.join(out_dir, "coverage_by_module.json"), "w", encoding="utf-8") as fh:
    json.dump(
        {
            "status": "passed",
            "toolchain": rustc_ver,
            "host": os_info,
            "modules": rows,
        },
        fh,
        indent=2,
    )

print("\n".join(md))
PY
