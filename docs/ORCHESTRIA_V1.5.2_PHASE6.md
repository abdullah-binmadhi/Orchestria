# Orchestria v1.5.2 — Phase 6 · Bounded background decoding and cache protection

**28 December 2026** · [Implementation plan](ORCHESTRIA_V1.5.2_IMPLEMENTATION_PLAN.md) · [Phase 1 baseline](ORCHESTRIA_V1.5.2_BASELINE.md) · [Phase 2](ORCHESTRIA_V1.5.2_PHASE2.md) · [Phase 3](ORCHESTRIA_V1.5.2_PHASE3.md) · [Phase 4](ORCHESTRIA_V1.5.2_PHASE4.md) · [Phase 5](ORCHESTRIA_V1.5.2_PHASE5.md)

The local B3 changes move both the cache-hit and resolved-play branches of `StreamingHubState` onto one bounded asynchronous decode path, keep media probing, child-process cancellation, and reaping off the UI thread, and restrict cache deletion strictly to confirmed application-owned cache files for the active session.

## Design summary

### Unified async playback path and streaming decoder parity
- [worker.rs](../src/ui/streaming_hub/worker.rs) routes both known-path (cache-hit) requests in `play_track_at_index()` and newly resolved play events in `poll_stream_worker()` through `start_async_playback(AsyncPlayRequest)`, calling `TrackPlayer::start_streaming_session(..., PlaybackOwner::StreamingHub, entry_id, queue_gen)`.
- Neither `play_track_at_index()`, `prefetch_next_track()`, nor `poll_stream_worker()` calls `probe_media()`, `find_cached_audio_file()`, or `load_file_for_session()` on the UI thread.
- Evaluated and fixed three streaming-decoder parity issues in [player.rs](../src/dsp/player.rs):
  1. **Short-track EOF ordering:** `stream_with_symphonia()` and `stream_with_ffmpeg()` now call `mark_eof()` *before* `on_ready(&info)` at end-of-stream so tracks shorter than `STREAM_PREFILL_WATERMARK` (2,048 frames, such as the 131-frame B2 fixture) drain exact samples and signal EOF instead of emitting a silent buffering block.
  2. **Duration parity:** `execute_decode_request()` updates `track_info.duration_secs` and `stream_ring.total_frames_hint` at EOF even after early readiness fired (when `start_secs <= 0.05`).
  3. **Track-change duration reset:** `start_streaming_session()` resets `total_frames_hint` to `0` when `path` differs from the previous `streaming_path` (preserving it across seeks and rate switches of the same file).
- Also fixed a test-gate mutex lifetime bug in `execute_decode_request()` and `load_file_for_session()`: `.lock().unwrap().take()` now drops its `MutexGuard` before waiting on `DecodeGate`, so worker slot #2 can proceed while worker slot #1 is held behind a barrier.
- Verified seek (`seek_to_secs`), single-track repeat (`LoopMode::Single` via `restart()` tracking `active_playback_gen`), duration (`progress()`), and DSP processing (`AudioPipeline::process`) on a 96 kHz stereo FLAC.

### Bounded workers, buffered audio, and off-UI child reaping
- [player.rs](../src/dsp/player.rs) caps concurrent streaming decode threads at `MAX_DECODE_WORKERS = 2` (coalescing superseded requests into a single `pending` slot) and keeps buffered PCM inside the single `STREAM_RING_CAPACITY = 131,072`-frame ring (1 MiB).
- `TrackPlayer` registers active `ffmpeg` child handles keyed by decode generation (re-checking cancellation after registration to close the TOCTOU window). `advance_session_locked()` extracts stale children and forwards them to a lazy single-thread `orchestria-proc-reaper` worker that calls `kill()` and `wait()`, closing the write end of stdout to unblock stalled reads without running `kill()` or `wait()` on the UI thread. `stream_with_ffmpeg()` explicitly drops `stdout` before exit/reap, and `Drop for TrackPlayer` advances generation and forwards remaining children to the reaper.
- [mod.rs](../src/ui/streaming_hub/mod.rs) and [worker.rs](../src/ui/streaming_hub/worker.rs) cap play-resolve/cache-lookup workers at `MAX_RESOLVE_WORKERS = 2` (with coalesced `pending_play_resolve`, also reused by `select_alternate_match()`) and prefetch workers at `MAX_PREFETCH_WORKERS = 1`. Worker slots are released via a `Drop` guard (`WorkerSlotGuard`).
- [input.rs](../src/ui/streaming_hub/input.rs) and `merge_items_into_queue()` clear `active_playback_*` tracking when deleting the active track or clearing/replacing the queue.

### Loading state, prefetch policy, and error/cache safety
- `StreamQueueItem::status` stays `StreamItemStatus::Resolving` until `poll_stream_worker()` accepts a matching `AsyncLoadResult` (`PlaybackOwner::StreamingHub`, `queue_generation`, `active_playback_gen`, `active_playback_entry_id`, `currently_playing_idx`, and `player.current_generation()`).
- Only accepted `Ok` results with `autoplay == true` mark the item `Playing` and trigger `prefetch_next_track()`. Prefetch performs cache lookup off-thread and never initiates playback.
- [player.rs](../src/dsp/player.rs) classifies load failures via `PlaybackErrorKind` (`Cancelled`, `MissingFile`, `CorruptCache`, `MissingDecoder`, `DecoderFailed`), re-exported from [dsp/mod.rs](../src/dsp/mod.rs). Superseded/cancelled operations emit no error event. `ErrorKind::NotFound` when spawning `ffmpeg` maps to `MissingDecoder`.
- [stream_resolver.rs](../src/harvest/stream_resolver.rs) adds `is_app_owned_cache_file_in()` and `is_app_owned_cache_file()`, requiring a regular non-symlink `orchestria_stream_*` file whose canonical path resides strictly inside the app cache root. `poll_stream_worker()` deletes a file only on `DecoderFailed` / `CorruptCache` when both `active_playback_path` matches and `is_app_owned_cache_file()` returns `true`, preserving user files, symlinks, missing-decoder cache entries, and newer cache entries on stale errors.

## B3 test results

`phase1_b3_decode_thread` in [phase1_baseline.rs](../src/ui/phase1_baseline.rs) is now required (no longer `#[ignore]`), alongside two new regression tests:

| Test | Key result |
|---|---|
| `phase1_b3_decode_thread` | Both `cached` (`ui_tick_us=20`) and `resolved` (`ui_tick_us=19`) decoded off the UI thread (`on_ui_thread=false`). Input (`Down`), redraw (`TestBackend` 120×36), `cancel_decode()`, and selecting Track B all succeeded *before* releasing Track A's barrier. After release: `workers_after=0`, `buffered=12000`, Track B remained active and playing. |
| `b3_large_96khz_flac_truncated_corrupt_and_missing_decoder` | 5 s 96 kHz stereo FLAC (480,000 frames > `STREAM_RING_CAPACITY`): `max_ui_tick_us=136`, `max_buffered_frames=2048` (ring cap `131072`), `max_workers=2`, `final_workers=0`, `peak_rss_kb=32272`. Verified duration (~5.0 s), DSP passthrough, seek to 2.0 s, restart, cancel/clear return to `0` workers and `0` buffered frames. Verified truncated user file (even with `orchestria_stream_` prefix) preserved as `Decoder error`, corrupt app cache file removed as `Corrupt cache removed`, stale error leaves fresh cache intact, missing file reported as `Missing file`, and missing `ffmpeg` reports `Missing decoder` while preserving the cached `.opus` file. |
| `b3_hung_ffmpeg_reaped_off_ui_and_prefetch_policy` | Verified prefetch does not fire while Track A is `Resolving` and never starts playback when Track B's prefetch arrives. Verified a hung `ffmpeg` child (`sleep 60`) cancels without blocking (`cancel_ms=0`) and is killed/reaped off the UI loop (`active_ffmpeg_children() == 0`, `active_decode_workers() == 0`). |

## Verification

All checks ran on Linux ARM64 with Rust 1.100.0 after completing Phase 6. Because `src/dsp/player.rs` changed, the release `realtime_callback` suite ran isolated (load average `1.84, 1.72, 1.68` at start, `1.77, 1.70, 1.67` at completion; report in `target/phase6-rt/realtime_callback_report.md`).

| Preset | Block (f) | Budget (µs) | p99.9 (µs) | Max (µs) | Misses | Allocs/Frees/Reallocs | Underruns |
|---:|---:|---:|---:|---:|---:|:---|---:|
| 01 | 64 | 1,333.3 | 42.0 | 45.5 | 0 | 0/0/0 | 2 |
| 01 | 128 | 2,666.7 | 52.0 | 57.5 | 0 | 0/0/0 | 2 |
| 01 | 256 | 5,333.3 | 74.0 | 83.3 | 0 | 0/0/0 | 2 |
| 01 | 512 | 10,666.7 | 114.0 | 142.0 | 0 | 0/0/0 | 2 |
| 22 | 64 | 1,333.3 | 38.0 | 54.0 | 0 | 0/0/0 | 2 |
| 22 | 128 | 2,666.7 | 54.0 | 55.8 | 0 | 0/0/0 | 2 |
| 22 | 256 | 5,333.3 | 82.0 | 100.5 | 0 | 0/0/0 | 2 |
| 22 | 512 | 10,666.7 | 148.0 | 152.9 | 0 | 0/0/0 | 2 |

- Isolated release `realtime_callback`: 8 passed, 0 failed in 6.30s (`0/0/0` heap ops, `0` missed deadlines, exact `2` deliberate starvation underruns per cell, highest p99.9 `148.0 µs`, max `152.9 µs`).
- Release `nightly_stress`: 4 passed, 0 failed in 0.55s.
- Full debug suite (`ORCHESTRIA_REQUIRE_FFMPEG=1`): **546 passed, 0 failed, 2 ignored** (`lib`: 518/2, `main`: 5, `architecture_boundaries`: 2, `audio_accuracy`: 1, `nightly_stress`: 4, `realtime_callback`: 8, `release_qualification`: 4, `spectral_validation`: 1, `doc-tests`: 3 compile-fail). Only the 2 live-provider checks remain ignored; zero Phase 1 probes remain ignored.
- Formatting (`rustfmt --edition 2021 --check --config skip_children=true` on touched files), `scripts/check_architecture.sh`, strict Clippy, and `scripts/check_clippy_baseline.sh` (**146/147**, reduced by 1) all passed. Note: `src/harvest/stream_resolver.rs` retains two pre-existing unrelated formatting diffs on lines 873 and 1778 untouched by Phase 6.

### Reproduce

```bash
rustfmt --edition 2021 --check --config skip_children=true src/dsp/player.rs src/dsp/mod.rs src/ui/streaming_hub/mod.rs src/ui/streaming_hub/worker.rs src/ui/streaming_hub/input.rs src/ui/phase1_baseline.rs
bash scripts/check_architecture.sh
cargo clippy --locked --all-targets -- -A clippy::all -D clippy::correctness -D clippy::suspicious -D unused_variables -D unused_imports -D dead_code
bash scripts/check_clippy_baseline.sh
ORCHESTRIA_REQUIRE_FFMPEG=1 cargo test --locked --lib -- --test-threads=1 --nocapture phase1_b b1_ b2_ b3_ dsp::player ui::streaming_hub
ORCHESTRIA_REQUIRE_FFMPEG=1 cargo test --locked -- --test-threads=1
ORCHESTRIA_RT_REPORT_DIR=target/phase6-rt cargo test --release --locked --test realtime_callback -- --test-threads=1 --nocapture
cargo test --release --locked --test nightly_stress -- --test-threads=1
```

Phase 7 covers integrated qualification, CI updates, coverage comparison, physical hardware records, and release preparation.
