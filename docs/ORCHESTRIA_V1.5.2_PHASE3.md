# Orchestria v1.5.2 — Phase 3 · Rate transitions off the audio heap

**28 December 2026** · [Implementation plan](ORCHESTRIA_V1.5.2_IMPLEMENTATION_PLAN.md) · [Phase 1 baseline](ORCHESTRIA_V1.5.2_BASELINE.md) · [Phase 2](ORCHESTRIA_V1.5.2_PHASE2.md)

The local A2 change moved all polyphase anti-alias filter bank preparation, validation, and destruction onto a dedicated off-thread control worker. Every rate transition, mode change, rapid reversal, worker shutdown, and reset now runs with zero callback heap allocations, reallocations, or frees.

## Transition results

Each row runs inside the thread-local counting allocator guard in [realtime_callback.rs](../tests/realtime_callback.rs) with a 256-frame output block at 48 kHz (5,333 µs period). Every step waits for the worker to publish the requested configuration, executes up to six guarded reads until the new generation is adopted, and checks retired memory after draining. All 49 transitions (including 20 repeated `1× ↔ 2×` cycles, `44.1 ↔ 48 kHz`, and mode switches) recorded `0 / 0 / 0` allocations, frees, and reallocations (`0` bytes allocated, `0` bytes freed).

| Step | Ratio | Mode | Applied gen | Live banks | Live bank bytes | Max guarded read (µs) |
|---:|---:|:---|---:|---:|---:|---:|
| 0 | 1.00000 | AudiophileSinc | 2 | 0 | 0 | 4 |
| 1 | 2.00000 | AudiophileSinc | 4 | 1 | 525,312 | 84 |
| 2 | 2.00000 | FastHermite | 6 | 1 | 525,312 | 170 |
| 3 | 1.00000 | FastHermite | 8 | 0 | 0 | 6 |
| 4 | 1.00000 | AudiophileSinc | 10 | 0 | 0 | 11 |
| 5 | 0.91875 | AudiophileSinc | 12 | 0 | 0 | 11 |
| 6 | 1.08844 | AudiophileSinc | 14 | 1 | 287,280 | 140 |
| 7 | 1.08844 | FastHermite | 16 | 1 | 287,280 | 139 |
| 8 | 0.91875 | FastHermite | 18 | 0 | 0 | 10 |

Compared with the baseline `1× → 2×` switch (525,312 bytes allocated in the callback, 12,921 µs) and `2× → 1×` switch (525,312 bytes freed in the callback), the callback now transfers a single `Box<ResamplerConfig>` pointer across preallocated rings (`RESAMPLER_QUEUE_CAP = 4`). Returning to `1×` or `44.1 → 48 kHz` frees the filter bank on the control worker and returns live bank memory to `0` bytes.

After the 49-step matrix and a 40-reversal coalescing burst:
- Peak live bank bytes: `525,312` bytes.
- Final teardown accounting after worker shutdown and dropping `ServoReader`: `configs_built = 51`, `configs_destroyed = 51`, `banks_live = 0`, `bank_bytes_live = 0`.
- `96 → 48 kHz` spectrum after async adoption: `30 kHz → 18 kHz` alias rejection `120.44 dB` (requirement `>= 90 dB`), `1 kHz` control tone `-7.959 dBFS` (expected amplitude `0.4`).

## Design summary

### Traced ratio, mode, and reset paths
- `ServoControl::set_nominal_ratio`: `src/dsp/shm_capture.rs`, `src/dsp/streamer/platform/linux.rs`, `src/dsp/streamer/callback.rs` (`build_input_stream_internal`, outside the callback), `src/dsp/servo.rs`.
- `ServoControl::set_resampling_mode`: `src/dsp/streamer/health.rs` (`set_sync_mode`, `set_game_mode`).
- `ServoReader::set_nominal_ratio` / `set_resampling_mode`: setup/test callers only (`src/dsp/streamer/mod.rs`, `tests/realtime_callback.rs`, `tests/nightly_stress.rs`, `src/dsp/servo.rs`, `src/dsp/streamer/tests.rs`). Never invoked inside the output callback.
- Reset paths: `ServoControl::request_reset`, `ServoReader::reset`, and `AudioStreamer` teardown/rebuild (which drops the old `ServoReader` and shuts down the old worker cleanly).

### Worker handoff and failure handling
- [resampler.rs](../src/dsp/resampler.rs) adds `AntiAliasSincBank::try_new(ratio)` and `table_bytes()`. It rejects non-finite ratios, ratios outside `[0.1, 8.0]`, invalid tap counts, non-finite weights, and phase rows failing unity DC normalization.
- [servo.rs](../src/dsp/servo.rs) defines an immutable `ResamplerConfig` (`generation`, `nominal_ratio`, `mode`, `aa_bank`, `bank_bytes`) transferred with unique ownership (`Box`) over two bounded, preallocated `rtrb` SPSC rings (`ready` and `retire`, capacity `4` each).
- The control worker (`orchestria-resampler-ctrl`) coalesces superseded requests before and after building, holds at most one `pending_ready` slot if `ready` is full (dropping superseded configs off-thread), drains `retire` to destroy retired banks including the last reference returned on `ServoReader::drop`, and sleeps on a `Condvar` when idle.
- `ServoReader::read()` reserves retirement space (`!retire_tx.is_abandoned() && retire_tx.slots() > 0`) before popping at most one configuration at each block boundary. Old configs are pushed straight back to `retire_tx`, never dropped on the callback thread.
- If preparation stalls or retirement is full while the incoming format still matches (`|source_ratio - active_ratio| <= 0.005`), the reader retains the active pair and keeps playing uninterrupted. If the source format has already changed, the reader fades clicklessly to silence without counting an underrun and preserves unread input until the matching bank arrives, then re-primes cleanly.
- Preparation errors and post-shutdown requests are surfaced off-thread via `ServoControl::resampler_error()` / `take_resampler_error()` and forwarded to `pending_health_notice` in [health.rs](../src/dsp/streamer/health.rs).

### White-box fault-injection tests
In [servo.rs](../src/dsp/servo.rs):
- `a2_coalesces_superseded_requests_while_worker_is_gated` — blocks the worker on gen 1 during 21 rapid reversals, confirms coalescing and that the newest ratio wins.
- `a2_stall_retains_same_format_and_fades_on_format_change` — gates the worker during a mode-only change (retains valid audio) and during `1× → 2×` (fades to silence with 0 underruns, then re-primes cleanly on release).
- `a2_full_ready_and_retire_queues_stay_bounded_and_recover` — fills `ready` while reader is idle and fills `retire` while worker is paused before draining; verifies bounded queues, no swap/drop when `retire` is full, and full drain to `banks_live == 0` on resume.
- `a2_invalid_ratios_shutdown_and_last_bank_destruction` — rejects `NaN`, `∞`, `0.0`, `-1.0`, `9.0` off-thread without disturbing playback, verifies dropping `ServoReader` returns the last 2× bank to the worker (`configs_built == configs_destroyed`, `banks_live == 0`), and verifies explicit worker shutdown surfaces errors on later requests.

## Verification

All checks ran on Linux ARM64 with Rust 1.100.0 after integrating A2. The release `realtime_callback` timing run ran isolated with load averages `2.39, 1.58, 1.66` at start and `2.14, 1.58, 1.65` at completion.

| Preset | Block (f) | Effective | Depletion calls | Events | p99.9 (µs) | Max (µs) | Allocs/Frees/Reallocs |
|---:|---:|---:|:---|---:|---:|---:|:---|
| 01 | 64 | 512 | 2007, 6007 | 2 | 48.0 | 61.8 | 0/0/0 |
| 01 | 128 | 512 | 2003, 6002 | 2 | 54.0 | 64.2 | 0/0/0 |
| 01 | 256 | 512 | 2000, 6000 | 2 | 76.0 | 84.4 | 0/0/0 |
| 01 | 512 | 533 | 2000, 6000 | 2 | 128.0 | 142.5 | 0/0/0 |
| 22 | 64 | 512 | 2007, 6007 | 2 | 46.0 | 49.5 | 0/0/0 |
| 22 | 128 | 512 | 2003, 6002 | 2 | 60.0 | 75.0 | 0/0/0 |
| 22 | 256 | 512 | 2000, 6000 | 2 | 96.0 | 114.8 | 0/0/0 |
| 22 | 512 | 533 | 2000, 6000 | 2 | 158.0 | 291.6 | 0/0/0 |

- Release `realtime_callback`: 8 passed, 0 failed (A1 rerun, A2 transitions/spectrum/lifecycle, 80,000-callback benchmark, overflow UI, stale diagnostics, IPC failure). All p99.9 values remained below half a block budget with zero missed deadlines and zero dropped frames.
- Release `nightly_stress`: 4 passed, 0 failed.
- `audio_accuracy`: passed (`test_phase2_audio_accuracy_conformance_and_report`).
- Full debug suite (`ORCHESTRIA_REQUIRE_FFMPEG=1`): 533 passed, 0 failed, 5 ignored (2 live-provider checks and the 3 remaining Phase 1 probes for B1, B2, and B3).
- Architecture checks, formatting on changed files, strict Clippy, and the 147-warning Clippy baseline all passed.

### Reproduce

```bash
bash scripts/check_architecture.sh
rustfmt --edition 2021 --check src/dsp/resampler.rs src/dsp/servo.rs src/dsp/streamer/health.rs tests/realtime_callback.rs
cargo clippy --locked --all-targets -- -A clippy::all -D clippy::correctness -D clippy::suspicious -D unused_variables -D unused_imports -D dead_code
bash scripts/check_clippy_baseline.sh
cargo test --locked --test audio_accuracy -- --test-threads=1
ORCHESTRIA_RT_REPORT_DIR=target/phase3-rt cargo test --release --locked --test realtime_callback -- --test-threads=1 --nocapture
cargo test --release --locked --test nightly_stress -- --test-threads=1
ORCHESTRIA_REQUIRE_FFMPEG=1 cargo test --locked -- --test-threads=1
```

Phase 4 covers A3 (`LockFreeSnapshot` writer safety).
