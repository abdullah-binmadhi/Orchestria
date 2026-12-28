# Orchestria v1.5.2 — Phase 7 Qualification & Code Audit

**28 December 2026** · [Implementation plan](ORCHESTRIA_V1.5.2_IMPLEMENTATION_PLAN.md) · [Qualification matrix](QUALIFICATION_MATRIX.md) · Base: `1dae311` (`v1.5.1`, working tree `1dae311+dirty`)

Phase 7 hardens automated qualification and CI/nightly gates, audits the full v1.5.2 change set (Phases 1–6), fixes every High and key Medium concurrency finding uncovered by the audit, and records exact candidate verification results. Per user request, the **2-hour and 8-hour physical device sessions were skipped** in this pass and remain explicitly marked **Pending** below.

## 1. CI, Nightly & Qualification Harness Changes

- **[`tests/realtime_callback.rs`](../tests/realtime_callback.rs):** Retained `commit_sha`, `host_load_before`, `host_load_after` (Linux `/proc/loadavg`, `"unavailable"` otherwise), `effective_target_frames`, `accepted_frames`, `dropped_frames`, `injection_ranges`, `depletion_calls` (asserted non-null for both windows), and `refill_calls` in both Markdown and JSON reports (`realtime_callback_report.{md,json}`). Used `.expect(...)` so report write failures fail loudly.
- **[`tests/nightly_stress.rs`](../tests/nightly_stress.rs):** Added zero-alloc `EventTrace` tracking on `SeedGuard` so panics record `FIRST_DIVERGENT_EVENT` alongside `ORCHESTRIA_STRESS_SEED` in `failing_seed.txt`. Made randomized transition counts configurable via `ORCHESTRIA_STRESS_QUEUE_OPS` (default `2000`) and `ORCHESTRIA_STRESS_DSP_STEPS` (default `240`).
- **[`.github/workflows/ci.yml`](../.github/workflows/ci.yml):**
  - Added `ORCHESTRIA_SPECTRAL_REPORT_DIR` and `ORCHESTRIA_COMMIT_SHA`.
  - Added Linux release-mode `realtime_callback` gate (`--test-threads=1`, `target/rt-reports-release`, host load logged).
  - Added cross-OS Python verification gate that fails if any of 24 required A1–A3 / B1–B3 scenarios is missing or ignored, if required JSON reports are missing, or if any RT scenario row lacks fault-injection telemetry, has non-zero heap activity, drops frames, or deviates from the 2 expected injected underruns.
  - Added `target/rt-reports-release/`, `target/spectral-reports/`, and `target/rt_release_output.log` to uploaded artifacts (`if: always()`).
- **[`.github/workflows/nightly.yml`](../.github/workflows/nightly.yml):** Enabled `ORCHESTRIA_REQUIRE_FFMPEG=1`, extended defaults (`ORCHESTRIA_STRESS_QUEUE_OPS=10000`, `ORCHESTRIA_STRESS_DSP_STEPS=2000`, `ORCHESTRIA_STRESS_FRAMES=2400000`), added `--test-threads=1` and host load logging to release `realtime_callback`, and asserted output report files exist. Kept `live-providers` isolated.
- **[`.github/workflows/release.yml`](../.github/workflows/release.yml):** Already gates `build-release` on `uses: ./.github/workflows/ci.yml` (`needs: test`) and keeps CI report artifacts separate from release payloads. No edits required.

## 2. Code Review & Audit Findings

### Fixed in this pass

| Severity | Location | Finding | Fix & Regression Test |
|---|---|---|---|
| **High** | [`src/dsp/servo.rs`](../src/dsp/servo.rs) (`enqueue_config_request`) | Invalid ratio after a valid in-flight ratio bumped `desired_generation` and overwrote `latest_request`, discarding the valid request while leaving `nominal_ratio_bits` at the new ratio (permanent `format_mismatch` silence). | Check shutdown and validate `ratio` before touching `desired_generation`, `latest_request`, `nominal_ratio_bits`, or `resampling_mode`. Tested by `a2_invalid_ratio_does_not_clobber_inflight_valid_request`. |
| **High** | [`src/dsp/servo.rs`](../src/dsp/servo.rs) (`enqueue_config_request`) | Post-shutdown / failed-spawn requests mutated `nominal_ratio_bits` and `resampling_mode` before checking `st.shutdown \|\| !worker_running`, permanently muting audio. | Reject post-shutdown requests before mutating any ratio/mode atomics or generation counters. Tested by `a2_invalid_ratios_shutdown_and_last_bank_destruction` and `a2_invalid_ratio_does_not_clobber_inflight_valid_request`. |
| **High** | [`src/dsp/servo.rs`](../src/dsp/servo.rs) (`ready_queued` / `retire_queued`) | Incrementing queue depth counters after `rtrb::push()` allowed consumers to `fetch_sub(1)` from `0`, wrapping to `usize::MAX`. | Pre-increment with `AcqRel` before `push()` and decrement with `Release` only on `Err(PushError::Full(_))` at every ready/retire push site. |
| **High** | [`src/ui/streaming_hub/worker.rs`](../src/ui/streaming_hub/worker.rs) & [`mod.rs`](../src/ui/streaming_hub/mod.rs) (`spawn_play_resolve`) | Separate `AtomicUsize` worker counter + `Mutex<Option<PendingResolveRequest>>` allowed a lost-wakeup window between `pending.take() == None` and `WorkerSlotGuard::drop`, stranding a queued play request in `Resolving`. | Unified into a single `Mutex<ResolvePoolState { active_workers, pending }>` mirroring `TrackPlayer::decode_pool`. |
| **Medium–High** | [`src/dsp/player.rs`](../src/dsp/player.rs) (`read_frames` / `mark_eof`) | Checking `decode_generation` separately from `is_playing.store(false)` let a preempted old-generation callback pause or finish a newly restarted session (`G+1`). In-memory `position.store` was also unguarded. | Replaced `is_playing: Arc<AtomicBool>` with packed `session_play_state: Arc<AtomicU64>` (`(gen << 1) \| playing_bit`); `mark_eof()` uses atomic `compare_exchange` for `session.generation`. Guarded in-memory `position.store` with `decode_generation == session.generation`. Tested by `b2_stale_play_state_cas_cannot_pause_restarted_session`. |
| **Medium** | [`src/dsp/servo.rs`](../src/dsp/servo.rs) (`resampler_worker_loop` / `ServoReader::drop`) | Shutdown drain and `worker_running = false` were unsynchronized with `ServoReader::drop`, allowing final retired configs to be pushed into an exiting worker (accounting leak). | Synchronized both shutdown completion and `ServoReader::drop` enqueueing under `worker_state` (neither runs on the RT callback path). |
| **Medium** | [`src/dsp/servo.rs`](../src/dsp/servo.rs) (`set_nominal_ratio` / `set_resampling_mode`) | Complementary atomic read outside `worker_state.lock()` allowed concurrent callers to clobber each other's update. | Passed `Option<f64>` / `Option<ResamplingMode>` and read unchanged fields under `worker_state.lock()`. |
| **Medium** | [`src/dsp/streamer/health.rs`](../src/dsp/streamer/health.rs) (`buffer_targets_ms`) | Divided `minimum_frames` (computed from applied ratio) by requested `ctrl.nominal_ratio()`, skewing reported latency ms during in-flight format changes. | Switched denominator to `ctrl.applied_nominal_ratio()`. |
| **Medium** | [`src/dsp/streamer/health.rs`](../src/dsp/streamer/health.rs) (`poll_health`) | Unconditional assignment to `pending_health_notice` could overwrite an earlier unconsumed notice (IPC failure or simultaneous resampler error + auto-cushion bump). | Added `push_health_notice()` to preserve/concatenate unconsumed notices with `" \| "`. |
| **Low** | [`src/dsp/player.rs`](../src/dsp/player.rs) (`reap_stale_children`) | If spawning `orchestria-proc-reaper` failed or `sender.send` returned `Err`, extracted `Child` handles were dropped without `kill()`/`wait()`. | Added fallback inline `kill()` + `wait()` on spawn/send failure. |

### Fixed in Round-2 Adversarial Audit

| Severity | Location | Finding | Fix & Regression Test |
|---|---|---|---|
| **Critical** | [`src/ui/phase1_baseline.rs`](../src/ui/phase1_baseline.rs) (`b3_large_96khz_flac_truncated_corrupt_and_missing_decoder`) | Unconditionally invoked `ffmpeg`, blocking cross-OS CI & `build-release` on `macos-latest` / `windows-latest` where `ffmpeg` is not installed. | Enforce `ffmpeg` when `ORCHESTRIA_REQUIRE_FFMPEG=1` (Linux CI) and fall back to a generated 5s 96 kHz stereo WAV (`480,000` frames > `STREAM_RING_CAPACITY`) when `ffmpeg` is absent. |
| **Critical** | [`src/dsp/servo.rs`](../src/dsp/servo.rs) (`resampler_worker_loop`, `ServoReader::drop`) | Worker held strong `Arc<ServoShared>` across `worker_cvar.wait(st)` while ignoring `st.reader_dropped`, leaking OS thread + `ServoShared` whenever `ServoReader` dropped before `ServoWriter`/`ServoControl`. | Treat `st.shutdown \|\| st.reader_dropped` as terminal exit (draining `retire_rx`, clearing `worker_running`, releasing `Arc<ServoShared>`), wake worker unconditionally in `ServoReader::drop`, and call `shutdown_resampler_worker()` in `AudioStreamer::stop_internal()`. Tested by `a2_reader_drop_exits_worker_without_leaking_arc_or_thread`. |
| **Critical** | [`src/dsp/player.rs`](../src/dsp/player.rs) (`seek_by`, `seek_to_secs`, `seek_to_frame`, `load_test_samples`) | In-memory seeks called `advance_session_locked()` (clearing `session_play_state` to `0`) without restoring active playing state, silencing playback and desyncing `desired_playing` (requiring two Space presses to resume). | Capture `was_playing` before `advance_session_locked()`, restore `session_play_state` after updating `position`, and pass `Some(false)` in `load_test_samples`. Tested by `b2_in_memory_seek_preserves_playing_and_post_eof_toggle_resumes`. |
| **Critical (Pre-existing)** | [`src/dsp/player.rs`](../src/dsp/player.rs) (`LockFreePcmBank`) | Pin/publish/reclaim used `Release`/`Acquire` instead of `SeqCst`, permitting StoreLoad reordering UAF on weak and TSO CPUs (same class fixed in A3). | Upgraded `active_slot` and `readers[s]` pin/publish/reclaim operations to `Ordering::SeqCst`. |
| **High** | [`src/dsp/servo.rs`](../src/dsp/servo.rs) (`enqueue_config_request`, `resampler_worker_loop`) | Requests accepted after `reader_dropped` or racing with `ServoReader::drop` pushed configs into abandoned `ready_tx`, stranding banks and causing a 2ms poll spin. | Reject requests when `st.reader_dropped` and hold `worker_state` across checking `shutdown \|\| reader_dropped \|\| superseded` and `ready_tx.push()`. Tested by `a2_reader_drop_exits_worker_without_leaking_arc_or_thread`. |
| **High** | [`src/dsp/servo.rs`](../src/dsp/servo.rs) (`drain_retired_configs`, `destroy_resampler_config`, `wait_for_retirement_drain`) | `retire_queued` decremented before `destroy_resampler_config()` freed the bank, letting `wait_for_retirement_drain()` return early; `configs_destroyed` lacked `Release` ordering. | Destroy config before `retire_queued.fetch_sub(1, Release)`, increment `configs_destroyed` with `Release`, and require `in_flight == 0` once `reader_dropped == true`. |
| **High** | [`src/dsp/player.rs`](../src/dsp/player.rs) (`toggle`, `seek_to_secs`, `set_target_sample_rate`, `consume_completion_internal`) | Natural RT EOF cleared `session_play_state` while leaving `state.desired_playing == true`, breaking first-press `toggle()` resume and auto-starting playback on streaming seek/rate-switch. | Derive live playing state from `session_play_state` when `!is_loading`, clear `desired_playing` on completion consumption, and clear completion flags when `toggle()` resumes. Tested by `b2_in_memory_seek_preserves_playing_and_post_eof_toggle_resumes`. |
| **High** | [`src/dsp/player.rs`](../src/dsp/player.rs) (`stop`, `play`, `toggle`) & [`src/ui/streaming_hub/input.rs`](../src/ui/streaming_hub/input.rs) | Streaming `stop()` cancelled the decode worker without marking the session for reopen, leaving `Completed`/stopped streaming tracks unreplayable on Space. | Track `streaming_needs_reopen` in `SessionState`, reopen from `0.0` in `play()`/`toggle()` when stopped or EOF-drained, and treat `StreamItemStatus::Completed` as re-playable in `StreamingHubState`. |
| **High** | [`src/ui/streaming_hub/worker.rs`](../src/ui/streaming_hub/worker.rs) & [`src/dsp/player.rs`](../src/dsp/player.rs) | `resolve_pool` and `decode_pool` lacked RAII unwind guards, so worker panics could leak `active_workers` and deadlock the pool; spawn failures left `is_loading`/`Resolving` stuck. | Added `ResolvePoolGuard` / `DecodePoolGuard` `Drop` guards and full error/state cleanup on `Builder::spawn` failure. |
| **Medium** | [`src/dsp/player.rs`](../src/dsp/player.rs) (`stop`, `read_frames`) | `stop()` zeroed `position` before `advance_session_locked()`, and in-memory `read_frames()` used unguarded `position.store` + `Relaxed` `session_play_state` load. | Advance session before zeroing `position`; load `session_play_state` with `Acquire` and update in-memory `position` via `compare_exchange`. |
| **Medium** | [`src/dsp/servo.rs`](../src/dsp/servo.rs) (`ResamplerConfig`, `install_config_sync`) | Concurrent `shutdown_resampler_worker()` + adoption/sync swap could strand a retired config in abandoned `retire_tx` and skew accounting. | Synchronized `install_config_sync` retire push under `worker_state` and added disarmed-on-destroy `ResamplerConfig::drop` fallback accounting (never invoked on RT thread). |
| **Medium** | [`src/ui/streaming_hub/{worker,input}.rs`](../src/ui/streaming_hub/worker.rs) & [`src/ui/app/input_mouse.rs`](../src/ui/app/input_mouse.rs) | Streaming seeks and `set_target_sample_rate()` advanced `decode_generation` without updating `active_playback_gen`, dropping `AsyncLoadResult` and sticking `Resolving` state; `MissingFile` retained evicted cache paths; queue cancellation left stale `resolve_pool.pending`. | Added `seek_active_track_by()`, accepted active-entry current-generation results in `poll_stream_worker()`, cleared app-owned cache paths on `MissingFile`, and cleared `resolve_pool.pending` on cancel/clear/delete/replace/cached-play. |
| **Medium** | [`src/dsp/streamer/mod.rs`](../src/dsp/streamer/mod.rs) (`stop_internal`), [`.github/workflows/ci.yml`](../.github/workflows/ci.yml), [`tests/realtime_callback.rs`](../tests/realtime_callback.rs) | In-place update `exec()` could orphan live `ffmpeg` children; Windows Git Bash `command -v python3` could hit Microsoft Store stub; tight 8-iter burst adoption loop could flake if `retire_rx` wasn't drained yet. | Called `self.player.cancel_decode()` in `stop_internal()`, probed executable Python in `ci.yml`, and replaced tight burst loop with bounded 2s poll. |
| **Low** | [`src/harvest/stream_resolver.rs`](../src/harvest/stream_resolver.rs), [`src/dsp/servo.rs`](../src/dsp/servo.rs), [`src/dsp/streamer/health.rs`](../src/dsp/streamer/health.rs), [`src/ui/streaming_hub/worker.rs`](../src/ui/streaming_hub/worker.rs), [`.github/workflows/release.yml`](../.github/workflows/release.yml) | Direct-parent cache check (`parent() == Some(canon_dir)`), non-bumping `ServoReader::set_nominal_ratio` error path, deduplicated 512-byte cap in `push_health_notice()`, `LoopMode::Single` banner preservation, and synced Homebrew/Windows shortcut descriptions. | Fixed all five cleanly. |

### Verified sound (no changes required)

- **[`src/dsp/callback_metrics.rs`](../src/dsp/callback_metrics.rs) (A3):** Sole-writer `publish(&mut self)`, `!Clone`, `!Sync`, `Send`/`Sync` bounds on `SnapshotShared<T: Copy + Send>`, `SeqCst` pin/publish protocol, zero-alloc wait-free writer, `Arc` teardown, and 3 `compile_fail` doctests all verified sound.
- **[`src/dsp/resampler.rs`](../src/dsp/resampler.rs) (A2):** `try_new` validates finiteness, bounds `[0.1, 8.0]`, even taps `<= 640` (`<= SERVO_HISTORY_CAP = 1024`), normalization, and DC gain; `table_bytes()` cannot overflow.
- **[`src/dsp/servo.rs`](../src/dsp/servo.rs) (A1 & A2 RT path):** `ServoReader::read()` is zero-alloc, zero-free, zero-lock, and zero-blocking; demand/watermark/recovery/capacity math verified consistent.
- **[`src/dsp/streamer/callback.rs`](../src/dsp/streamer/callback.rs) & `mod.rs`:** `CallbackResources` returns `telemetry_tx` only when dropped before callback #0 (`!self.active`), supporting `Fixed -> Default` retry without aliasing.
- **[`src/dsp/player.rs`](../src/dsp/player.rs) (`stream_with_ffmpeg`):** `Err(_) => break` drops `stdout`, calls `take_child()`, and calls `child.wait()`, preventing leaks.

### Deferred Low / pre-existing observations (out of scope for v1.5.2)

- `src/dsp/servo.rs` (`apply_config_fields`): instant (non-stalled) format change zeroes `history` before fading out; add a fade-out ramp in follow-up work.
- `src/dsp/servo.rs` (`try_adopt_ready_config`): rapid bursts filling `ready_rx` can adopt stale intermediate configs across consecutive blocks before settling on the newest config.
- `src/dsp/servo.rs` (`trim_ring_smoothly`): pushes 16 post-trim frames into `aa_ring`, leaving older pre-trim taps in 130–640-tap downsampling filters.
- `src/dsp/servo.rs` (`set_target_frames` / `set_user_target_frames`): does not clamp requested targets above `capacity_frames()`.
- `src/dsp/streamer/health.rs` (`sync_mode_status_line`): displays `"16-Pt Sinc"` for `AudiophileSinc` even when downsampling uses `AntiAliasSincBank`.
- `src/harvest/stream_resolver.rs` (`is_app_owned_cache_file`): non-test legacy `std::env::temp_dir()` allowance would treat a user file literally named `orchestria_stream_*` directly in `/tmp` as app-owned cache (nested subdirectories are now excluded via direct-parent check).
- `src/ui/downloader/worker/events.rs`: `editor_prep_rx` completion calls `sync_editor_to_player(false)` without checking whether Library or StreamingHub took ownership while the editor load ran (pre-existing).

## 3. Integrated Verification Results (`linux/aarch64`)

Host: `Arch Linux ARM` (`aarch64`), kernel `7.3.7-1-1-ARCH`, `rustc 1.100.0`, `FFmpeg 9.1`.

| Check | Result |
|---|---|
| `rustfmt --edition 2021 --check --config skip_children=true` (all touched files) | **PASS** |
| `bash -n` on install/check scripts + isolated `scripts/install.sh --dir <tmp> --no-modify-path --yes` | **PASS (`orchestria 1.5.2`)** |
| `bash scripts/check_architecture.sh` | **PASS** |
| `cargo check --locked --all-targets` | **PASS** |
| Strict Clippy (`-A clippy::all -D correctness -D suspicious -D unused_* -D dead_code`) | **PASS** |
| `bash scripts/check_clippy_baseline.sh` | **PASS (`146 / 147`)** |
| `ORCHESTRIA_REQUIRE_FFMPEG=1 cargo test --locked -- --test-threads=1` | **PASS (`550 passed, 0 failed, 2 ignored`)** — `lib` 522/2, `main` 5, `architecture_boundaries` 2, `audio_accuracy` 1, `nightly_stress` 4, `realtime_callback` 8, `release_qualification` 4, `spectral_validation` 1, `doc-tests` 3 |
| CI scenario & RT JSON gate script | **PASS (`26/26` required scenarios, debug+release RT JSON valid)** |
| Isolated release `realtime_callback` (`target/rt-reports-release/`) | **PASS (`8/8` in `6.13s`, `0/0/0` heap ops, `0` missed deadlines)** |
| Extended release `nightly_stress` (`10,000` queue ops, `2,000` DSP steps, `2,400,000` frames) | **PASS (`4/4` in `0.99s`)** |
| `ORCHESTRIA_REQUIRE_COVERAGE=1 bash scripts/report_coverage.sh` | **UNAVAILABLE locally** (`cargo-llvm-cov` absent on `PATH`/`~/.cargo/bin`; `llvm-tools` present). Clean v1.5.1 baseline: App `62.46%`, DSP `78.91%`, Callback `44.03%`, Download worker `32.16%`. Run in CI `coverage` job to record candidate delta. |
| PyYAML parse check on `.github/workflows/*.yml` | Skipped (`PyYAML` not installed locally; validated structurally and executed on GitHub Actions). |

### Isolated Release 80,000-Callback Report (`v1.5.2`, `1dae311+dirty`)

Load: before=`1.75 1.66 1.36 2/968` → after=`1.77 1.67 1.36 3/973`. Injection windows: `[[2000, 2020], [6000, 6020]]`, refill at `[2020, 6020]`.

| Preset | Block (f) | Eff. Target (f) | Budget (µs) | p50 (µs) | p95 (µs) | p99 (µs) | p99.9 (µs) | Max (µs) | Misses | Allocs/Frees | Accepted | Dropped | Underruns | Depletion Calls | FFT Frames |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---|---:|
| 01 Audiophile Reference | 64 | 512 | 1333.3 | 10.0 | 14.0 | 16.0 | 18.0 | 26.5 | 0 | `0/0/0` | 653184 | 0 | 2 | `[2007, 6007]` | 50 |
| 01 Audiophile Reference | 128 | 512 | 2666.7 | 20.0 | 22.0 | 24.0 | 26.0 | 40.2 | 0 | `0/0/0` | 1303296 | 0 | 2 | `[2003, 6002]` | 58 |
| 01 Audiophile Reference | 256 | 512 | 5333.3 | 40.0 | 44.0 | 46.0 | 48.0 | 62.3 | 0 | `0/0/0` | 2603520 | 0 | 2 | `[2000, 6000]` | 265 |
| 01 Audiophile Reference | 512 | 533 | 10666.7 | 80.0 | 86.0 | 92.0 | 100.0 | 137.7 | 0 | `0/0/0` | 5203968 | 0 | 2 | `[2000, 6000]` | 258 |
| 22 Hip-Hop & Trap | 64 | 512 | 1333.3 | 14.0 | 14.0 | 16.0 | 18.0 | 25.8 | 0 | `0/0/0` | 653184 | 0 | 2 | `[2007, 6007]` | 33 |
| 22 Hip-Hop & Trap | 128 | 512 | 2666.7 | 26.0 | 28.0 | 30.0 | 30.0 | 46.5 | 0 | `0/0/0` | 1303296 | 0 | 2 | `[2003, 6002]` | 134 |
| 22 Hip-Hop & Trap | 256 | 512 | 5333.3 | 52.0 | 54.0 | 58.0 | 62.0 | 75.6 | 0 | `0/0/0` | 2603520 | 0 | 2 | `[2000, 6000]` | 156 |
| 22 Hip-Hop & Trap | 512 | 533 | 10666.7 | 102.0 | 108.0 | 112.0 | 120.0 | 128.4 | 0 | `0/0/0` | 5203968 | 0 | 2 | `[2000, 6000]` | 326 |

A2 check in the same release run: `49` transitions, `peak_bytes_live=525312`, `rejection_db=120.44 dB`, `ctrl_db=-7.959`, `final_built=51 == final_destroyed=51`, `0/0/0` heap ops across every transition.

### Extended Release Nightly Stress Results

- `bounded_memory_and_sustained_playback` (`seed=202195247546064617`): `2,400,064` frames (~`50.0s` @ 48 kHz), peak `(-9.1, -9.6) dBFS`, short-term `-10.0 LUFS`
- `malformed_inputs_never_panic` (`seed=202195247546064623`): passed
- `queue_reordering_and_stale_worker_races` (`seed=202195247546064622`): `10,000` randomized queue commands & out-of-order worker races, zero invariant violations
- `randomized_block_sizes_rate_switches_clock_drift_rapid_edits` (`seed=202195247546064620`): `684,197` frames across `2,000` randomized steps + `16` rate switches

## 4. Remaining Pending Items Before Tagging `v1.5.2`

- **Physical hardware qualification:** 2-hour active session, 8-hour uninterrupted session, and physical exit/relaunch route check were **skipped by user request** in this pass and remain **Pending** across all platforms (`linux/aarch64`, `linux/x86_64`, `macos/arm64`, `macos/x86_64`, `windows/x64`).
- **Coverage comparison (GitHub Actions `coverage (ubuntu-latest)`, run `52359010283`):** **PASS** — App `63.87%` (baseline `62.46%`), DSP `79.84%` (baseline `78.91%`), Audio callback `59.86%` (baseline `44.03%`), Download worker `32.77%` (baseline `32.16%`), Queue `72.18%`, Updater `58.64%`.
- **Round-3 CI & Cross-OS Audit (`v1.5.3`):**
  - Classified decode failures on Symphonia-native formats (`.wav`, `.flac`, `.mp3`, `.aiff`, `.aif`, `.caf`) as `PlaybackErrorKind::DecoderFailed` even when `ffmpeg` is absent (fixing the macOS/Windows CI failure in `b3_large_96khz_flac_truncated_corrupt_and_missing_decoder` and ensuring corrupt native cache cleanup works without `ffmpeg`, while preserving `MissingDecoder` for external formats like `.opus`).
  - Moved `self.player.cancel_decode()` from `AudioStreamer::stop_internal()` into `AudioStreamer::stop()` so `restart()` (device switches, hotplug, macOS/Windows delay-preset changes) preserves active playback, and set `streaming_needs_reopen = true` in `TrackPlayer::cancel_decode()`.
  - Eliminated a TOCTOU generation skew in `TrackPlayer::read_frames()` by deriving `play_gen` directly from the `session_play_state` atomic load.
  - Hardened Windows ZIP verification in `scripts/verify_release_manifest.sh` (probe `python -c "import zipfile"` + PowerShell fallback), pinned Windows bsdtar (`System32\tar.exe`) in `tests/release_qualification.rs`, isolated persisted test volume in `test_track_player_volume_adjustment` and `phase1_b1_superseded_results`, and bumped release metadata to `v1.5.3`.
- **Release metadata & distribution:** `Cargo.toml`/`Cargo.lock`, `Formula/orchestria.rb`, `README.md`, `scripts/install.sh`, `scripts/install.ps1`, `.github/workflows/release.yml`, and `src/harvest/updater/notes.rs` aligned to `v1.5.3` (preserving `v1.5.2`, `v1.5.1`, and older notes verbatim). Rolling 5-archive CI build, cross-OS update/rollback checks, and post-tag `SHA256SUMS`/Minisign/Homebrew tap verification run on GitHub Actions upon push/tag.
