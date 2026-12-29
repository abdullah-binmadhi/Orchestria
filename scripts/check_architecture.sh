#!/usr/bin/env bash
# Enforces Orchestria's module dependency boundaries in CI and local checks.
#
# Rules:
# 1. Non-UI domain modules (dsp, harvest, queue, driver, autoeq) must never import `crate::ui`,
#    `ratatui`, or `crossterm`.
# 2. Pure real-time DSP modules must remain independent of UI, network, disk, process spawning,
#    audio device backends (`cpal`), and acquisition/driver crates.
# 3. `src/queue/` must remain terminal-free and independent of audio devices and HTTP clients.

set -euo pipefail

fail=0

check_forbidden() {
    local label="$1"
    local pattern="$2"
    shift 2
    local matches status=0
    if command -v rg >/dev/null 2>&1; then
        matches=$(rg --no-ignore -n "$pattern" "$@") || status=$?
    else
        matches=$(grep -rnE "$pattern" "$@") || status=$?
    fi
    # Both tools return 1 for no matches and >1 for scan errors.
    if (( status > 1 )); then
        echo "[ARCH ERROR] Could not scan all paths for $label" >&2
        exit "$status"
    fi
    if [[ -n "$matches" ]]; then
        echo "[ARCH VIOLATION] $label:"
        echo "$matches"
        fail=1
    else
        echo "[ARCH OK] $label"
    fi
}

# 1. Domain modules must never depend on UI or terminal crates.
check_forbidden \
    "Non-UI modules must not import crate::ui, ratatui, or crossterm" \
    '\b(crate::ui|ratatui|crossterm)\b' \
    src/dsp src/harvest src/queue src/driver src/autoeq

# 2. Pure real-time DSP core must remain free of UI, network, disk, process, and device I/O.
PURE_DSP_FILES=(
    src/dsp/biquad.rs
    src/dsp/limiter.rs
    src/dsp/resampler.rs
    src/dsp/telemetry.rs
    src/dsp/test_signals.rs
    src/dsp/servo.rs
    src/dsp/callback_metrics.rs
    src/dsp/analysis_worker.rs
    src/dsp/enhancer/mod.rs
    src/dsp/enhancer/processor.rs
    src/dsp/enhancer/presets.rs
    src/dsp/enhancer/dac_mimicker.rs
    src/dsp/enhancer/gear.rs
)
if [[ -d src/dsp/servo ]]; then
    PURE_DSP_FILES+=(src/dsp/servo)
fi

check_forbidden \
    "Pure DSP modules must stay independent of UI, harvest, driver, autoeq, cpal, reqwest, disk, net, and processes" \
    '\b(crate::(ui|harvest|driver|autoeq)|cpal|reqwest|std::fs|std::net|std::process|ratatui|crossterm)\b' \
    "${PURE_DSP_FILES[@]}"

# 3. Queue domain module must remain independent of UI, audio devices, and HTTP.
check_forbidden \
    "Queue module must stay independent of UI, cpal, and reqwest" \
    '\b(crate::ui|ratatui|crossterm|cpal|reqwest)\b' \
    src/queue

if [[ "$fail" -ne 0 ]]; then
    echo "Architecture boundary checks FAILED."
    exit 1
fi

echo "All Orchestria architecture boundary checks PASSED."
