# Orchestria implementation plan

**Status** — Proposed · **Baseline** — [v1.3.6, commit 84399c7](https://github.com/abdullah-binmadhi/Orchestria/tree/84399c760604a7e032ae66e58d7c17311223b68b) · **Prepared** — 27 December 2026

The goal is to make playback reliable, audio measurements reproducible, the code easier to change, and the product understandable to first-time users. The release numbers below describe a proposed sequence. Each milestone closes when its acceptance tests pass.

Keep the terminal interface, three workspaces, keyboard and mouse support, existing presets, platform integrations, updater and rollback. Preserve saved settings, playlists, gear profiles and previous release notes. Introduce architectural changes incrementally within the existing Rust crate.

## Release sequence

| Milestone | Primary outcome | Dependency |
|---|---|---|
| [v1.3.7](#v137--playback-and-data-integrity) | Correct audio tails, queue associations, file labels and downsampling | Reproduce the v1.3.6 failures |
| [v1.3.8](#v138--audio-accuracy) | Validate conversion, loudness, spectrum and peaks against independent references | Shared signal fixtures and corrected playback |
| [v1.3.9](#v139--real-time-audio-and-diagnostics) | Bound callback work and connect diagnostic views to measured data | Defined meter outputs and reference tests |
| [v1.4.0](#v140--maintainable-application-boundaries) | Separate application behavior from UI, device and network code | Stable queue identity and audio interfaces |
| [v1.4.1](#v141--release-qualification) | Prove installation, updates and routing recovery on supported platforms | Automated tests accumulated throughout earlier milestones |
| [v1.5.0](#v150--onboarding-and-product-positioning) | Publish verified capabilities and validate first use | Qualified builds, measured results and usability findings |

Begin coverage reporting, hardware scheduling and user recruitment during v1.3.7. Pair every fix with a regression test in the same change. Keep unrelated formatting and structural work in separate pull requests.

## Baseline and measurement method

The v1.3.6 Linux ARM64 audit recorded 462 passing tests and two ignored live-service tests. All 140 preset and sample-rate smoke checks passed. None of 80,000 warmed offline callbacks exceeded the block period. These runs establish a computational baseline. Physical latency, device contention and long-duration stability still need hardware measurements.

| Area | Approximate Linux line coverage | First behavior to exercise |
|---|---:|---|
| Counted application source | 57.5% | Reproducible coverage reports by module |
| DSP subsystem | 74.0% | Reference signals and arbitrary block sizes |
| Audio callback | 37.3% | Active player, queued parameters and partial reads |
| Download worker | 24.6% | Cancellation, stale events and failed saves |
| Keyboard input | 19.0% | Equivalent keyboard and mouse actions |
| Update installation | 14.9% | Interrupted downloads, verification and rollback |
| Setup and update modals | 13.6% and 11.1% | Failure, retry and recovery states |
| Media tagging | 0.0% | Real file read, write and read-back |

The baseline counts LLVM-instrumented lines in one Linux build, excluding standalone test files and the main inline test modules. Platform-specific paths require separate reports. Record the toolchain, compiler flags, fixture seed, OS, hardware, sample rate and block size with each result. Rebaseline explicitly if the coverage method changes.

## v1.3.7 — Playback and data integrity

Merge these changes independently. Start each with a failing test against the baseline. Generate fixtures locally and use private settings directories and socket paths so tests can run alongside a live Orchestria session.

### 1. Complete every output buffer

**Code** — [callback.rs](../src/dsp/streamer/callback.rs), [player.rs](../src/dsp/player.rs)

- [ ] Drive the actual callback with a 131-frame track and 128-frame blocks. Use distinct values for the first 128 frames and the final three. The baseline replays 125 stale frames.
- [ ] Initialize the unwritten region before DSP. Specify when playback continues into a queued track, emits silence or hands back to system capture. Preserve legitimate filter tails.
- [ ] In bypass, verify every output sample for lengths 0, 1, N−1, N, N+1 and partial chunks beyond 2,048 frames. Repeat with loop, pause, seek and stop transitions.

### 2. Keep downloads attached to their intended tracks

**Code** — [streaming hub state](../src/ui/streaming_hub/mod.rs), [worker](../src/ui/streaming_hub/worker.rs), [library merge](../src/harvest/library_sync/merge.rs)

- [ ] Delay a prefetch for Zulu in the queue [Zulu, Alpha], sort alphabetically, then deliver the result. Verify only Zulu receives its path and format.
- [ ] Assign a stable ID to each queue entry and a generation to each operation. Check both before any mutation or playback. Give duplicate entries independent identities. Prefetch must never initiate playback.
- [ ] Test deletion, clearing and refilling, deduplication, late errors and rapid A → B → A selection using controlled event delivery.

### 3. Identify the actual media

**Code** — [stream resolver](../src/harvest/stream_resolver.rs), [tagger](../src/harvest/tagger.rs), [streaming UI](../src/ui/streaming_hub/render.rs)

- [ ] Replace size-based classifications with one media probe shared by fresh downloads, current cache and legacy cache. Store codec, container, rate, depth and bitrate separately. Invalidate old inferred values and re-probe lazily.
- [ ] Compare against FFprobe using a long 16-bit FLAC over 30 MB, short 24-bit FLAC below 30 MB, short 320 kbps MP3 and 128 kbps AAC. The baseline mislabeled all four in the cache lookup.
- [ ] Verify identical labels across cache paths and durations. Show unknown for unavailable properties. Keep spectral confidence separate from measured format.

### 4. Correct downsampling and remove unsupported claims

- [ ] In [player.rs](../src/dsp/player.rs) and [servo.rs](../src/dsp/servo.rs), apply ratio-dependent low-pass filtering before decimation. Test 96 → 48 kHz with 30 kHz input. The baseline produces an 18 kHz alias at effectively full input level. Also test 48 → 44.1 kHz with 23 kHz input and a 1 kHz control.
- [ ] Retain original source data or reopen the source when a device rate changes. Verify repeated switches preserve duration, pitch, playhead and loop positions without accumulating conversion damage.
- [ ] Label the existing limiter as sample-peak. Hide unmeasured diagnostic numbers or mark artistic displays as illustrative. Describe listening levels as estimates and replace “Lower to Safe” with “Lower volume.”
- [ ] Correct the README and setup text. The baseline contains 20 bundled EQ profiles including targets and genres, plus 35 mastering presets. Describe the gear wizard and imported profiles separately. Publish larger catalog counts only after a clean-install lookup test verifies them.

**Exit gate** — All four defect groups have passing regression tests. The two specified alias components are at least 90 dB below their inputs in the high-quality path. No diagnostic view presents a fixed value as a measurement.

## v1.3.8 — Audio accuracy

Build a deterministic offline test harness around the production pipeline. Use the same PCM input split into fixed and irregular blocks. Keep reference calculations independent of production DSP.

| Work item | Implementation | Acceptance test |
|---|---|---|
| Rate conversion | Document passband, transition and stopband per supported rate pair. Evaluate a maintained converter such as [Rubato](https://docs.rs/rubato/) alongside the corrected implementation. Separate fixed-rate conversion from live drift tracking. | Test 44.1, 48, 96 and 192 kHz combinations. Target ±0.1 dB in the declared passband and ≥90 dB stopband rejection for high quality. Publish only demonstrated performance. |
| Loudness | In [telemetry.rs](../src/dsp/telemetry.rs), continuously K-weight both channels and sum linear energy. Implement 400 ms momentary, 3 s short-term and gated integrated readings. Define measurement location and reset behavior. | Pass the [EBU loudness test set](https://tech.ebu.ch/publications/ebu_loudness_test_set) within published tolerances. Recheck the stereo 1 kHz, −20 dBFS tone that measured about −23 LUFS against FFmpeg’s −20 LUFS. |
| Spectrum | Accumulate a rolling 2,048-sample window with a fixed hop. Separate calibrated values from visual smoothing and tilt. | Identical audio with 64–2,048-frame callbacks gives equivalent readings at aligned timestamps. The baseline tone peaked at the −60 dB display floor with 128-frame blocks and −28.24 dB with 2,048-frame blocks. |
| True peak | Implement a reconstruction detector, measured gain reduction and documented lookahead in [limiter.rs](../src/dsp/limiter.rs). Keep a selectable low-latency sample-peak path. | Verify live and exported output against [ITU-R BS.1770-5](https://www.itu.int/dms_pubrec/itu-r/rec/bs/R-REC-BS.1770-5-202311-I%21%21PDF-E.pdf) reference methods. Include repeated stereo samples [+0.9, +0.9, −0.9, −0.9], which previously produced +2.1 dBTP sustained despite a −0.915 dBFS sample peak. |
| Test signals | Correct the reference sine label to match its 0.4 amplitude, about −7.96 dBFS before processing. Integrate sweep frequency into continuous phase. | Measure frequency, amplitude and sweep endpoints independently. Keep the current playback level or lower it. |

**Exit gate** — Save numerical reports and reference versions as CI artifacts. Require conformance before enabling a standards label. Verify gain-matched bypass and preset transitions using silence, impulses, sweeps and stereo signals.

## v1.3.9 — Real-time audio and diagnostics

**Code** — [streamer](../src/dsp/streamer/mod.rs), [transport](../src/dsp/transport.rs), [biquads](../src/dsp/biquad.rs), [visuals](../src/ui/visuals/mod.rs)

1. **Separate playback from preparation.** Decode on a cancellable worker into a bounded PCM ring. Keep whole-buffer editing separate. Move file loading out of UI event polling. Define source priority, format negotiation and recovery after starvation.
2. **Bound callback work.** Prepare coefficients and parameter banks off-thread. Exchange preallocated slots and reclaim retired buffers on the control thread. Remove the shared sample mutex from rendering. Reuse FFT scratch storage and move visualization analysis to a worker that may skip old displays without dropping audio.
3. **Account for every frame.** Preserve IPC sample rate and sequence until conversion or explicit rejection. Count requested, accepted, dropped and rendered frames. Surface listener startup failures while keeping local playback available.
4. **Publish one timestamped snapshot.** Supply actual loudness, peak, gain reduction, drift, buffer occupancy and drop counts to every view. Show unavailable for stale or absent readings. Reserve THD+N for a defined test stimulus and measurement setup. Keep listening comfort advisory and explain device assumptions.
5. **Measure the complete callback.** Start timing before parameter application. Record uncapped maximum duration, percentiles and misses. Distinguish compute time, buffer target and measured physical latency.

**Exit gate** — Repeat the 80,000-call baseline with presets 01 and 22, ten EQ bands and 64/128/256/512 frames at 48 kHz. Add rapid edits, concurrent analysis and simulated input starvation. Require zero callback allocations, frees, blocking locks and I/O during rendering. Target p99.9 below half the block duration on declared reference systems. Investigate every missed deadline. Inject a ring overflow and confirm both counters and UI reflect it.

## v1.4.0 — Maintainable application boundaries

The first extraction should follow the queue identity fix. Move one behavior at a time and retain the existing public interface until its callers migrate.

| Order | Change | Proof of completion |
|---|---|---|
| 1 | Move queue entries, sorting and transitions into a UI-independent module. Use typed commands, outcomes and errors. | Library sync no longer imports UI types. Queue tests run without a terminal. |
| 2 | Split [download selection](../src/ui/downloader/worker.rs) into policy, transfer, verification, tagging and event reporting. | Cancellation and retry tests prove no duplicate jobs, stale state or partial saves. |
| 3 | Share one update state machine between the CLI and [update modal](../src/ui/update_modal.rs). | Both interfaces handle the same failures, cancellation and rollback consistently. |
| 4 | Map keyboard and mouse input to common actions. Split large renderers by visible panel. | Equivalent actions produce the same state. Snapshot tests cover focus, resizing and Unicode. |
| 5 | Isolate OS routing and device discovery behind narrow interfaces. Document Rust/C shared-memory ownership and layout. | Test fake-device transitions and verify HAL version, size, alignment and cursor wrap on supported builds. |

- [ ] Pin the formatting toolchain and isolate mechanical changes from behavioral fixes. Baseline the 118 files with formatting differences and 132 distinct Clippy warning locations. Triage each warning and prevent new unreviewed warnings.
- [ ] Enforce dependency direction in CI. Keep pure DSP independent of UI, network, disk and device management. Extract Cargo crates only where boundaries are stable and useful.
- [ ] Replace outdated architecture and testing guidance with current Rust diagrams and contributor instructions. Clearly mark historical Python/Textual documents. Preserve release history and generate current release facts from one source.

**Exit gate** — Demonstrate that adding a sort mode or a meter requires no unrelated platform or provider changes. A clean checkout builds, formats and runs deterministic tests using the documented commands.

## v1.4.1 — Release qualification

Extend [CI](../.github/workflows/ci.yml) and [release packaging](../.github/workflows/release.yml) throughout earlier milestones. This milestone makes the following checks mandatory for the supported configurations.

| Frequency | Checks and required evidence |
|---|---|
| Every change | Regression test fails on the old behavior and passes after the fix. Use fake clocks, isolated paths and deterministic fixtures. Report failed, passed, ignored and unavailable checks separately. |
| Pull request | Linux, macOS and Windows builds and tests. Formatting, Clippy, coverage by module, generated media roundtrips, local HTTP failure fixtures and UI snapshots at 40×12, 80×24, 120×40 and 220×70. Require explicit handling of missing tools. |
| Nightly | Randomized block sizes, malformed input, rate changes, clock drift, rapid edits, queue reordering, bounded memory and long playback. Save failing seeds. Run live provider checks separately from deterministic tests. |
| Release candidate | Install all five packaged builds on clean systems. Verify manifest and signatures, upgrade from the preceding stable build, interrupt transfers, cancel, simulate low disk and denied permissions, then roll back. Confirm the prior executable, settings, playlists and profiles remain usable. |
| Hardware qualification | Exercise macOS HAL, Windows WASAPI and virtual cable, Linux PipeWire and PulseAudio. Cover built-in, USB and Bluetooth output where supported. Test unplug, sleep/wake, capture loss, restart, quit and recovery. Record two hours under load and an overnight run on each reference route. |

**Coverage goals** — Start with 90% changed executable lines in critical pure logic, with reviewed exceptions. Work toward 85% overall, 95% DSP and callback, 90% updater installation, 85% acquisition and 80% UI on comparable Linux reports. Require scenario and numerical tests even where coverage is high.

**Exit gate** — Publish the actual OS, device, sample-rate and buffer matrix with latency, CPU, memory, frame losses and recovery times. A failed update must leave a usable prior version. A failed route change must return control to a working physical output or report clear recovery steps. Document unsupported combinations and block release on unresolved data loss, incorrect playback or stranded routing.

## v1.5.0 — Onboarding and product positioning

**Proposed message** — “Tune your headphones across apps. Play and organize your music from the terminal.”

- [ ] Give first-time users a clear choice between app-only playback and system-wide tuning. Show the selected output, any helper installation, a level-matched comparison and how to restore the original route. Keep expert controls accessible.
- [ ] Distinguish playlist origin from playback source. Show the matched recording, measured properties and a way to select another match. Explain browser access, downloaded helpers and local caching.
- [ ] Present possible transcoding with confidence and supporting evidence. Validate against a labeled set of known conversions, original recordings, older masters, silence and naturally limited bandwidth. Publish false-positive and false-negative rates by category.
- [ ] Align GitHub description, topics, README, help, release notes and package descriptions. Include a real one-minute demonstration, live CI status, tested device matrix and reproducible measurement report.
- [ ] Recruit 15 new users, five per OS. Observe clean installation, track playback, output choice, EQ comparison, source identification and route restoration without coaching. Record installation time separately. Ask about repeat use after a week.

**Exit gate** — Aim for at least 13 of 15 participants completing the core playback and tuning workflow unaided within three minutes after installation, and all 15 restoring sound. Investigate every failure and repeat with fresh participants after fixes. Treat this as a usability check. Validate broader demand separately.

## Release decision

For each milestone, attach the commit, checks run, measured results, unresolved limitations and rollback procedure to the release candidate. Append new user-facing notes while retaining existing ones. If a gate fails, defer the affected capability or revert its change and rerun the relevant checks. Close the milestone only when published claims match the behavior users can verify.
