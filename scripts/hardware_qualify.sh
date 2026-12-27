#!/usr/bin/env bash
# Repeatable OS & Hardware Qualification + Soak-Test Runner for Orchestria.
#
# Records host OS/audio-stack metadata, binary diagnostics (`--version`, `doctor --brief`),
# automated DSP/RT/stress runs (quick, 2-hour load, or 8-hour overnight), RSS/CPU tracking,
# and explicit `pending_manual` checklist items for physical routing scenarios that cannot
# be automated safely (USB/Bluetooth unplug, sleep/wake, capture loss, audible verification).
#
# Usage:
#   bash scripts/hardware_qualify.sh --mode quick [--output target/hardware-reports] [--binary <path>] [--dry-run]
#   bash scripts/hardware_qualify.sh --mode load-2h
#   bash scripts/hardware_qualify.sh --mode overnight

set -euo pipefail

MODE="quick"
OUT_DIR="target/hardware-reports"
BINARY=""
DRY_RUN=0

while [[ $# -gt 0 ]]; do
    case "$1" in
        --mode)
            MODE="${2:-}"
            shift 2
            ;;
        --output)
            OUT_DIR="${2:-}"
            shift 2
            ;;
        --binary)
            BINARY="${2:-}"
            shift 2
            ;;
        --dry-run)
            DRY_RUN=1
            shift
            ;;
        -h|--help)
            sed -n '2,12p' "$0"
            exit 0
            ;;
        *)
            echo "Unknown argument: $1" >&2
            exit 2
            ;;
    esac
done

case "$MODE" in
    quick)     TARGET_SECS=0 ;;
    load-2h)   TARGET_SECS=7200 ;;
    overnight) TARGET_SECS=28800 ;;
    *)
        echo "Invalid --mode '$MODE' (expected: quick | load-2h | overnight)" >&2
        exit 2
        ;;
esac

mkdir -p "$OUT_DIR"

if [[ -z "$BINARY" ]]; then
    if [[ -x "target/release/orchestria" ]]; then
        BINARY="target/release/orchestria"
    elif command -v orchestria >/dev/null 2>&1; then
        BINARY="$(command -v orchestria)"
    fi
fi

OS_NAME="$(uname -s 2>/dev/null || echo 'unknown')"
ARCH_NAME="$(uname -m 2>/dev/null || echo 'unknown')"
KERNEL_INFO="$(uname -a 2>/dev/null || echo 'unknown')"
RUSTC_VER="$(rustc --version 2>/dev/null || echo 'unavailable')"
TIMESTAMP="$(date -u '+%Y-%m-%dT%H:%M:%SZ')"
REPORT_MD="$OUT_DIR/hardware_qualification_${MODE}.md"
REPORT_JSON="$OUT_DIR/hardware_qualification_${MODE}.json"
AUDIO_INV="$OUT_DIR/audio_inventory_${MODE}.txt"
DOCTOR_LOG="$OUT_DIR/doctor_${MODE}.txt"
SOAK_CSV="$OUT_DIR/soak_samples_${MODE}.csv"

# 1. Read-only audio stack inventory (never alters default OS routing).
{
    echo "=== Host: ${OS_NAME} / ${ARCH_NAME} ==="
    echo "=== Kernel: ${KERNEL_INFO} ==="
    echo "=== Timestamp: ${TIMESTAMP} ==="
    case "$OS_NAME" in
        Linux)
            if command -v pactl >/dev/null 2>&1; then
                echo "--- pactl info ---"
                pactl info 2>&1 || true
                echo "--- pactl list short sinks ---"
                pactl list short sinks 2>&1 || true
            else
                echo "pactl: unavailable"
            fi
            if command -v pw-cli >/dev/null 2>&1; then
                echo "--- pw-cli version ---"
                pw-cli info 0 2>&1 | head -n 20 || true
            else
                echo "pw-cli: unavailable"
            fi
            if command -v aplay >/dev/null 2>&1; then
                echo "--- aplay -l ---"
                aplay -l 2>&1 || true
            else
                echo "aplay: unavailable"
            fi
            ;;
        Darwin)
            sw_vers 2>&1 || true
            echo "--- system_profiler SPAudioDataType ---"
            system_profiler SPAudioDataType 2>&1 || true
            ;;
        MINGW*|MSYS*|CYGWIN*)
            powershell.exe -NoProfile -NonInteractive -Command \
                "Get-Service audiosrv | Format-Table -AutoSize; Get-CimInstance Win32_SoundDevice | Select-Object Name,Status | Format-Table -AutoSize" \
                2>&1 || echo "PowerShell audio probe unavailable"
            ;;
        *)
            echo "No OS-specific audio probe configured for ${OS_NAME}"
            ;;
    esac
} > "$AUDIO_INV"

# 2. Binary diagnostics (`--version` and `doctor --brief`).
BIN_STATUS="unavailable"
BIN_VERSION="unavailable"
DOCTOR_STATUS="unavailable"

if [[ -n "$BINARY" && -x "$BINARY" ]]; then
    if BIN_VERSION="$("$BINARY" --version 2>&1)"; then
        BIN_STATUS="passed"
    else
        BIN_STATUS="failed"
    fi
    if [[ "$DRY_RUN" == "1" ]]; then
        DOCTOR_STATUS="skipped_dry_run"
        echo "[DRY-RUN] Skipping doctor --brief" > "$DOCTOR_LOG"
    else
        if "$BINARY" doctor --brief > "$DOCTOR_LOG" 2>&1; then
            DOCTOR_STATUS="passed"
        else
            DOCTOR_STATUS="failed"
        fi
    fi
else
    echo "Binary not found (pass --binary <path> or build target/release/orchestria)." > "$DOCTOR_LOG"
fi

# 3. Automated soak / stress loop.
echo "timestamp_utc,iteration,elapsed_secs,exit_code,max_rss_kb" > "$SOAK_CSV"
SOAK_STATUS="skipped_dry_run"
ITERATIONS=0
FAILURES=0

if [[ "$DRY_RUN" == "0" ]]; then
    START_EPOCH="$(date +%s)"
    while true; do
        ITERATIONS=$((ITERATIONS + 1))
        ITER_START="$(date -u '+%Y-%m-%dT%H:%M:%SZ')"
        RC=0
        RSS_KB="0"
        if command -v /usr/bin/time >/dev/null 2>&1; then
            TIME_OUT="$(mktemp)"
            ORCHESTRIA_RT_REPORT_DIR="$OUT_DIR/rt-reports" \
                /usr/bin/time -f "%M" -o "$TIME_OUT" \
                cargo test --release --locked --test realtime_callback -- --nocapture \
                > "$OUT_DIR/soak_iter_${ITERATIONS}.log" 2>&1 || RC=$?
            RSS_KB="$(cat "$TIME_OUT" 2>/dev/null | tr -d '[:space:]' || echo 0)"
            rm -f "$TIME_OUT"
        else
            ORCHESTRIA_RT_REPORT_DIR="$OUT_DIR/rt-reports" \
                cargo test --release --locked --test realtime_callback -- --nocapture \
                > "$OUT_DIR/soak_iter_${ITERATIONS}.log" 2>&1 || RC=$?
        fi
        NOW_EPOCH="$(date +%s)"
        ELAPSED=$((NOW_EPOCH - START_EPOCH))
        echo "${ITER_START},${ITERATIONS},${ELAPSED},${RC},${RSS_KB}" >> "$SOAK_CSV"
        if [[ "$RC" -ne 0 ]]; then
            FAILURES=$((FAILURES + 1))
        fi
        if [[ "$TARGET_SECS" -eq 0 || "$ELAPSED" -ge "$TARGET_SECS" ]]; then
            break
        fi
        # Also exercise randomized queue/drift/malformed stress between RT callback passes.
        ORCHESTRIA_STRESS_SEED="random" \
        ORCHESTRIA_STRESS_FRAMES="2400000" \
        ORCHESTRIA_STRESS_REPORT_DIR="$OUT_DIR/stress-reports" \
            cargo test --locked --test nightly_stress -- --test-threads=1 \
            >> "$OUT_DIR/soak_iter_${ITERATIONS}.log" 2>&1 || FAILURES=$((FAILURES + 1))
        NOW_EPOCH="$(date +%s)"
        ELAPSED=$((NOW_EPOCH - START_EPOCH))
        if [[ "$ELAPSED" -ge "$TARGET_SECS" ]]; then
            break
        fi
    done

    if [[ "$FAILURES" -eq 0 ]]; then
        SOAK_STATUS="passed"
    else
        SOAK_STATUS="failed"
    fi
fi

# 4. Write structured Markdown + JSON report keeping manual hardware items explicitly pending.
cat <<EOF > "$REPORT_MD"
# Orchestria Hardware Qualification Report (\`${MODE}\`)

- **Timestamp (UTC):** \`${TIMESTAMP}\`
- **OS / Arch:** \`${OS_NAME}\` / \`${ARCH_NAME}\`
- **Toolchain:** \`${RUSTC_VER}\`
- **Binary:** \`${BINARY:-unavailable}\` (\`${BIN_VERSION}\`)
- **Automated Status:** binary=\`${BIN_STATUS}\`, doctor=\`${DOCTOR_STATUS}\`, soak=\`${SOAK_STATUS}\` (iterations=\`${ITERATIONS}\`, failures=\`${FAILURES}\`)

## Automated Checks

| Check | Status | Evidence |
|---|---|---|
| Audio stack inventory | \`passed\` | \`$(basename "$AUDIO_INV")\` |
| Binary \`--version\` | \`${BIN_STATUS}\` | \`${BIN_VERSION}\` |
| \`orchestria doctor --brief\` | \`${DOCTOR_STATUS}\` | \`$(basename "$DOCTOR_LOG")\` |
| Release RT callback + soak (\`${MODE}\`) | \`${SOAK_STATUS}\` | \`$(basename "$SOAK_CSV")\` |

## Physical / Manual Hardware Checklist (Must Be Verified on Real Devices)

| Scenario | Status | Notes |
|---|---|---|
| Built-in output routing & audible playback | \`pending_manual\` | Verify clean output and EQ toggle |
| USB DAC plug / unplug recovery | \`pending_manual\` | Confirm zero stranded virtual routing |
| Bluetooth connect / disconnect / latency preset | \`pending_manual\` | Record physical latency & underruns |
| System sleep / wake recovery | \`pending_manual\` | Confirm playback & capture recover |
| Capture loss & restart recovery | \`pending_manual\` | Confirm graceful fallback & error message |
| Clean quit route restoration | \`pending_manual\` | Confirm OS default output returns to physical device |
| Virtual sink / driver check (HAL / VB-Cable / PipeWire / PulseAudio) | \`pending_manual\` | Confirm zero silent-output states |
EOF

PY="$(command -v python3 || command -v python || true)"
if [[ -n "$PY" ]]; then
    "$PY" - "$REPORT_JSON" "$TIMESTAMP" "$MODE" "$OS_NAME" "$ARCH_NAME" "$RUSTC_VER" "${BINARY:-}" "$BIN_VERSION" "$BIN_STATUS" "$DOCTOR_STATUS" "$SOAK_STATUS" "$ITERATIONS" "$FAILURES" <<'PY'
import json, sys
(
    out_path, ts, mode, os_name, arch, rustc_ver,
    binary, bin_ver, bin_status, doctor_status, soak_status,
    iterations, failures
) = sys.argv[1:14]
payload = {
    "timestamp_utc": ts,
    "mode": mode,
    "os": os_name,
    "arch": arch,
    "rustc": rustc_ver,
    "binary": binary or None,
    "binary_version": bin_ver,
    "automated": {
        "audio_inventory": "passed",
        "binary_version": bin_status,
        "doctor_brief": doctor_status,
        "soak": soak_status,
        "iterations": int(iterations),
        "failures": int(failures),
    },
    "manual_hardware_checks": {
        "builtin_output": "pending_manual",
        "usb_unplug_recovery": "pending_manual",
        "bluetooth_disconnect_recovery": "pending_manual",
        "sleep_wake_recovery": "pending_manual",
        "capture_loss_recovery": "pending_manual",
        "clean_quit_route_restore": "pending_manual",
        "virtual_sink_driver": "pending_manual",
    },
}
with open(out_path, "w", encoding="utf-8") as fh:
    json.dump(payload, fh, indent=2)
PY
fi

echo "[HW QUALIFY] Wrote $REPORT_MD and $REPORT_JSON"
if [[ "$SOAK_STATUS" == "failed" || "$BIN_STATUS" == "failed" ]]; then
    exit 1
fi
