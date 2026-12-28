# Orchestria v1.5.2 — Phase 1 baseline

**28 December 2026** · [Implementation plan](ORCHESTRIA_V1.5.2_IMPLEMENTATION_PLAN.md) · [v1.5.1 source](https://github.com/abdullah-binmadhi/Orchestria/tree/1dae3115f0048e509643cbf6a4cd7d3329bb593f)

The five executable probes reproduced the five observed failures on v1.5.1. A3 has a documented counterexample. The [Phase 2 results](ORCHESTRIA_V1.5.2_PHASE2.md) cover A1, now a required test. The other four probes remain opt-in. Each test asserts the intended behavior, so a passing run after a fix means the failure has stopped reproducing.

## Reproduce the baseline

The existing suites ran from a clean export of `1dae3115f0048e509643cbf6a4cd7d3329bb593f`. The probes ran with the test-only changes in this checkout. The host was Arch Linux ARM, kernel 7.3.7-1-1-ARCH, aarch64, with Rust and Cargo 1.100.0, LLVM 23.1.5, cargo-llvm-cov 0.9.4 and FFmpeg 9.1. Audio came from simulated input and generated files. No physical audio hardware or live providers were involved in the probes.

Run the [existing checks](ORCHESTRIA_V1.5.2_IMPLEMENTATION_PLAN.md#run-the-existing-checks-first) in a disposable profile with local socket access. Run the following commands individually from the repository root with the original Phase 1 fixtures. Both return exit code 101 on the baseline. Compare the individual assertion messages and traces below to distinguish the expected failures from build errors or watchdog timeouts.

```bash
cargo test --release --locked --test realtime_callback -- phase1_ --ignored --nocapture --test-threads=1
cargo test --locked --lib phase1_ --ignored --nocapture --test-threads=1
```

The probes use fixed inputs and explicit event ordering. The existing stress suite uses base seed `0x02CE5781A1415EED`. Its four scenario seeds in execution order were `202195247546064620`, `202195247546064623`, `202195247546064622` and `202195247546064617`.

## A1 · Steady input

The [audio fixture](../tests/realtime_callback.rs) writes constant stereo samples of 0.25 into a 32,768-frame ring at 1×. Each of 10,000 calls writes one full block before reading. Prefill counts toward accepted input. Consumed frames equal accepted frames minus final occupancy. The final error is the largest absolute deviation from 0.25 in either channel of the last block.

| Target | Block | Prefill | First audio | First underrun | Fill before failure | Events | Accepted | Dropped | Consumed | Buffered | Rendered | Final error |
|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| 512 | 512 | 0 | 1 | 1 | 512 | 10,000 | 5,120,000 | 0 | 5,120,000 | 0 | 5,120,000 | 0.248047 |
| 512 | 512 | 1,024 | 1 | 1,156 | 512 | 8,845 | 5,121,024 | 0 | 5,121,024 | 0 | 5,120,000 | 0.248047 |
| 1,024 | 512 | 0 | 2 | — | — | 0 | 5,120,000 | 0 | 5,119,486 | 514 | 5,119,488 | 0.000000015 |
| 1,024 | 1,024 | 0 | 1 | 1 | 1,024 | 10,000 | 10,240,000 | 0 | 10,240,000 | 0 | 10,240,000 | 0.248047 |

The 16-frame history consumes part of the available input before the first block. Extra prefill delays the first failure to call 1,156. The counters describe simulated reads and cannot establish audible dropout rates on hardware.

## A2 · Rate transitions

The same test target measures thread-local heap traffic around each 256-frame read. The ring begins with 8,192 frames and a target of 2,048. The ratio setter runs outside the measured section. At 48 kHz the block period is 5,333 µs. Timing includes the measurement guard and varies by host load.

| Call | Ratio | Allocations | Frees | Reallocations | Bytes allocated | Bytes freed |
|---:|---:|---:|---:|---:|---:|---:|
| 0 | 1× | 0 | 0 | 0 | 0 | 0 |
| 1 | 2× | 1 | 0 | 0 | 525,312 | 0 |
| 2 | 2× | 0 | 0 | 0 | 0 | 0 |
| 3 | 1× | 0 | 1 | 0 | 0 | 525,312 |
| 4 | 1× | 0 | 0 | 0 | 0 | 0 |
| 5 | 2× | 1 | 0 | 0 | 525,312 | 0 |
| 6 | 1× | 0 | 1 | 0 | 0 | 525,312 |

The assertion reports calls 1, 3, 5 and 6. The optimized read times in call order were 13, 12,921, 203, 11, 9, 11,304 and 11 µs. Both switches to 2× exceeded the block period. The steady reads serve as controls. The existing callback benchmark holds the ratio fixed and therefore misses this heap activity.

## A3 · Snapshot safety counterexample

In [LockFreeSnapshot::publish](../src/dsp/callback_metrics.rs#L269), two callers can share the same snapshot through `Arc` because the type implements `Sync` and publication takes `&self`. Consider the following order with `T = [u64; 8]`, active slot 0 and all reader counts zero.

| Step | Writer A | Writer B |
|---:|---|---|
| 1 | Reads active slot 0 | Reads active slot 0 |
| 2 | Selects slot 1 and sees zero readers | Selects slot 1 and sees zero readers |
| 3 | Writes its value into slot 1 | Writes a different value into slot 1 |
| 4 | Publishes slot 1 with release ordering | Publishes slot 1 with release ordering |

Both checks are loads. Neither reserves the slot. The two writes to the same `UnsafeCell` lack a happens-before relationship, and the later release stores cannot order those writes against each other. The safe API therefore permits a data race. This argument requires no weak-memory effects. The investigation stopped at the counterexample to avoid executing undefined behavior. Production writer overlap remains unverified.

## Playback event traces

The [playback fixtures](../src/ui/phase1_baseline.rs) use generated 48 kHz stereo PCM WAV files in per-test directories. The [test helpers](../src/dsp/player.rs#L1841) observe queued results under the queue lock and use a channel gate for synchronous decoding. Watchdogs bound waits at ten seconds. The tests run without a provider or an audio device.

| Probe | Ordered events | Observed result |
|---|---|---|
| B1 success | Queue A success at generation 1 → synchronously load and play B → poll downloader → read 256 frames | Engine B, selected A.wav, status `Playing: 'A'` |
| B1 error | Queue missing-file error at generation 1 → synchronously load and play B → poll downloader → read 256 frames | Engine B, selected B.wav, status `Failed to load '…/missing.wav': File does not exist` |
| B2 | Play album A → switch to cached stream in repeat-one mode → read 131 frames and 125 zero frames → poll library first, then hub | Library consumed the completion and advanced from (0, 0) to (0, 1). The hub missed the repeat. |
| B3 cached | Select local queue item → hold decoder at entry → inspect UI thread → release | Decoder ran on the UI thread. The call was still pending while held. |
| B3 resolved | Deliver authorized local play result → poll hub → hold decoder at entry → inspect UI thread → release | Decoder ran on the UI thread. The call was still pending while held. |

Four consecutive runs produced the same playback outcomes. For both B1 cases all 256 frames matched B at the player's configured volume. The source amplitude was −0.25 per channel and the observed output was −0.125 at 50% volume. This establishes stale presentation in the tested order. A worker publishing after cancellation requires its own test in Step 5.

## Existing checks

Architecture, all-target compilation and Clippy passed with 147 warning locations against the existing ceiling of 147. The clean debug run passed 522 tests and ignored two live-provider cases. The first sandbox attempt denied Unix and loopback socket access. Both affected IPC tests passed in the isolated rerun with socket access. The fixture checkout also passed the strict CI lint and the existing asynchronous WAV test.

The optimized callback and nightly stress suites passed four tests each. The 80,000-call benchmark used a 512-frame target at 48 kHz and deliberately withheld input on calls 2,000–2,019 and 6,000–6,019, counting from zero. Each cell ran 200 warmup calls followed by 10,000 measured calls. Underrun totals include warmup. Every optimized cell recorded zero allocations, frees, reallocations and missed deadlines.

| Preset | Block frames | Budget (µs) | p99.9 (µs) | Maximum (µs) | Underrun events |
|---:|---:|---:|---:|---:|---:|
| 01 | 64 | 1,333.3 | 48 | 51.8 | 2 |
| 01 | 128 | 2,666.7 | 70 | 726.9 | 2 |
| 01 | 256 | 5,333.3 | 74 | 78.8 | 2 |
| 01 | 512 | 10,666.7 | 118 | 135.6 | 7,477 |
| 22 | 64 | 1,333.3 | 44 | 57.9 | 2 |
| 22 | 128 | 2,666.7 | 64 | 90.3 | 2 |
| 22 | 256 | 5,333.3 | 88 | 101.3 | 2 |
| 22 | 512 | 10,666.7 | 148 | 160.4 | 7,477 |

The debug benchmark recorded one missed deadline for preset 01 and three for preset 22, all at 512 frames. Deadline assertions apply to optimized builds. Both profiles recorded the same underrun totals. The existing benchmark checks timing and heap activity. A1 isolates the unexpected events with uninterrupted writes.

## Line coverage

The [coverage script](../scripts/report_coverage.sh) completed on the clean v1.5.1 export. It counts inline tests and excludes standalone test files and modules named `tests.rs`. Use these measurements for the candidate comparison with the same toolchain and host. The historical figures in the plan come from an earlier revision.

| Area | Covered lines | Total lines | Baseline | v1.5.2 target |
|---|---:|---:|---:|---:|
| Application | 42,004 | 67,254 | 62.46% | 75% |
| DSP | 11,020 | 13,965 | 78.91% | 90% |
| Audio callback | 118 | 268 | 44.03% | 95% |
| Download worker | 624 | 1,940 | 32.16% | 80% |
