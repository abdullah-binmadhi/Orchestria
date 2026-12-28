# Orchestria v1.5.2 — Phase 5 · Session-bound loads and single completion dispatch

**28 December 2026** · [Implementation plan](ORCHESTRIA_V1.5.2_IMPLEMENTATION_PLAN.md) · [Phase 1 baseline](ORCHESTRIA_V1.5.2_BASELINE.md) · [Phase 2](ORCHESTRIA_V1.5.2_PHASE2.md) · [Phase 3](ORCHESTRIA_V1.5.2_PHASE3.md) · [Phase 4](ORCHESTRIA_V1.5.2_PHASE4.md)

The local B1 and B2 changes bind every `TrackPlayer` load, decode worker write, metadata report, and EOF completion to an immutable `PlaybackSession`, and replace competing `consume_finished()` calls with one session-routed completion dispatcher.

## Design summary

### B1 · Session-bound validation and publication
- [player.rs](../src/dsp/player.rs) defines `PlaybackOwner` (`None`, `Library`, `Editor`, `StreamingHub`), `PlaybackSession { generation, owner, owner_entry_id, owner_context_id }`, and `TrackCompletion { session }`, re-exported from [dsp/mod.rs](../src/dsp/mod.rs).
- Reuses `decode_generation` as `PlaybackSession::generation`, linearized under `session_state: Arc<Mutex<SessionState>>` (lock ordering: always `session_state` before `async_load_results`, `track_info`, `streaming_path`, or `source_samples`; never locked on the real-time audio thread).
- Publishes `PlaybackSession` to the audio thread via Phase 4's `SnapshotWriter` / `SnapshotReader` (`active_session_rx`) so `read_frames()` remains lock-free and allocation-free.
- **Authoritative replacement:** `start_streaming_session` and `load_file_for_session` advance `state.generation` under `session_state`, publish the new session, reset `pending_completion_gen` and `has_finished`, and purge all stale entries from `async_load_results`.
- **Serialized worker writes:** Worker PCM ring pushes (`push_chunk`), `ring.clear()` before FFmpeg fallback, `ring.mark_eof()`, `track_info`, `is_loading`, `is_playing`, and error/success `AsyncLoadResult` emission all validate `state.generation == gen` under `session_state`. A superseded worker cannot write samples, metadata, loading state, or errors into a newer session.
- **Pause preservation:** `SessionState::desired_playing` records user `play()` / `pause()` / `toggle()` intent. When an async worker reaches readiness, it applies `state.desired_playing` rather than the `autoplay` flag captured at spawn time and reports that effective value in `AsyncLoadResult::autoplay`.
- **Invalidation rules:**
  - `stop()` advances generation (keeping owner metadata), clears `desired_playing`, `is_loading`, `is_playing`, `position`, `pending_completion_gen`, and queued async results.
  - `clear()` advances generation with `PlaybackOwner::None`, clears buffers, ring, metadata, and queued results.
  - `seek_by()`, `seek_to_secs()`, and `seek_to_frame()` advance generation (preserving owner and `desired_playing` in streaming mode; clearing pending completion in in-memory mode).
  - `restart()` advances generation with `desired_playing = true` (preserving owner in streaming mode).
  - `cancel_decode()` advances generation, clears `is_loading`, `desired_playing`, pending completion, and queued results.
  - Synchronous `load_file_for_session()` returns `Err("Load superseded by newer playback session")` without mutating state if superseded while decoding.
- **Bounded queues and consumption:** `async_load_results` is capped at `MAX_ASYNC_LOAD_RESULTS = 64` and pruned on every push and generation bump. [events.rs](../src/ui/downloader/worker/events.rs) calls `poll_async_load_for_owner(PlaybackOwner::Library)` at most `16` times per tick (stale entries are dropped without starving the active result). [worker.rs](../src/ui/streaming_hub/worker.rs) bounds `stream_rx` polling to `512` scanned / `64` handled events per tick and skips cache deletion on superseded errors.
- [state.rs](../src/ui/downloader/state.rs) binds Library loads to `PlaybackOwner::Library` and Editor preview loads to `PlaybackOwner::Editor`. `StreamingHubState` binds cached and resolved loads to `PlaybackOwner::StreamingHub` with `(entry_id, queue_generation)`.

### B2 · Single completion dispatch
- `TrackPlayer::read_frames()` captures `session = self.active_session_rx.load()` at entry and, on EOF, checks `decode_generation == session.generation` before marking `is_playing = false`, `has_finished = true`, and updating `pending_completion_gen` via `fetch_max(session.generation.saturating_add(1), Ordering::SeqCst)` (`0` = empty sentinel, wait-free, allocation-free).
- `consume_completion()` and `consume_completion_if_owner(expected)` validate `completed_gen == state.generation` and `state.last_completed_gen != Some(completed_gen)` under `session_state`, leaving a valid completion intact if polled by a non-owning subsystem and guaranteeing at-most-once delivery per session generation.
- [app/mod.rs](../src/ui/app/mod.rs) introduces `dispatch_playback_completion(&mut self.downloader, &mut self.streaming_hub)` as the single dispatch point. `StreamingHubState::poll_stream_worker()` no longer calls `consume_finished()`; it uses `consume_completion_if_owner(PlaybackOwner::StreamingHub)` and delegates to `handle_track_completion(completion)`, which verifies `owner == StreamingHub`, `owner_context_id == self.queue_generation`, stable `entry_id` lookup, and `currently_playing_idx == Some(curr)`.
- Updated two hub unit tests in [tests.rs](../src/ui/streaming_hub/tests.rs) (`test_autoplay_queue_advancement`, `test_loop_mode_cycling_and_single_track_rewind`) to declare `PlaybackOwner::StreamingHub` before injecting `set_finished(true)`.

## B1 and B2 test results

Both probes in [phase1_baseline.rs](../src/ui/phase1_baseline.rs) are now required (no longer `#[ignore]`), alongside two new regression suites:

| Test | Key result |
|---|---|
| `phase1_b1_superseded_results` | `case=success` and `case=error`: engine `B`, selected `Some("B.wav")`, status `"Playing: 'B'"`, `first_sample=-0.125`. |
| `phase1_b2_shared_completion` | `stream_eof=131`, `library_took_event=false`, `album_position=Some((0, 0))`, `stream_status="Looping Track:  -  [Single Repeat Active]"`. |
| `b1_ten_thousand_seeded_switches_and_stale_guards` | Seed `0xB15E_ED20_2612_2801`: `requested=10000 cancelled=2995 completed=7005 accepted=1 stale_ok=0 stale_err=0`. Also verifies stale worker ring-write rejection, pause preservation across async completion, cancel-before-publication rejection, 500-item stale flood without starvation, and final valid request metadata/album-context/PCM parity. |
| `b2_all_completion_sequences_both_poll_orders` | All 6 table sequences (library→stream→end, stream→library→delayed end, focus change, seek→cancel→replacement→old end, repeat-one/all/final/empty, stop-at-last-frame & duplicate completion) passed under both normal and reversed polling order with 3 repeated polls each. |

## Verification

All checks ran on Linux ARM64 with Rust 1.100.0 after integrating Phase 5. Because `TrackPlayer::read_frames()` changed, the release `realtime_callback` suite ran isolated (load average `2.67, 1.95, 1.84` at start, `2.10, 1.96, 1.85` at completion).

| Preset | Block (f) | Budget (µs) | p99.9 (µs) | Max (µs) | Misses | Allocs/Frees/Reallocs | Underruns |
|---:|---:|---:|---:|---:|---:|:---|---:|
| 01 | 64 | 1,333.3 | 42.0 | 48.2 | 0 | 0/0/0 | 2 |
| 01 | 128 | 2,666.7 | 54.0 | 61.1 | 0 | 0/0/0 | 2 |
| 01 | 256 | 5,333.3 | 74.0 | 108.2 | 0 | 0/0/0 | 2 |
| 01 | 512 | 10,666.7 | 120.0 | 126.2 | 0 | 0/0/0 | 2 |
| 22 | 64 | 1,333.3 | 44.0 | 55.3 | 0 | 0/0/0 | 2 |
| 22 | 128 | 2,666.7 | 58.0 | 66.4 | 0 | 0/0/0 | 2 |
| 22 | 256 | 5,333.3 | 178.0 | 210.8 | 0 | 0/0/0 | 2 |
| 22 | 512 | 10,666.7 | 158.0 | 170.1 | 0 | 0/0/0 | 2 |

- Isolated release `realtime_callback`: 8 passed, 0 failed in 6.30s (`0/0/0` heap ops, `0` missed deadlines, exact `2` deliberate starvation underruns per cell, highest p99.9 `178.0 µs`, max `210.8 µs`).
- Release `nightly_stress`: 4 passed, 0 failed in 0.61s.
- Full debug suite (`ORCHESTRIA_REQUIRE_FFMPEG=1`): 543 passed, 0 failed, 3 ignored (`lib`: 515/3, `main`: 5, `architecture_boundaries`: 2, `audio_accuracy`: 1, `nightly_stress`: 4, `realtime_callback`: 8, `release_qualification`: 4, `spectral_validation`: 1, `doc-tests`: 3 compile-fail). The 3 remaining ignored tests are the 2 live-provider checks and `phase1_b3_decode_thread`.
- Architecture checks, formatting (`--config skip_children=true` on touched files), strict Clippy, and the 147-warning Clippy baseline all passed.

### Reproduce

```bash
rustfmt --edition 2021 --check --config skip_children=true src/dsp/player.rs src/dsp/mod.rs src/ui/downloader/worker/events.rs src/ui/downloader/state.rs src/ui/streaming_hub/worker.rs src/ui/app/mod.rs src/ui/phase1_baseline.rs
bash scripts/check_architecture.sh
cargo clippy --locked --all-targets -- -A clippy::all -D clippy::correctness -D clippy::suspicious -D unused_variables -D unused_imports -D dead_code
bash scripts/check_clippy_baseline.sh
cargo test --locked --lib phase1_b -- --test-threads=1 --nocapture
cargo test --locked --lib b1_ten_thousand -- --test-threads=1 --nocapture
cargo test --locked --lib b2_all_completion -- --test-threads=1 --nocapture
cargo test --locked --lib dsp::player -- --test-threads=1
cargo test --locked --lib ui::streaming_hub -- --test-threads=1
cargo test --locked --lib dsp::streamer::tests::test_output_callback_131_frame_track_never_replays_stale_frames -- --test-threads=1
ORCHESTRIA_RT_REPORT_DIR=target/phase5-rt cargo test --release --locked --test realtime_callback -- --test-threads=1 --nocapture
cargo test --release --locked --test nightly_stress -- --test-threads=1
ORCHESTRIA_REQUIRE_FFMPEG=1 cargo test --locked -- --test-threads=1
```

Phase 6 covers B3 (move both streaming playback paths off the UI thread).
