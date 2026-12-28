# Orchestria v1.5.2 — Audio engine and playback reliability

**Implementation plan** · 28 December 2026 · Based on [v1.5.1 at 1dae311](https://github.com/abdullah-binmadhi/Orchestria/tree/1dae311)

A listener should be able to play through a long session, change sample rates and switch tracks rapidly while the terminal stays responsive and always identifies the audio being played.

This patch addresses six specific failure modes. Keep the existing workspaces, shortcuts, presets, audio quality modes, saved data, platform integrations and update history. Defer a general playback coordinator redesign, new features and unrelated refactoring to v1.6.0 planning.

[Evidence](#1-evidence-and-priorities) · [Delivery order](#2-delivery-order) · [Audio](#3-real-time-audio) · [Playback](#4-playback-and-ui) · [Verification](#5-verification-and-ci) · [Release](#6-release-decision)

## 1. Evidence and priorities

The [original plan](ORCHESTRIA_IMPLEMENTATION_PLAN.md) sets long-term goals. The [qualification matrix](QUALIFICATION_MATRIX.md) records earlier results. The [Phase 1 baseline](ORCHESTRIA_V1.5.2_BASELINE.md) records the fixture commands, raw counters, event traces and snapshot safety analysis. P0 fixes address reproduced failures. P1 work closes related gaps before release.

| ID | Priority | Evidence on the baseline | Required outcome |
|---|---|---|---|
| A1 | P0 | Equal-rate simulated capture repeatedly underruns even when every write succeeds. | Sustained output with zero unexpected underruns and bounded recovery. |
| A2 | P0 | Changing the nominal ratio from 1× to 2× allocates 525,312 bytes in the reader. Returning to 1× frees the bank. | No callback heap activity during configuration changes. |
| B1 | P0 | In 3/3 runs the downloader displayed A while the player reported B. | Superseded requests cannot alter playback or its presentation. |
| A3 | P1 | The shared snapshot API permits multiple writers despite a single-writer safety assumption. | Enforce exclusive mutation and prove safe slot reuse. |
| B2 | P1 | Library and streaming code can consume the same completion flag. | Only the owning session handles each end-of-track event. |
| B3 | P1 | Two streaming paths perform synchronous whole-file loading on the UI thread. | Cached and newly resolved playback both keep input and rendering responsive. |

A1 and A2 were measured offline on Linux ARM64. Underrun counters alone cannot establish audible dropouts. B1 demonstrated stale metadata. Whether stale audio can also be published needs a separate test. The final three rows are code-review findings. Record a failing test, a model counterexample or a documented safety argument before changing each path.

## 2. Delivery order

| Step | Change set | Dependency | Evidence to attach |
|---|---|---|---|
| 1 | Capture the baseline and add deterministic fixtures | Clean v1.5.1 checkout | [Baseline results and replay instructions](ORCHESTRIA_V1.5.2_BASELINE.md) |
| 2 | A1 · Fix priming, fill control and recovery | Step 1 | [Phase 2 results and latency deltas](ORCHESTRIA_V1.5.2_PHASE2.md) |
| 3 | A2 · Move filter preparation and retirement off the callback | Step 1, rerun A1 after integration | [Phase 3 results, allocation and spectrum reports](ORCHESTRIA_V1.5.2_PHASE3.md) |
| 4 | A3 · Enforce safe metrics publication | Step 1 | [Phase 4 results, model checker and compile-fail tests](ORCHESTRIA_V1.5.2_PHASE4.md) |
| 5 | B1 + B2 · Associate loads and completion with their session | Step 1, independent of DSP work | [Phase 5 results, 10k switch trace and completion matrix](ORCHESTRIA_V1.5.2_PHASE5.md) |
| 6 | B3 · Move both streaming paths to bounded background work | Step 5 | [Phase 6 results, slow-decoder, cancellation and resource tests](ORCHESTRIA_V1.5.2_PHASE6.md) |
| 7 | Qualify the integrated candidate and prepare release notes | Steps 2–6 | [Phase 7 results, CI gates, and audit](ORCHESTRIA_V1.5.2_PHASE7.md) (hardware sessions skipped / pending) |

Pair each fix with its regression test in the same reviewable change. Demonstrate failure against the baseline before applying the fix. Keep the default branch green. Use generated local media, temporary configuration and cache directories, isolated sockets and explicit synchronization barriers. Tests must run from a clean checkout without the original audit bundle or live providers.

## 3. Real-time audio

### A1 · Prevent repeated underflow at small buffer targets

**Start in** [servo.rs](../src/dsp/servo.rs) and [realtime_callback.rs](../tests/realtime_callback.rs).

Recreate a 32,768-frame ring at a nominal 1× ratio. Prefill as indicated, then write one stereo block of constant 0.25 samples immediately before each equal-sized read. Assert that every write succeeds. Run 10,000 iterations per row without injected starvation.

| Requested target | Block frames | Prefill frames | First underrun on v1.5.1 | Baseline events | Required events |
|---:|---:|---:|---:|---:|---:|
| 512 | 512 | 0 | 1 | 10,000 | 0 |
| 512 | 512 | 1,024 | 1,156 | 8,845 | 0 |
| 1,024 | 512 | 0 | None | 0 | 0 |
| 1,024 | 1,024 | 0 | 1 | 10,000 | 0 |

The reader consumes 16 input frames to initialize history. The second row shows why an extra startup fill alone is insufficient. The controller must also maintain enough input for subsequent reads.

- [x] Express demand in **input frames**. Bound consumption using output block length, fractional phase, input/output ratio and maximum permitted positive drift correction. Add history only when priming. Test the bound against measured consumption.
- [x] Keep the requested cushion separate from the effective minimum. Use consistent occupancy sampling in priming, drift control, trimming, reset and automatic cushion changes. Report both targets and their latency cost in milliseconds.
- [x] Handle capacity limits explicitly. If the minimum cannot fit, reject the configuration during setup or use a tested bounded fallback. Never wait forever for an unreachable watermark.
- [x] Exercise 64, 128, 256, 512 and 1,024 frames, odd and alternating sizes, both resampling modes, reset, trim, silence and ±0.5% input clock drift. Supply input proportional to the nominal ratio for unequal rates. Track accepted, dropped, consumed and buffered frames.
- [x] Split steady input and deliberate starvation into separate scenarios. Log the first failing callback with occupancy, phase, requested and effective targets, ratio and output energy.

**Pass when** every table row produces real audio with zero drops and zero underruns. With fixed writes of B frames and a declared startup watermark W, output must start by read `max(1, ceil((W − prefill) / B))`. Verify the settled signal against the fixture and repeat with a changing waveform to detect frozen output. After deliberate starvation, resume on the first read with sufficient input, complete the configured fade and sustain 1,000 further healthy reads. Fail on any subsequent unexpected underrun. Review every increase in startup or steady-state latency before merging.

### A2 · Keep rate transitions off the audio heap

**Start in** [servo.rs](../src/dsp/servo.rs), [resampler.rs](../src/dsp/resampler.rs) and the [output callback](../src/dsp/streamer/callback.rs).

At 48 kHz a 256-frame callback has 5.33 ms. Some baseline transitions exceeded this period. Measure allocator activity separately from wall-clock timing to distinguish deterministic failures from host scheduling noise.

- [x] Trace every ratio setter and reset path. Build and validate the filter on a control worker. Publish one immutable configuration containing its generation, nominal ratio, mode and matching bank.
- [x] Use bounded, preallocated handoff and retirement storage. At a block boundary adopt at most one complete configuration. Reserve retirement space before swapping. Return old banks to the worker for destruction, including the last reference.
- [x] Coalesce superseded requests off-thread. If preparation stalls or retirement is full, retain the current valid pair while its input format remains valid. If the source has already changed format, fade to silence and re-prime with the matching bank. Surface preparation failures outside the callback.
- [x] Test 1× → 2× → 1× repeatedly, 44.1 ↔ 48 kHz, mode changes, rapid reversals, full queues, worker shutdown and device reset. Force each transition during allocator measurement and verify the applied generation and output spectrum.

**Pass when** allocation, reallocation and free counts are each zero on the callback thread through every transition. No callback path may block, perform I/O, build coefficients or retry indefinitely. Confirm that retired memory returns to a bounded steady state, the newest valid configuration takes effect and [audio accuracy](../tests/audio_accuracy.rs) stays within existing tolerances.

### A3 · Make snapshot publication safe by construction

**Start in** [callback_metrics.rs](../src/dsp/callback_metrics.rs).

- [x] Inventory publishers and readers across stream creation, restart and teardown. Prefer a unique, non-cloneable writer requiring mutable access. If writers must overlap, reserve slots atomically and skip publication when none is available.
- [x] Document the synchronization argument beside each unsafe implementation. A writer must exclude readers for the entire mutation. A delayed reader must establish ownership before accessing a slot, even when the active index cycles back.
- [x] Model a paused reader, overlapping publication, slot reuse and teardown with a small concurrency model such as Loom. Include a compile-fail test for forbidden writer sharing if using unique ownership.

**Pass when** a reader observes only complete snapshots, publication stays bounded with all spare slots busy and the optimized callback suite still passes. Stress tests supplement the safety argument.

## 4. Playback and UI

### B1 · Reject superseded playback results

**Start in** [player.rs](../src/dsp/player.rs) and [downloader events](../src/ui/downloader/worker/events.rs).

Generate distinguishable WAV files A and B. Start A asynchronously and wait for its success to be queued without polling it. Load B synchronously, then poll the downloader. Compare engine metadata, rendered samples, selected track, artwork identity and status text. Repeat with A failing late.

- [x] Reuse the player's decode generation. Track playback owner and session separately from queue position. Keep the existing queue generation, entry ID and operation ID checks for resolver work.
- [x] Define the instant a replacement becomes authoritative. Serialize validation and publication so an old worker cannot overwrite samples, metadata, loading state or errors between a generation check and a write.
- [x] Revalidate queued results at consumption. Discard stale items without starving the current result. Bound work per UI tick and prevent stale events filling the queue indefinitely.
- [x] Specify how stop, clear, seek, restart, synchronous replacement and cancellation invalidate pending operations. Preserve the user's pause state across asynchronous completion.

**Pass when** 10,000 seeded switch operations accept zero stale successes or failures. Include A → B → A with identical paths, duplicate queue entries, out-of-order completion and cancellation just before publication. Count requested, cancelled, completed and accepted operations separately. Always assert that the final valid request completes.

### B2 · Deliver completion exactly once to the playback owner

**Start in** [app polling](../src/ui/app/mod.rs) and the [streaming worker](../src/ui/streaming_hub/worker.rs).

Replace competing consumption of the shared finished flag with a single dispatch point. Associate end-of-track with the session that produced the final frames. Capture identity at the source so a delayed event cannot inherit a newer owner. Keep callback signaling bounded and allocation-free. A workspace focus change must leave playback ownership intact.

| Sequence | Required result |
|---|---|
| Library album → stream → end of stream | Stream advances once. Library position stays unchanged. |
| Stream → library → delayed stream end | Library keeps playing. Old stream cannot advance. |
| Track finishes while another workspace has focus | Original owner handles completion exactly once. |
| Seek → cancel → replacement → old end | Replacement retains position and state. |
| Repeat one, repeat all, final item, empty queue | Each mode follows its existing policy without double advancement. |
| Stop at the last frame or duplicate completion | No unintended restart or second advancement. |

**Pass when** every row succeeds with reversed polling order and repeated polling. Retain the existing 131-frame partial-tail regression.

### B3 · Keep decoding out of UI polling

**Start in** both the cache-hit and resolved-play branches of [worker.rs](../src/ui/streaming_hub/worker.rs).

- [x] Route both branches through the same asynchronous request path. Evaluate the existing streaming decoder first. Verify seek, single-track repeat, restart, duration and DSP behavior before replacing whole-file playback.
- [x] Move expensive media probing and file preparation off the UI thread. Limit concurrent workers and buffered audio. Cancel obsolete decoders, close pipes and reap child processes outside the UI loop.
- [x] Show loading until the matching request is ready. Mark the queue item playing and prefetch its successor only after accepted playback. Prefetch may populate the cache but must never start playback.
- [x] Treat cancellation, corrupt cache, missing files and decoder failure separately. Preserve user files. Restrict cleanup to confirmed application-owned cache entries and prevent stale errors from deleting newer results.

**Pass when** a decoder held behind a barrier cannot prevent input, redraw, cancellation or selection of B. Release the barrier only after those actions complete. Use a watchdog to fail a deadlock. Repeat with a large 96 kHz FLAC, a truncated file and a missing decoder. Record maximum UI tick time, buffered frames, worker count and peak memory. Verify that resources return to the configured bounds after cancellation.

## 5. Verification and CI

### Run the existing checks first

Use a disposable user profile with the repository's build dependencies, FFmpeg, FFprobe, cargo-llvm-cov and llvm-tools-preview installed. Run from the repository root. These commands exercise the current suites. Add the scenarios above to those suites or explicitly register new test targets in CI.

```bash
set -euo pipefail
bash scripts/check_architecture.sh
bash scripts/check_clippy_baseline.sh
cargo check --locked --all-targets
ORCHESTRIA_REQUIRE_FFMPEG=1 cargo test --locked -- --test-threads=1
cargo test --release --locked --test realtime_callback -- --test-threads=1
cargo test --release --locked --test nightly_stress -- --test-threads=1
ORCHESTRIA_REQUIRE_COVERAGE=1 bash scripts/report_coverage.sh
```

### Make regressions visible

| Lane | Required change | Failure policy |
|---|---|---|
| [CI](../.github/workflows/ci.yml) | Run deterministic A1–A3 and B1–B3 checks, including optimized allocation tests. Retain strict lint and platform jobs. | Fail on any invariant violation, missing required report or skipped required scenario. |
| [Nightly](../.github/workflows/nightly.yml) | Run extended seeded transitions, delayed consumers and sustained drift. Save the failing seed and first divergent event. | Investigate failures on the candidate SHA. Keep provider availability separate from offline results. |
| Controlled performance host | Repeat the optimized 80,000-callback suite with the same presets and blocks. Add a separate rate-transition workload. | Preserve p99.9 below half a block period and zero missed deadlines. Record host load and all attempts. |
| [Release](../.github/workflows/release.yml) | Require the updated reusable CI workflow before building. Keep report artifacts separate from release payloads. | Block stable tagging until the candidate evidence below is complete. |

The audit recorded 7,477 events in each 512-frame benchmark row with two injected starvation windows. Record the exact callback ranges for injection, depletion and bounded recovery. Require actual depletion in the fault test and zero unexpected underflows elsewhere. Keep per-row raw totals so changes in classification remain visible.

For each run retain the commit SHA, OS, architecture, compiler, build profile, fixture seed, device or simulated source, block size, rates, effective buffer, command, result and report link. Upload reports even on failure. Capture callback data in fixed-size storage and format it off-thread.

### Coverage milestones

Measure the candidate and v1.5.1 with [the same script](../scripts/report_coverage.sh) and toolchain. The historical Linux figures below include inline tests and come from [ea2aa06](QUALIFICATION_MATRIX.md#24-coverage-targets-vs-current-status).

| Area | Historical | v1.5.2 target | Longer-term goal |
|---|---:|---:|---:|
| Application | 62.10% | 75% | 85% |
| DSP | 77.60% | 90% | 95% |
| Audio callback | 57.09% | 95% | 95% |
| Download worker | 32.16% | 80% | 85% |

Require a report and tests for every failure mode. Treat the percentages as improvement targets. Explain shortfalls with uncovered paths and follow-up work. A high aggregate score cannot waive a failed playback test.

### Physical qualification

Use [hardware_qualify.sh](../scripts/hardware_qualify.sh) in `quick`, `load-2h` and `overnight` modes for supporting workload reports. The script repeats software suites. Run a real stream separately for the full duration and record device counters, playback progress and routing state in the [qualification matrix](QUALIFICATION_MATRIX.md).

- [ ] **Two-hour active session.** Exercise system capture and file playback, large tracks, rapid switching, rate changes, USB or Bluetooth reconnect and sleep/wake. Timestamp deliberate interruptions. Verify correct recovery, owner and metadata after each action.
- [ ] **Eight-hour uninterrupted session.** Use a known repeating playlist or continuous test source. Sample memory, worker count, playback position and underruns at fixed intervals. Check for stalls, silent output, unexpected restarts and sustained resource growth.
- [ ] **Exit and recovery.** Verify the original device and routing after normal exit, forced termination and relaunch. Check that saved playlists, settings and gear profiles remain intact.

Record OS, backend, device, driver, candidate SHA, elapsed time, observed interruptions and evidence for each reference setup. Mark missing runs pending. Require both duration tests on a physical reference setup before tagging and identify every untested platform explicitly.

## 6. Release decision

**Hold the release** for stale playback, wrong queue advancement, unexpected steady-state underruns, callback heap activity, unresolved snapshot safety, UI deadlock, data loss, stranded routing or missing required evidence.

### Before tagging

- [ ] Attach the six work-item results, optimized reports, coverage comparison and hardware records to one candidate SHA. Recheck affected evidence after any change.
- [ ] Align Cargo manifest and lockfile, README badge, installer and formula versions. Prepend verified user-facing changes to [the updater notes](../src/harvest/updater/notes.rs). Preserve v1.5.1 and older entries.
- [ ] Verify the rolling build triggered by pushing `main`. Require all five archives for Linux x86_64 and ARM64, macOS Intel and Apple Silicon, and Windows x86_64. Run native smoke tests where architectures match. Label cross-architecture payload checks accurately.
- [ ] Exercise clean installation, update from v1.5.1 and rollback using isolated profiles. Compare settings and playlists before and after. Record the decision below before creating the new stable tag.

### After tagging

- [ ] Verify that `v1.5.2` points to the qualified SHA. Check all five published downloads against SHA256SUMS and verify the Minisign signature using the trusted public key.
- [ ] Confirm the stable release notes, update selection and Homebrew tap version and checksums. Follow the [release lifecycle](RELEASE_AND_UPDATE_LIFECYCLE.md) for distribution checks.
- [ ] If verification fails, stop promotion, identify affected downloads and direct users to the last verified release. Preserve existing tags. Publish a corrected patch after requalification.

### Sign-off record

| Field | Candidate record |
|---|---|
| Candidate SHA and reviewer | `1dae311+dirty` (uncommitted working tree; pending commit & CI run) |
| A1 / A2 / A3 evidence | [Phase 2](ORCHESTRIA_V1.5.2_PHASE2.md) · [Phase 3](ORCHESTRIA_V1.5.2_PHASE3.md) · [Phase 4](ORCHESTRIA_V1.5.2_PHASE4.md) · [Phase 7 audit fixes](ORCHESTRIA_V1.5.2_PHASE7.md) |
| B1 / B2 / B3 evidence | [Phase 5](ORCHESTRIA_V1.5.2_PHASE5.md) · [Phase 6](ORCHESTRIA_V1.5.2_PHASE6.md) · [Phase 7 audit fixes](ORCHESTRIA_V1.5.2_PHASE7.md) |
| CI, nightly and coverage links | Workflows hardened in [Phase 7](ORCHESTRIA_V1.5.2_PHASE7.md); local `548/0/2`, `146/147`, release RT `8/8` (`0/0/0`), extended stress `4/4`; CI run & `cargo-llvm-cov` candidate report pending |
| Two-hour and overnight device records | Skipped by user request / **Pending** (not yet run on physical hardware) |
| Rolling artifacts, install and rollback results | Pending (versions not yet bumped; uncommitted) |
| Remaining limitations and untested configurations | Deferred Low/pre-existing notes listed in [Phase 7 §2](ORCHESTRIA_V1.5.2_PHASE7.md#deferred-low--pre-existing-observations-out-of-scope-for-v152); all physical OS/device routes untested |
| Stable tag decision and date | **Pending review** (no commit/tag created) |
| Published assets, signature and tap verification | Pending publication |
