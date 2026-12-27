#!/usr/bin/env bash
# Prevents new unreviewed Clippy warnings from entering the codebase while the
# triaged legacy style baseline (documented in docs/CODE_QUALITY_BASELINE.md) is
# burned down in isolated mechanical PRs.

set -euo pipefail

MAX_ALLOWED_WARNINGS="${ORCHESTRIA_CLIPPY_MAX_WARNINGS:-147}"

count=$(cargo clippy --locked --all-targets --message-format=json 2>/dev/null | python3 -c '
import sys, json
locs = set()
for line in sys.stdin:
    try:
        obj = json.loads(line)
    except Exception:
        continue
    if obj.get("reason") == "compiler-message":
        m = obj["message"]
        if m["level"] == "warning" and m.get("code"):
            code = m["code"]["code"]
            sp = (m.get("spans") or [{}])[0]
            locs.add((sp.get("file_name"), sp.get("line_start"), code))
print(len(locs))
')

echo "[CLIPPY BASELINE] Distinct warning locations: ${count} (ceiling: ${MAX_ALLOWED_WARNINGS})"
if [[ "$count" -gt "$MAX_ALLOWED_WARNINGS" ]]; then
    echo "[CLIPPY FAIL] Warning count (${count}) exceeded triaged baseline (${MAX_ALLOWED_WARNINGS})."
    echo "Run \`cargo clippy --locked --all-targets\` and resolve the new warnings."
    exit 1
fi
echo "[CLIPPY OK] No new unreviewed Clippy warnings introduced."
