# Orchestria module refactoring plan

**Phases 0–6 are implemented. Native macOS and Windows builds and physical audio qualification remain pending for phase 6.** The baseline is `3046212` (v1.5.4). All source paths below are relative to `src/` unless indicated otherwise. Line numbers identify the original code. Use the named symbols to find it after files move.

## Implementation status

| Original file | Lines before | Lines now | Where to make changes |
|---|---:|---:|---|
| [stream_resolver.rs](../src/harvest/stream_resolver.rs) | 1,838 | 379 | [Probing](../src/harvest/stream_resolver/probe.rs), [cache](../src/harvest/stream_resolver/cache.rs), [match descriptions and parsing](../src/harvest/stream_resolver/matches.rs), [tests](../src/harvest/stream_resolver/tests.rs) |
| [render_modals.rs](../src/ui/downloader/render_modals.rs) | 1,996 | 640 | [Picker](../src/ui/downloader/render_picker.rs) coordinates [controls](../src/ui/downloader/render_picker/controls.rs), [albums](../src/ui/downloader/render_picker/albums.rs), [tracks](../src/ui/downloader/render_picker/tracks.rs) and [overlays](../src/ui/downloader/render_picker/overlays.rs) |
| [state.rs](../src/ui/downloader/state.rs) | 1,718 | 378 | [Ranking](../src/ui/downloader/state/candidates.rs), [picker actions](../src/ui/downloader/state/picker.rs), [jobs and playback](../src/ui/downloader/state/jobs.rs), [editor actions](../src/ui/downloader/state/editor_actions.rs) |
| [render_editor.rs](../src/ui/downloader/render_editor.rs) | 1,613 | 415 | [Timeline and waveform](../src/ui/downloader/render_editor/canvas.rs), [export dialog](../src/ui/downloader/render_editor/export.rs). The parent owns the layout, header, edit controls and merge panel. |
| [ui/account_modal.rs](../src/ui/account_modal.rs) | 2,617 | 582 | [Rendering, keyboard and paste input, playlist selection, background sync](../src/ui/account_modal/) |
| [ui/update_modal.rs](../src/ui/update_modal.rs) | 1,997 | 417 | [Mode views, release notes, input and update workers](../src/ui/update_modal/) |
| [ui/setup_modal.rs](../src/ui/setup_modal.rs) | 1,891 | 596 | [Persistence, audio preview, setup workers and rendering](../src/ui/setup_modal/) |
| [ui/app/input_mouse.rs](../src/ui/app/input_mouse.rs) | 1,809 | 106 | [Modal groups and one handler per workspace](../src/ui/app/input_mouse/) |
| [ui/app/input_keys.rs](../src/ui/app/input_keys.rs) | 1,263 | 445 | [Dialogs and EQ controls](../src/ui/app/input_keys/) |
| [ui/app/mod.rs](../src/ui/app/mod.rs) | 1,337 | 965 | [Command bar](../src/ui/app/command_bar.rs), [terminal guard](../src/ui/app/terminal.rs) and [hearing actions](../src/ui/app/hearing.rs) |
| [harvest/slskd.rs](../src/harvest/slskd.rs) | 1,939 | 323 | [Response models, configuration, HTTP operations and daemon lifecycle](../src/harvest/slskd/) |
| [ui/downloader/worker/transfer.rs](../src/ui/downloader/worker/transfer.rs) | 1,265 | 100 | [Album, single-track, CDN and search tasks](../src/ui/downloader/worker/transfer/) |
| [ui/streaming_hub/worker.rs](../src/ui/streaming_hub/worker.rs) | 1,205 | 221 | [Queue import, resolution and prefetch, playback and decode results](../src/ui/streaming_hub/worker/) |
| [dsp/player.rs](../src/dsp/player.rs) | 3,553 | 312 | [Session and completion](../src/dsp/player/session.rs), [controls](../src/dsp/player/controls.rs), [loading](../src/dsp/player/load.rs), [decode coordination](../src/dsp/player/decode.rs), [decoders](../src/dsp/player/decode/), [streaming ring](../src/dsp/player/ring.rs), [PCM bank](../src/dsp/player/pcm_bank.rs), [callback](../src/dsp/player/realtime.rs) |
| [dsp/servo.rs](../src/dsp/servo.rs) | 2,754 | 377 | [Interpolation](../src/dsp/servo/interpolation.rs), [control](../src/dsp/servo/control.rs), [resampler worker](../src/dsp/servo/worker.rs), [reader and teardown](../src/dsp/servo/reader.rs) |
| [driver/mod.rs](../src/driver/mod.rs) | 1,566 | 159 | [macOS](../src/driver/macos_driver.rs), [other platforms](../src/driver/fallback_driver.rs), [driver and doctor commands](../src/driver/cli.rs) |
| [dsp/streamer/mod.rs](../src/dsp/streamer/mod.rs) | 1,262 | 723 | [Device discovery, selection and rescan](../src/dsp/streamer/devices.rs), [capture activation and deactivation](../src/dsp/streamer/capture.rs). Stream startup, restart, stop and drop stay together in the parent. |

The counts refer to the parent files only. Album rendering now builds the clusters once per draw and passes the same slice to the album view. The editor reads playback position once for the header and timeline. Public resolver imports, cache schema and downloader methods remain in place.

### Verification for phases 0–2

- Linux ARM64 with FFmpeg and FFprobe required. The baseline passed 553 tests. The refactored tree passed 557, retaining all existing test names and the same two ignored live-provider tests. All four new tests also passed against the original implementation.
- Compared all cells, styles and hitboxes in six picker renders before and after extraction. The comparisons matched. The permanent tests cover filtered and scrolled rows, album inspection, overlay resizing, export cancellation and the zoomed waveform endpoints. Resolver fixtures also check directory precedence and preservation of unrelated files.
- Architecture, all-target checks and strict Clippy passed. The Clippy baseline stayed at 146 locations. Repository-wide formatting still reports 16 pre-existing differences, down from 18. The moved modules pass rustfmt.
- Both architecture scan tools detected a temporary forbidden import in a nested servo child. A missing required source failed the scan. Fifteen sample paths verified the coverage exclusions across all ten reporting groups.

Local LLVM line coverage used Rust workspace instrumentation, `llvm-profdata` and `llvm-cov` with the report script’s path rules. The `cargo-llvm-cov` plugin was unavailable. These local measurements are separate from the CI series.

| Source | Baseline covered / counted | After phase 2 covered / counted |
|---|---:|---:|
| Application | 45,828 / 71,017 (64.53%) | 45,922 / 70,766 (64.89%) |
| Harvest | 8,454 / 14,422 (58.62%) | 8,087 / 14,065 (57.50%) |
| UI | 21,626 / 36,644 (59.02%) | 22,090 / 36,750 (60.11%) |

Moving the resolver tests from an inline module to `tests.rs` removes their lines from both coverage counts. Use the post-refactor figures as a fresh baseline. The percentage change alone cannot establish a change in production coverage.

### Verification for phases 3–4

Linux ARM64 with FFmpeg and FFprobe required passed 562 tests, up from 557 after phase 2. All prior test names remain. The same two live tests were ignored. The full run includes audio accuracy and all seven playback regression tests.

The initial release benchmark ran alongside compilation and other tests. Preset 22 missed seven deadlines at 64 frames. Two consecutive isolated runs passed all eight release tests each. As in the isolated baseline, each measured 80,000 callbacks with zero deadline misses and zero heap operations. No timing limits changed.

- The five new tests passed against their original implementations. They cover out-of-order playlist results and single delivery, overlapping input handlers, the slskd bitrate alias and missing fields, failover selection, and delayed prefetch during an active play request. The prefetch test sends 512 stale results followed by 65 valid results and checks the tick boundaries.
- In all three workspaces, pressing `?` and `:` in either order left only the first overlay open. When both were opened programmatically, Escape dismissed keybinds first and a click dismissed the command bar first. A temporary Linux pseudo-terminal test verified raw mode and stderr restoration on both clean and early returns.
- Temporary slskd fixtures with dummy credentials produced byte-identical YAML before and after extraction. Updating the shares section preserved a custom setting. The Unix permissions test checks mode `0600`. The live provider tests remain opt-in.
- In temporary copies with simulated transfer responses and tagging disabled, a cancelled single-track transfer switched peers, then reported auditing and completion. The album stayed queued until all files succeeded. Both copies produced identical event sequences and staged the expected audio and cover bytes. Neither task connects job cancellation to the final file copy. The staging helper still removes partial files when given a cancellation signal.
- Architecture, all-target checks and strict Clippy passed. The baseline stayed at 146 warning locations. Repository-wide rustfmt reports nine pre-existing differences, down from 16.

### Verification for phases 5–6

Linux ARM64 with FFmpeg and FFprobe required passed 563 tests, including audio accuracy, the seven playback regressions and all 26 scenarios required by CI. All prior test names remain and the same two live tests were ignored.

Three isolated release runs per version passed all eight callback tests. Each measured 80,000 callbacks with zero heap operations and zero missed deadlines. Accepted, rendered and dropped frames, starvation counts, depletion points and refill points matched in all runs. The first comparison showed higher tail latency. Two more comparisons, with the run order reversed for the last pair, showed overlapping timing ranges. Median p99.9 increased by up to 6 µs. The highest post-change p99.9 was 4.35% of its block period, below the 50% limit.

| Block size in frames | Preset 1 median p99.9 in µs, before → after | Preset 22 median p99.9 in µs, before → after |
|---|---:|---:|
| 64 | 54 → 56 | 53.13 → 56 |
| 128 | 58 → 64 | 66 → 71.58 |
| 256 | 80 → 84 | 92 → 96 |
| 512 | 124 → 128 | 168 → 168 |

- The new [partial final block test](../src/dsp/player/tests.rs) passed before and after extraction. A 67-frame input yielded 64 frames, then 3 frames and 61 silent frames, followed by zero frames. Only the second read produced a completion for the active session.
- The player still owns the session, decoder pool, ring and PCM bank. The ring exposes frame hints, EOF and starvation counts through methods with the original atomic orderings. The public `dsp::player::decode_whole_file`, servo interpolation functions and driver commands retain their import paths. No callback limits changed.
- On Linux ARM64, all-target checking, architecture checks and strict Clippy passed. Clippy reported 145 warning locations against the existing ceiling of 147. All changed Rust files passed rustfmt. The repository-wide check still reports the same nine unrelated formatting differences.
- A temporary ALSA configuration exposed two simulated outputs and one virtual device. Enumeration excluded the virtual device. A manually pinned output survived a rescan and capture arming and disarming while stopped. Automatic selection cleared the pin and switched calibration keys. Restart preserved the manually reselected output. With a simulated `pactl`, `driver status` and `doctor --brief` reported the stranded virtual output without changing it. Adding `--fix` restored the simulated DAC.
- Temporary Linux copies selected the macOS and Windows driver branches for Rust metadata checks. The macOS copy omitted framework link directives. Both checks passed. Native builds, system capture with a live source, hardware hotplug, calibration and output recovery on physical systems remain [pending](QUALIFICATION_MATRIX.md).

## Roadmap

| Order | Work | Why this order | Risk |
|---|---|---|---|
| 0 | [Record baseline and protect checks](#0-prepare-the-baseline) | File moves can distort coverage and bypass a DSP rule | Low |
| 1 | [Stream resolver](#1-extract-media-probing-first) | Small, independently testable first extraction | Low |
| 2 | [Download picker, editor and state](#2-separate-downloader-views-selection-and-state) | Long functions mix unrelated interactions | Medium |
| 3 | [Account, update and setup dialogs, then app input](#3-divide-dialogs-and-event-routing) | Separate rendering from state transitions before moving event handlers | Medium |
| 4 | [slskd, transfers and streaming workers](#4-isolate-external-services-and-worker-lifecycles) | Process ownership and asynchronous ordering require dedicated tests | Medium to high |
| 5 | [Track player](#5-split-the-track-player-by-execution-context) | Separate decoding from the audio callback while keeping session ownership intact | High |
| 6 | [Servo and device code](#6-servo-and-platform-code) | Preserve timing, resource retirement and platform-specific behavior | High |

Use the [verification checklist](#verification-and-handoff) for each pull request. The [optional follow-ups](#other-large-files-reviewed) can wait until those files next change.

### What the inventory showed

The baseline contains **151 tracked Rust files under `src/` with 113,778 lines** including comments, blank lines and tests. The 31 files at or above 1,200 lines account for 54,540 lines. This threshold is a way to screen files for review. Success depends on whether a change has one clear home.

- The three largest dedicated UI test files account for 8,075 lines. Moving those tests has no effect on production complexity.
- [player.rs](../src/dsp/player.rs) has 3,553 lines. Test support and the main test block begin at line 2,868. Its remaining code spans multiple execution contexts.
- [servo.rs](../src/dsp/servo.rs) has 2,754 lines. Its test module alone occupies 1,022. The best first change here is to isolate the tests, then decide how much of the tightly coupled reader and worker code still merits moving.
- [presets.rs](../src/dsp/enhancer/presets.rs) has 1,756 lines, largely the ordered catalog returned by `MasteringPreset::all`. Leave the catalog intact.

Reproduce the inventory at the baseline from the repository root.

```bash
git ls-files -z 'src/*.rs' | xargs -0 wc -l | sort -nr
```

## 0. Prepare the baseline

- [x] On the implementation branch, capture the current test list, results, formatting differences and Clippy baseline using the checks below. The reviewed Linux ARM64 run had 553 passing tests and two ignored live provider tests. Compare against the actual starting commit and OS for each change.
- [x] Add missing regression cases **before** moving code. Run them against the old implementation. Keep new tests and mechanical moves in separate commits when committing. If an existing behavior looks wrong, record it separately and decide its intended behavior before changing it.
- [x] Before introducing nested test files, review [report_coverage.sh](../scripts/report_coverage.sh). All buckets now count repository source under `src/` except `tests.rs` files and `tests/` subtrees. Inline tests remain included. Test the path predicates with ordinary, nested test and integration test paths. Keep production code counted, document exclusions and regenerate the baseline separately if the denominator changes. Do not claim a coverage gain from relocating tests.
- [x] Before adding servo children, extend [check_architecture.sh](../scripts/check_architecture.sh). The original pure DSP list named only `src/dsp/servo.rs`. Keep that entry and scan `src/dsp/servo/` recursively once present. Fail on missing required paths or scan errors. Verify with a temporary forbidden import in a new child, then remove it and rerun. Keep process-based player decoding outside the pure DSP list.

### Rust layout and compatibility

Keep each existing `foo.rs` as the parent and add `foo/bar.rs` with `mod bar;` in the parent. Existing directories such as `ui/app/` keep their `mod.rs`. Never create both `foo.rs` and `foo/mod.rs`. Use additional inherent `impl` blocks on the existing owner. Keep its fields, construction and lifetime in one place. Introduce a separate owner only if the extracted work already has an independent lifecycle.

Preserve external imports, methods, constants, serialized names, paths, defaults and error classifications. Use explicit re-exports for moved public items. Prefer private helpers or `pub(super)` when the parent needs access. Moving a method one level deeper changes the meaning of `super`. For example, a picker method called by a downloader sibling must remain visible to `ui::downloader`. Keep its existing wrapper or use `pub(in crate::ui::downloader)`. Avoid making fields public to satisfy a move.

## 1. Extract media probing first

[harvest/stream_resolver.rs](../src/harvest/stream_resolver.rs) · 1,838 lines

- [x] **First pull request** — Create `harvest/stream_resolver/probe.rs`. Move `MediaProperties`, `AudioQualityTier`, their implementations, `container_from_extension`, the individual probe helpers and `probe_media` together (roughly lines 156–739 including attributes). Re-export the three public names from the parent. Leave cache, matching, fetch commands and tests in place for this PR. Check both `harvest::probe_media` and `harvest::stream_resolver::probe_media`, including the caller in `TrackPlayer::stream_with_ffmpeg`.
- [x] **Cache** — Move cache ownership checks, pruning, `CachedStreamEntry`, `StreamCacheStore` and both `find_cached_audio_*` methods to `cache.rs`. Keep the schema version and the single query-key algorithm accessible from the parent. Cache code may call the probe. Probing must work with an arbitrary file and no cache.
- [x] **Matches** — Move `StreamMatchCandidate`, source descriptions and JSON line parsing to `matches.rs`. Keep `StreamResolver` and the three fetch/search entry points in the parent. Keep tool invocation, cookie fallback and direct URL behavior together. Move the existing test module to `tests.rs` under the same module path.

**Verify** with `cargo test --locked --lib harvest::stream_resolver:: -- --test-threads=1`. Run with FFmpeg and FFprobe available so the four mislabeled fixtures execute. Preserve Symphonia → Lofty → MP3 bitrate correction → conditional FFprobe precedence. Check legacy cache invalidation, current versus legacy directory order, pruning of app-owned files only and alternative match labels. Add a temporary-directory test for unrelated files surviving pruning if missing. Preserve the test-only lookup restriction that avoids the system temp cache.

## 2. Separate downloader views, selection and state

### 2A. Release picker

[ui/downloader/render_modals.rs](../src/ui/downloader/render_modals.rs) · 1,996 lines. `render_lossless_selector_modal` spans roughly lines 94–1,440.

- [x] Capture the current rendered cells and clickable rectangles for single-track and album modes using Ratatui's `TestBackend`. Include an empty filter result, a scrolled selection, wide characters, a small terminal and a resize with an overlay open. Reuse [downloader tests](../src/ui/downloader/tests.rs) and [app mouse tests](../src/ui/app/tests.rs).
- [x] Move the picker entry point into the sibling `ui/downloader/render_picker.rs`. Leave query override, seed expansion and advanced search in `render_modals.rs`. Keep one place that computes filtered indices and clusters, clamps selection, clears dynamic hitboxes and allocates the layout.
- [x] Extract the following sections one at a time. Pass the existing slices and rectangles to the helpers. Keep the drawing code and its hitbox writes together. Avoid cloning a candidate list or reclustering albums per pane.

| Child under `render_picker/` | Original region | Responsibility |
|---|---|---|
| `controls.rs` | 278–517 and 1,169–1,223 | Scope, sort, filter, progress, stop and action buttons |
| `albums.rs` | 519–860 | Album cards, track rows and included files |
| `tracks.rs` | 861–1,168 | Filtered song rows and selected recording details |
| `overlays.rs` | 1,224–1,439 | Swarm dropdown followed by manual entry |

**Verify** that visible row → filtered index → actual candidate still selects the same file. Check album track inspection, deterministic cluster order, the Stop button with wide text and overlay clicks staying out of the header. Compare cells and rectangles before and after each move. A screen image alone cannot catch a stale click target.

### 2B. Downloader state and editor

- [x] In [state.rs](../src/ui/downloader/state.rs) (1,718), keep state types, defaults, construction, channels and input capture. Move `album_release_clusters`, `audio_candidate_quality_score` and `filtered_lossless_indices` to `state/candidates.rs`. Move picker navigation, peer blocking and album jumps to `state/picker.rs`. Keep the ranking implementation shared by rendering and selection.
- [x] Move job lookup, deletion and playback handoff to `state/jobs.rs`. Move editor preparation, merge and export entry points to `state/editor_actions.rs`. Keep `EditorPrepUpdate` and its receiver at their existing visibility. Preserve library navigation and the distinction between loading a file and starting playback.
- [x] In [render_editor.rs](../src/ui/downloader/render_editor.rs) (1,613), extract ruler and waveform drawing into `render_editor/canvas.rs`, and export rendering into `render_editor/export.rs`. Keep the tab layout in the parent. Extract header and merge controls as methods with their own hitbox updates. Preserve zoom, time-to-column mapping, selection boundaries and undo/redo regions.

**Verify** the downloader suite plus app interaction tests. Exercise job deletion with a pending modal, switching filtered tracks to albums, merge ordering, canceling export and selecting the first and last visible timeline positions. Add focused tests for gaps before moving those methods.

## 3. Divide dialogs and event routing

Extract each dialog separately. Keep its state, public action and event types, constructors and open/close transitions in the parent. Start with rendering. Move worker methods in a later commit so reviewers can check channel ownership independently.

| Parent under `ui/` | Children and ownership | Behavior to preserve |
|---|---|---|
| [account_modal.rs](../src/ui/account_modal.rs) (2,617) | `render.rs` with playlist, preview and footer helpers, `input.rs` for keys and paste, `selection.rs` for checked tracks and actions, `sync.rs` for scans, fetches and polling | Empty responses leave valid caches intact. Pending Play and Add actions wait for the relevant IDs and fire once. Link Bank draws last. |
| [update_modal.rs](../src/ui/update_modal.rs) (1,997) | `render.rs` and `render/notes.rs` for mode views and notes, `input.rs` for keyboard and mouse, `worker.rs` for check/install and result polling | Keep the existing shared [update state machine](../src/harvest/updater/state_machine.rs). Preserve busy deferral, snooze, cancellation, rollback and queued welcome. |
| [setup_modal.rs](../src/ui/setup_modal.rs) (1,891) | `persistence.rs` for saved setup, `preview.rs` for gain, comparison buffers and chime, `worker.rs` for guided tasks and polling, `render.rs` for views | Preserve reboot state, OS readiness checks, cancel signals and public preview helpers. Retain the level-matching test within 0.1 dB. |

Run each dialog's tests and its app-level callers. For accounts, include the streaming hub import tests. Use synthetic channel messages to exercise out-of-order fetches. Keep saved playlists and account import as separate owners until tests demonstrate identical rules for missing, empty and removed playlists.

### App event routing

- [x] In [input_mouse.rs](../src/ui/app/input_mouse.rs) (1,809), keep `handle_mouse_event`, double-click state and the dispatch order. Move workspace methods to `input_mouse/{downloader,system_eq,streaming_hub}.rs`. Break `handle_blocking_modal_mouse` into handlers for contiguous groups in the original order. Preserve all three outcomes of `Option<bool>` — fall through, consumed and quit.
- [x] In [input_keys.rs](../src/ui/app/input_keys.rs) (1,263), keep `KeyOutcome`, press filtering, global shortcuts and dispatch. Extract dialog handling and EQ/mastering control methods. Reuse [actions.rs](../src/ui/app/actions.rs) where already shared. Compare Ctrl+L, Escape, text input, focus and quit across all workspaces.
- [x] Test overlapping overlays before consolidating any precedence logic. [active_modal](../src/ui/app/modals.rs) checks keybinds before the command bar, while the mouse path checks the command bar first. Test which combinations are reachable. Keep any policy correction in a separate change.
- [x] In [app/mod.rs](../src/ui/app/mod.rs) (1,337), move the command bar to `command_bar.rs`, `TerminalGuard` and its Unix descriptor handling to `terminal.rs`, and hearing actions to `hearing.rs`. Keep the main loop, completion dispatch and startup/teardown sequence together. Check terminal restoration on early exit and clean quit.

## 4. Isolate external services and worker lifecycles

### slskd

[harvest/slskd.rs](../src/harvest/slskd.rs) · 1,939 lines

- [x] Move response types and their formatting and evaluation methods into `slskd/models.rs`. Re-export all existing public types. Preserve Serde defaults, aliases such as `bitRate` and optional probe verdicts. Keep `SlskdClient`, its constructor and authenticated request helpers in the parent.
- [x] Extract `config.rs` for paths, YAML, credentials, private file writes and share policy. Extract `api.rs` for health, login status, search, transfers and share-scan requests. HTTP calls keep using the same authenticated helpers.
- [x] Move `ManagedSlskdState`, its single `OnceLock`, port selection, startup, verification, restart, log diagnosis and stop into `daemon.rs`. Keep the child handle in exactly one place. Avoid holding a mutex across an await. Do not change daemon ownership or restart policy during extraction.

**Verify** existing config and status tests, plus fixture responses for missing optional fields and alternate bitrate spelling. Use temporary paths and dummy credentials to compare generated config, existing user settings and file permissions. Keep live bootstrap in the existing ignored provider suite.

### Transfers

[ui/downloader/worker/transfer.rs](../src/ui/downloader/worker/transfer.rs) · 1,265 lines

- [x] Keep `confirm_lossless_selection` as the dispatcher. Move its album task to `transfer/album.rs` and the single-track task to `transfer/single.rs`. Preserve where the picker closes, the second confirmation for a suspect track, job metadata changes and the values captured before `tokio::spawn`.
- [x] Move direct CDN work to `cdn.rs` and swarm search, re-hunt and reconnect to `search.rs`. Keep a single `atomic_stage_and_commit` implementation accessible at its current path. Reuse the existing policy, verification, tagging and event modules.
- [x] Check staged-file cleanup on cancellation, album companion files, retry exhaustion, peer failover and event order using local fixtures. Characterize album and single-track cancellation separately. Both staging calls currently pass `never_cancel`. Fixing that policy would be a separate behavior change.

### Streaming

[ui/streaming_hub/worker.rs](../src/ui/streaming_hub/worker.rs) · 1,205 lines

- [x] Extract queue merges and URL submission into `worker/import.rs`, bounded resolution and prefetch into `worker/resolve.rs`, and navigation, seek and playback handoff into `worker/playback.rs`. Keep the active worker count and pending play request under the same existing lock.
- [x] Retain one `poll_stream_worker` that calls short handlers in existing order for account and saved playlist actions, matches, playlist results, resolution, decode and completion. Preserve the per-tick limits of 512 stream events scanned, 64 handled and 16 decode results. Keep entry ID, queue generation, operation ID and playback owner checks at their respective boundaries.
- [x] Run [streaming hub tests](../src/ui/streaming_hub/tests.rs) and [playback regressions](../src/ui/phase1_baseline.rs). Include rapid A → B → A, a late failure after queue replacement, prefetch completing during play, and both workspace poll orders. Prefetch must never initiate playback. Cache hits must still decode off the UI thread.

## 5. Split the track player by execution context

[dsp/player.rs](../src/dsp/player.rs) · 3,553 lines

**Steps 5.1–5.5 are complete.** Keep `TrackPlayer`, its fields, construction, `Drop`, public constants and playback/session types in the parent. Keep the existing [DSP re-exports](../src/dsp/mod.rs). The ownership model is the main constraint here. Moving methods into additional `impl TrackPlayer` blocks avoids introducing multiple copies of the session or the ring.

| Step | Destination under `dsp/player/` | Move together |
|---|---|---|
| 5.1 | `test_support.rs`, `tests.rs` | Existing test-only modules under their current names and visibility. Keep both behind `#[cfg(test)]`. Confirm UI regression tests can still access `DecodeGate`. |
| 5.2 | `decode/native.rs`, `decode/ffmpeg.rs` | Symphonia stream and whole-file decode, then FFmpeg stream and whole-file decode. Keep selection, fallback and error classification in one coordinator. |
| 5.3 | `decode.rs` | Worker admission, pending requests, `execute_decode_request`, cancellable push and stale child reaping. Keep request publication under the current session validation. Preserve the public `decode_whole_file` path. |
| 5.4 | `session.rs`, `controls.rs`, `load.rs` | Generation, owner and completion logic in session. Play, pause, stop, seek, loop and volume in controls. Whole-buffer publication, rate changes and source anchors in load. Move one group per commit. |
| 5.5 | `ring.rs`, `pcm_bank.rs`, `realtime.rs` | Stereo packing and `BoundedStreamRing`, then `LockFreePcmBank` with its safety comments and unsafe implementations, then `read_frames` with its EOF logic. |

The decoder children need access to their caller without exposing methods to the entire crate. Keep common methods on `TrackPlayer` and scope sibling access to `crate::dsp::player` where necessary. Replace direct ring field access such as `total_frames_hint`, `eof` and `starvation_events` with narrow accessors using the same atomic orderings before moving the ring.

**Review every step against these invariants**

- Acquire `session_state` before results, metadata, streaming path or source samples. Keep generation validation and publication in the same critical section. A stale EOF cannot pause a newer session.
- Retain two decode workers, one coalesced pending request, bounded results, off-UI child reaping and the current streaming prefill and starvation ramps. Seeking and repeated rate changes preserve playback position and loop anchors.
- Preserve the single reader/writer assumptions, four-slot PCM bank, retirement protocol and atomic orderings. No new locks, allocations, frees, I/O or process calls in `read_frames`. Keep unsafe code and its safety argument in the same review.

**Verify** with player tests, `ui::phase1_baseline`, audio accuracy and release callback checks. Cover native decoder failure without FFmpeg, a hung FFmpeg child, seek after EOF, partial final blocks, repeated rate switches and stale completion delivery. Compare before/after frame counts and completion events for the same deterministic input. Stop after 5.4 if moving the buffer internals would force broad visibility or a concurrency redesign.

## 6. Servo and platform code

### Servo

[dsp/servo.rs](../src/dsp/servo.rs) · 2,754 lines

- [x] Apply the architecture script change in section 0 with the first child. Extract the existing tests into `servo/tests.rs`. Move `SIGNED_BH_WINDOW_16`, `sinc_interp_16` and `hermite_interp_4` into `interpolation.rs`. Re-export both public interpolation functions from `servo.rs`. Keep coefficients, operation order and inline annotations unchanged.
- [x] Keep the shared structs, constructor, ring wiring and public re-exports in the parent. Move configuration build, publication, worker loop, drain and destruction into `worker.rs`. Keep request coalescing, statistics, grace windows and cushion controls together in `control.rs`.
- [x] Move the `ServoReader` implementation and its `Drop` to `reader.rs`. Keep configuration adoption, history, PLL, trim, fades and `read` together. Preserve the lock covering worker liveness and final retirement on drop. Do not split the sample loop to meet a size target.

**Verify** A1 frame accounting, drift and starvation, A2 coalescing, full queues, invalid ratios, last-bank destruction and reader shutdown. Run the downsampling rejection and continuous-phase tests. Compare the release timing and allocation reports under comparable host load. Keep the existing callback limits unchanged.

### Devices and drivers

- [x] In [driver/mod.rs](../src/driver/mod.rs) (1,566), move the inline `macos_driver` and `fallback_driver` modules into same-named files with the original conditional compilation and re-exports. Move `run_driver_cli`, `run_doctor_cli` and default-output rescue into `cli.rs`. Keep shared status types and the virtual device filter in the parent.
- [x] In [dsp/streamer/mod.rs](../src/dsp/streamer/mod.rs) (1,262), extract enumeration, device selection and rescan into `devices.rs`, then capture activation and deactivation into `capture.rs`. Keep start, restart, stop and drop together. Leave the existing callback, platform and health modules intact.
- [ ] Verify native macOS and Windows builds. Check physical output selection, pinned sinks, per-device calibration identity, capture toggling, restart and output restoration. Run the [hardware checklist](QUALIFICATION_MATRIX.md) on affected systems and label unexecuted checks as pending. The fake routing backend cannot verify physical recovery.

Moving Linux `pactl` polling off the UI thread is a separate follow-up. It changes scheduling and needs slow-service, stale-result and shutdown tests. Preserve polling behavior in these moves.

## Other large files reviewed

These are optional follow-ups when the area next changes. The main sequence above does not depend on them.

| Files | Decision |
|---|---|
| `ui/{app,downloader,streaming_hub}/tests.rs` | Group by behavior under each existing `tests` module after checking coverage paths. Suggested groups are input, layout, picker, editor, queue and playback as applicable. Retain test names and fixture isolation. |
| `ui/context_menu.rs`, `ui/streaming_hub/render.rs` | Separate menu definitions from rendering and platform helpers. Split queue, visualizer and now-playing panels at existing methods. Preserve row geometry and menu item order. |
| `ui/nicotine_modal.rs`, `ui/saved_playlists_modal.rs`, `ui/downloader/input.rs` | Move account views, playlist rendering and per-tab key handlers if navigation changes. Keep focus decisions in their respective parents. |
| `harvest/library_sync/providers.rs`, `harvest/bootstrap.rs` | Extract browser discovery and provider-specific scans, then tool discovery, archive handling and tool installs independently. Keep shared source ordering and tool resolution precedence. |
| `harvest/soulseek/edge_guard.rs`, `harvest/nicotine.rs` | Good boundaries are the anomaly journal with redaction, transfer tracking, account config and candidate scoring. Preserve existing retry and classification rules. |
| `harvest/spectral.rs`, `dsp/enhancer/presets.rs` | Keep the spectral decision logic and preset catalog intact. Extract spectral tests first if navigation becomes difficult. |

## Verification and handoff

Run focused tests during extraction. Before merging each pull request, use the existing [CI workflow](../.github/workflows/ci.yml) and compare with the baseline from the same platform. Run from the repository root.

```bash
cargo test --locked -- --list
bash scripts/check_architecture.sh
cargo check --locked --all-targets
cargo clippy --locked --all-targets -- -A clippy::all -D clippy::correctness -D clippy::suspicious -D unused_variables -D unused_imports -D dead_code
bash scripts/check_clippy_baseline.sh
cargo fmt --all -- --check
cargo test --locked -- --test-threads=1
```

The original tree has formatting differences. Check changed files with `rustfmt --edition 2021 --check` followed by their paths. Keep unrelated formatting separate. Use the CI Linux setting `ORCHESTRIA_REQUIRE_FFMPEG=1` for media qualification. The IPC tests need local sockets. Confirm focused filters run a nonzero number of tests and that CI still detects its required A1–A3 and B1–B3 scenarios.

For playback, resampling, capture or callback changes, also run the following on Linux before and after the change. Store reports separately for comparison.

```bash
cargo test --locked --test audio_accuracy -- --test-threads=1
cargo test --locked --lib ui::phase1_baseline -- --test-threads=1
cargo test --release --locked --test realtime_callback -- --test-threads=1 --nocapture
```

The [real-time harness](../tests/realtime_callback.rs) checks 80,000 baseline callbacks, zero heap operations in the measured callback and release p99.9 below half the block period. Inspect per-block timing and deadline misses as well as the pass result.

**Done for each pull request**

- [ ] The description names the responsibility moved, the public paths preserved and the tests run. No incidental feature changes, schema migrations, dependency additions or unrelated formatting.
- [ ] Existing callers compile unchanged. All prior scenarios remain accounted for, including any renamed module paths. No extra ignored tests, weakened assertions or raised warning ceilings.
- [ ] The reviewer can trace state ownership, event order and cleanup without searching unrelated views or services. New files have one clear purpose.
- [ ] If a check regresses, isolate and revert the smallest failing extraction. Keep independently passing tests. Revisit the boundary before continuing with dependent moves.
