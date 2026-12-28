# Orchestria v1.5.2 — Phase 2 · Steady playback and recovery

**28 December 2026** · [Implementation plan](ORCHESTRIA_V1.5.2_IMPLEMENTATION_PLAN.md) · [Phase 1 baseline](ORCHESTRIA_V1.5.2_BASELINE.md)

The local A1 change on top of v1.5.1 (`1dae311`) eliminated unexpected underruns in all four baseline cases. Two cases now wait for one extra write before starting. At 48 kHz the effective pre-read target rises by 0.438 ms for a 512-frame block and 0.542 ms for a 1,024-frame block when the requested cushion equals the block size.

## Steady input

Each row uses 10,000 writes and reads at 1× with a 32,768-frame ring. The [callback fixture](../tests/realtime_callback.rs) repeats the matrix with constant 0.25 stereo samples and a continuous tone with opposite channel polarity. Each write succeeded. Every rendered constant sample was within 0.001 of the expected amplitude. The tone crossed both amplitude thresholds on every settled block and stayed continuous at block boundaries.

| Requested | Block | Prefill | Watermark | First read before → after | Underruns before → after | Effective | Added target time |
|---:|---:|---:|---:|:---|:---|---:|---:|
| 512 | 512 | 0 | 549 | 1 → 2 | 10,000 → 0 | 533 | 0.438 ms |
| 512 | 512 | 1,024 | 549 | 1 → 1 | 8,845 → 0 | 533 | 0.438 ms |
| 1,024 | 512 | 0 | 1,024 | 2 → 2 | 0 → 0 | 1,024 | 0 ms |
| 1,024 | 1,024 | 0 | 1,065 | 1 → 2 | 10,000 → 0 | 1,050 | 0.542 ms |

The first read is the first callback with audio, counting from one. The two delayed starts add 10.667 ms and 21.333 ms respectively at the simulated write cadence. The first write alone previously ran out of real input. The new startup watermark includes the history cost and leaves room for the controller to follow a slower input clock. A prefill of 1,024 frames already covers that cost. The 1,024-frame target with 512-frame blocks retains its original two-write startup.

| Requested / block / prefill | Accepted | Dropped | Consumed | Buffered after final read | Rendered |
|:---|---:|---:|---:|---:|---:|
| 512 / 512 / 0 | 5,120,000 | 0 | 5,119,979 | 21 | 5,119,488 |
| 512 / 512 / 1,024 | 5,121,024 | 0 | 5,121,003 | 21 | 5,120,000 |
| 1,024 / 512 / 0 | 5,120,000 | 0 | 5,119,486 | 514 | 5,119,488 |
| 1,024 / 1,024 / 0 | 10,240,000 | 0 | 10,239,975 | 25 | 10,238,976 |

The last column counts servo output, excluding startup silence. Accepted input equals the sum of measured consumption and the frames still buffered. The final fill is sampled after output. The UI displays the earlier control sample so the fill and the effective target refer to the same instant.

## Demand and control

The [servo](../src/dsp/servo.rs) consumes pending whole input frames before each output sample and advances phase after it. For a block of B output frames, pending phase P and nominal input to output ratio R, the maximum step S is R × 1.008. The test checks actual input pops against `ceil(P + (B − 1) × S)` on each read. Priming starts at zero phase and adds up to 16 input frames for history.

The steady minimum is the larger of the phase bound and `ceil(B × S)`, plus a 16-frame reserve. The effective target is the larger of the requested cushion and this minimum, capped at ring capacity. Startup uses the larger of the request and the minimum plus 16 history frames, with the same capacity cap. The whole-block term keeps the set point stable as fractional phase changes. Near the minimum the controller progressively slows consumption, up to 8,000 ppm, as the reserve shrinks.

The [latency calculation](../src/dsp/streamer/health.rs) uses the input rate for both ring targets and the output rate for the hardware buffer. The additional time above is a buffer target delta. Physical latency requires a loopback measurement.

Reset and trim use the same target. A healthy reset keeps interpolation history. Small live excesses settle through the controller so a reset does not introduce a fade. Larger live trims retain enough data for the 128-frame crossfade and fresh history. Automatic cushion steps change the request while the block minimum continues to apply.

When a full ring has insufficient space for the usual reserve, the reader uses the nominal rate on startup and full reads and can pad history with the first input sample. The tests cover capacities from 1 to 256 frames with 128-frame output blocks. A ring that cannot hold even one block renders the available input and conceals the missing tail. It can start again when full. A zero-capacity ring has no input to render.

## Drift and recovery

Both resampling settings ran with ±0.5% input clock drift for 2,000 reads each at 64, 128, 256, 257, 512 and 1,024 frames and the repeating sequence 127, 1,024, 65, 509. The unequal-rate cases ran 512 reads each at 44.1 → 48, 48 → 44.1 and 96 → 48 kHz using 127, 256 and 129 frames. The source carries fractional input across writes. All cases passed with zero drops and zero underruns. A separate 1,000-read silence test used alternating 65 and 511 frames.

The fault fixture primes a constant signal, withholds all writes for 20 reads and verifies exactly one depletion event. It then supplies one frame less than the watermark, checks that the reader waits, and adds the final frame. Output resumes immediately. Both channels follow the 128-frame gain ramp and remain at full level through 1,000 more healthy reads.

| Block | First depleted read after writes stop | Watermark | Accepted | Consumed | Buffered | Events |
|---:|---:|---:|---:|---:|---:|---:|
| 64 | 7 | 512 | 65,024 | 64,590 | 434 | 1 |
| 128 | 3 | 512 | 129,024 | 128,653 | 371 | 1 |
| 256 | 1 | 512 | 257,024 | 256,779 | 245 | 1 |
| 512 | 1 | 549 | 513,098 | 513,076 | 22 | 1 |
| 1,024 | 1 | 1,065 | 1,026,130 | 1,026,104 | 26 | 1 |

## Verification

The tests used simulated capture on Linux ARM64 with Rust 1.100.0 and the same profile and toolchain as the baseline. The optimized benchmark measures 80,000 callbacks, with 200 warmup calls per cell. Zero-based starvation windows are 2,000–2,019 and 6,000–6,019. The fixture checks every write and rejects unexpected events, including during warmup.

| Preset | Block | Effective | Depletion calls | Events before → after | p99.9 (µs) | Max (µs) |
|---:|---:|---:|:---|:---|---:|---:|
| 01 | 64 | 512 | 2007, 6007 | 2 → 2 | 52 | 60.1 |
| 01 | 128 | 512 | 2003, 6002 | 2 → 2 | 50 | 53.1 |
| 01 | 256 | 512 | 2000, 6000 | 2 → 2 | 72 | 78.3 |
| 01 | 512 | 533 | 2000, 6000 | 7,477 → 2 | 120 | 132.2 |
| 22 | 64 | 512 | 2007, 6007 | 2 → 2 | 38 | 42.4 |
| 22 | 128 | 512 | 2003, 6002 | 2 → 2 | 56 | 62.6 |
| 22 | 256 | 512 | 2000, 6000 | 2 → 2 | 82 | 119.9 |
| 22 | 512 | 533 | 2000, 6000 | 7,477 → 2 | 148 | 158.6 |

The first refill calls were 2,020 and 6,020. Each cell recorded exactly two deliberate events, zero dropped frames, zero allocations, frees or reallocations and zero missed deadlines. All p99.9 values stayed below half the block period. The table shows the isolated final run with host load averages of 1.99, 2.70 and 2.45 at completion. The first run, before aligning fill telemetry, peaked at 148 µs p99.9. The second ran alongside the debug suite and peaked at 278 µs p99.9. Both passed the same timing and event checks.

The full debug suite passed 528 tests. Six opt-in tests were skipped, including two live-provider tests and the four remaining Phase 1 probes. The optimized callback suite passed seven active tests and the optimized stress suite passed four. Architecture checks, all-target compilation, strict Clippy, the 147-warning baseline and formatting of the changed files passed.

### Reproduce

Use a disposable profile with FFmpeg, FFprobe, local Unix socket access and loopback available. Run from the repository root. Keep the optimized timing run separate from other workloads. The stress suite uses the default seed `0x02CE5781A1415EED`.

```bash
bash scripts/check_architecture.sh
cargo check --locked --all-targets
bash scripts/check_clippy_baseline.sh
ORCHESTRIA_REQUIRE_FFMPEG=1 cargo test --locked -- --test-threads=1
ORCHESTRIA_RT_REPORT_DIR=target/phase2-rt cargo test --release --locked --test realtime_callback -- --test-threads=1 --nocapture
cargo test --release --locked --test nightly_stress -- --test-threads=1
```

Phase 3 covers allocation during rate transitions. The steady-rate runs set each nominal ratio before starting the measured reads.
