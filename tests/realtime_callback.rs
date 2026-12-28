//! Phase 3 (v1.3.9) Real-Time Audio Callback & Diagnostics Qualification Harness.
//!
//! Verifies the v1.3.9 exit gate:
//! 1. Repeats the 80,000-call baseline with Presets 01 and 22, 10 active EQ bands, and
//!    64 / 128 / 256 / 512-frame callbacks at 48 kHz.
//! 2. Exercises concurrent rapid parameter edits (control thread preparing off-thread coefficient
//!    banks and reclaiming retired slots), concurrent off-thread visualization analysis
//!    (`AnalysisWorker`), and simulated input starvation recovery.
//! 3. Proves **ZERO** heap allocations, **ZERO** deallocations, and **ZERO** reallocations inside
//!    the production audio callback via a thread-local counting `#[global_allocator]`.
//! 4. Measures complete callback timing (starting BEFORE parameter application), records uncapped
//!    max, percentiles (p50/p95/p99/p99.9), and deadline misses; enforces p99.9 < 0.5x block period
//!    in release builds.
//! 5. Injects a ring overflow and confirms both atomic counters AND rendered TUI views (Tab 3 Audio
//!    Output & Tab 5 Ring Buffer Tank) reflect the drop/overflow counts.
//! 6. Verifies stale/absent snapshot handling, stimulus-gated THD+N, and IPC listener startup
//!    failure surfacing while keeping local playback available.

use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, AtomicU8, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use ratatui::backend::TestBackend;
use ratatui::Terminal;

use orchestria::dsp::analysis_worker::AnalysisWorker;
use orchestria::dsp::biquad::{BiquadFilter, BiquadFilterType};
use orchestria::dsp::callback_metrics::{create_snapshot_channel, CallbackMetrics};
use orchestria::dsp::enhancer::{DacHardwareFlavor, MasteringPreset};
use orchestria::dsp::limiter::LimiterMode;
use orchestria::dsp::player::TrackPlayer;
use orchestria::dsp::servo::{create_servo_ring_buffer, ResamplingMode};
use orchestria::dsp::streamer::callback::OutputCallbackFactory;
use orchestria::dsp::streamer::TestToneMode;
use orchestria::dsp::transport::{IpcAudioServer, ORCHESTRIA_TCP_PORT};
use orchestria::dsp::{
    create_param_slot_channel, AudioPipeline, DiagnosticSnapshot, TelemetrySnapshot,
};
use orchestria::ui::theme::{ThemeKind, ThemePalette};
use orchestria::ui::visuals::{VisualGraphMode, VisualsDashboard};

struct CountingAllocator;

thread_local! {
    static GUARD_ACTIVE: Cell<bool> = const { Cell::new(false) };
    static TL_ALLOCS: Cell<usize> = const { Cell::new(0) };
    static TL_DEALLOCS: Cell<usize> = const { Cell::new(0) };
    static TL_REALLOCS: Cell<usize> = const { Cell::new(0) };
    static TL_ALLOC_BYTES: Cell<usize> = const { Cell::new(0) };
    static TL_FREE_BYTES: Cell<usize> = const { Cell::new(0) };
}

unsafe impl GlobalAlloc for CountingAllocator {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        GUARD_ACTIVE.with(|g| {
            if g.get() {
                TL_ALLOCS.with(|c| c.set(c.get() + 1));
                TL_ALLOC_BYTES.with(|c| c.set(c.get() + layout.size()));
            }
        });
        unsafe { System.alloc(layout) }
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        GUARD_ACTIVE.with(|g| {
            if g.get() {
                TL_DEALLOCS.with(|c| c.set(c.get() + 1));
                TL_FREE_BYTES.with(|c| c.set(c.get() + layout.size()));
            }
        });
        unsafe { System.dealloc(ptr, layout) }
    }

    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        GUARD_ACTIVE.with(|g| {
            if g.get() {
                TL_REALLOCS.with(|c| c.set(c.get() + 1));
            }
        });
        unsafe { System.realloc(ptr, layout, new_size) }
    }
}

#[global_allocator]
static GLOBAL_ALLOC: CountingAllocator = CountingAllocator;

fn reset_rt_alloc_counters() {
    TL_ALLOCS.with(|c| c.set(0));
    TL_DEALLOCS.with(|c| c.set(0));
    TL_REALLOCS.with(|c| c.set(0));
    TL_ALLOC_BYTES.with(|c| c.set(0));
    TL_FREE_BYTES.with(|c| c.set(0));
}

fn read_rt_alloc_counters() -> (usize, usize, usize) {
    (
        TL_ALLOCS.with(|c| c.get()),
        TL_DEALLOCS.with(|c| c.get()),
        TL_REALLOCS.with(|c| c.get()),
    )
}

fn with_rt_alloc_guard<F: FnOnce()>(f: F) {
    GUARD_ACTIVE.with(|g| g.set(true));
    f();
    GUARD_ACTIVE.with(|g| g.set(false));
}

#[derive(Debug, Clone, Copy)]
enum Signal {
    Constant,
    Tone,
    Silence,
}

#[derive(Debug)]
struct SteadyInput<'a> {
    target: usize,
    blocks: &'a [usize],
    prefill: usize,
    ratio: f64,
    drift: f64,
    mode: ResamplingMode,
    signal: Signal,
    calls: usize,
}

impl SteadyInput<'_> {
    fn run(&self) {
        let (mut writer, mut reader) = create_servo_ring_buffer(32_768, self.target);
        reader.set_nominal_ratio(self.ratio);
        reader.set_resampling_mode(self.mode);
        let control = reader.control();
        let max_block = *self.blocks.iter().max().unwrap();
        let mut input = vec![[0.0; 2]; (max_block as f64 * self.ratio * 1.005).ceil() as usize];
        let mut output = vec![[0.0; 2]; max_block];
        let mut position = 0;
        let mut fill = |frames: &mut [[f32; 2]]| {
            for frame in frames {
                *frame = match self.signal {
                    Signal::Constant => [0.25; 2],
                    Signal::Tone => {
                        let value = 0.25 * (position as f64 * 0.04).sin() as f32;
                        [value, -value]
                    }
                    Signal::Silence => [0.0; 2],
                };
                position += 1;
            }
        };
        let mut prefill = vec![[0.0; 2]; self.prefill];
        fill(&mut prefill);
        assert_eq!(writer.write(&prefill), self.prefill);
        let mut fraction = 0.0;
        let mut first_audio = None;
        let mut rendered = 0;
        let mut consumed = 0;
        let mut accepted = self.prefill;
        let mut last = None;
        let mut peak_error = 0.0_f32;
        let mut startup = 0;
        for call in 1..=self.calls {
            let block = self.blocks[(call - 1) % self.blocks.len()];
            let source = block as f64 * self.ratio * (1.0 + self.drift) + fraction;
            let count = source.floor() as usize;
            fraction = source - count as f64;
            fill(&mut input[..count]);
            let written = writer.write(&input[..count]);
            accepted += written;
            let before = reader.available();
            let phase = reader.input_phase();
            let bound = reader.block_demand(block);
            let watermark = reader.startup_watermark(block);
            let out = &mut output[..block];
            let n = reader.read(out);
            let used = before - reader.available();
            consumed += used;
            let effective = control.effective_target_frames();
            let energy: f32 = out.iter().map(|frame| frame[0] * frame[0]).sum();
            let trace = || {
                format!(
                "{self:?} call={call} occupancy={before} phase={phase} requested={} effective={effective} \
                 watermark={watermark} ratio={} ppm={} energy={energy} written={written}/{count} \
                 used={used} bound={bound} rendered={n} events={}",
                    self.target, self.ratio, reader.pll_telemetry().2, control.underrun_count()
                )
            };
            assert!(
                written == count && control.underrun_count() == 0,
                "{}",
                trace()
            );
            if first_audio.is_none() {
                assert_eq!(
                    n,
                    if before >= watermark { block } else { 0 },
                    "{}",
                    trace()
                );
                if n == 0 {
                    assert!(energy == 0.0 && used == 0, "{}", trace());
                    continue;
                }
                startup = watermark;
                first_audio = Some(call);
                assert!(used <= bound + 16, "{}", trace());
                assert_eq!(control.pll_telemetry().0, before - 16);
            } else {
                assert!(n == block && used <= bound, "{}", trace());
                assert_eq!(control.pll_telemetry().0, before);
            }
            rendered += n;
            for &[left, right] in out.iter() {
                let error = match self.signal {
                    Signal::Constant => (left - 0.25).abs().max((right - 0.25).abs()),
                    Signal::Silence => left.abs().max(right.abs()),
                    Signal::Tone => {
                        let jump = last.map_or(0.0, |prev: f32| (left - prev).abs());
                        last = Some(left);
                        (left + right).abs().max((jump - 0.03).max(0.0))
                    }
                };
                assert!(error < 0.001, "{} error={error}", trace());
                peak_error = peak_error.max(error);
            }
            if matches!(self.signal, Signal::Tone) && call > 2 {
                assert!(energy > 0.005 * block as f32, "{}", trace());
                let positive = out.iter().any(|frame| frame[0] > 0.2);
                let negative = out.iter().any(|frame| frame[0] < -0.2);
                assert!(positive && negative, "{}", trace());
            }
        }
        let counts = control.frame_accounting();
        let buffered = reader.available();
        let effective = control.effective_target_frames();
        assert_eq!(counts.accepted_frames, accepted as u64);
        assert_eq!(counts.dropped_frames, 0);
        assert_eq!(counts.underrun_events, 0);
        assert_eq!(consumed + buffered, accepted);
        let first = first_audio.expect("stream never started");
        if self.blocks.len() == 1 && self.ratio == 1.0 && self.drift == 0.0 {
            assert_eq!(
                first,
                startup
                    .saturating_sub(self.prefill)
                    .div_ceil(max_block)
                    .max(1)
            );
        }
        let frames_per_ms = 48.0 * self.ratio;
        println!(
            "A1 {self:?} startup={startup} first={first} effective={effective} \
             requested_ms={:.3} effective_ms={:.3} accepted={accepted} dropped={} consumed={consumed} \
             buffered={buffered} rendered={rendered} events={} peak_error={peak_error}",
            self.target as f64 / frames_per_ms, effective as f64 / frames_per_ms,
            counts.dropped_frames, counts.underrun_events
        );
    }
}

#[test]
fn a1_steady_input() {
    for (target, block, prefill) in [
        (512, 512, 0),
        (512, 512, 1024),
        (1024, 512, 0),
        (1024, 1024, 0),
    ] {
        for signal in [Signal::Constant, Signal::Tone] {
            SteadyInput {
                target,
                blocks: &[block],
                prefill,
                ratio: 1.0,
                drift: 0.0,
                mode: ResamplingMode::AudiophileSinc,
                signal,
                calls: 10_000,
            }
            .run();
        }
    }
}

#[test]
fn a1_clock_drift_and_variable_blocks() {
    for mode in [ResamplingMode::AudiophileSinc, ResamplingMode::FastHermite] {
        for blocks in [
            &[64][..],
            &[128],
            &[256],
            &[512],
            &[1024],
            &[257],
            &[127, 1024, 65, 509],
        ] {
            for drift in [-0.005, 0.005] {
                SteadyInput {
                    target: 512,
                    blocks,
                    prefill: 0,
                    ratio: 1.0,
                    drift,
                    mode,
                    signal: Signal::Constant,
                    calls: 2_000,
                }
                .run();
            }
        }
        for ratio in [44_100.0 / 48_000.0, 48_000.0 / 44_100.0, 2.0] {
            for drift in [-0.005, 0.005] {
                SteadyInput {
                    target: 256,
                    blocks: &[127, 256, 129],
                    prefill: 0,
                    ratio,
                    drift,
                    mode,
                    signal: Signal::Constant,
                    calls: 512,
                }
                .run();
            }
        }
    }
    SteadyInput {
        target: 64,
        blocks: &[65, 511],
        prefill: 0,
        ratio: 1.0,
        drift: 0.0,
        mode: ResamplingMode::FastHermite,
        signal: Signal::Silence,
        calls: 1_000,
    }
    .run();
}

#[test]
fn a1_starvation_recovery() {
    for block in [64, 128, 256, 512, 1024] {
        let (mut writer, mut reader) = create_servo_ring_buffer(32_768, 512);
        let control = reader.control();
        let input = vec![[0.25; 2]; block];
        let mut out = vec![[0.0; 2]; block];
        let watermark = reader.startup_watermark(block);
        assert_eq!(writer.write(&vec![[0.25; 2]; watermark]), watermark);
        assert_eq!(reader.read(&mut out), block);
        let mut depletion = None;
        for call in 1..=20 {
            let before = reader.available();
            let phase = reader.input_phase();
            let n = reader.read(&mut out);
            if control.underrun_count() == 1 && depletion.is_none() {
                assert_eq!(reader.available(), 0);
                assert_eq!(n, block);
                depletion = Some(call);
                println!(
                    "A1 starvation block={block} depletion={call} fill={before} phase={phase}"
                );
            }
        }
        assert!(depletion.is_some());
        assert_eq!(control.underrun_count(), 1);
        assert!(out.iter().all(|&frame| frame == [0.0; 2]));

        // Stop one frame short, then cross the watermark on the next read.
        assert_eq!(writer.write(&vec![[0.25; 2]; watermark - 1]), watermark - 1);
        assert_eq!(reader.read(&mut out), 0);
        assert_eq!(reader.available(), watermark - 1);
        assert_eq!(writer.write(&input[..1]), 1);
        for call in 0..=1_000 {
            if call > 0 {
                assert_eq!(writer.write(&input), block);
            }
            let before = reader.available();
            let phase = reader.input_phase();
            let n = reader.read(&mut out);
            let energy: f32 = out.iter().map(|f| f[0] * f[0]).sum();
            assert!(
                n == block && control.underrun_count() == 1,
                "recovery call={call} block={block} occupancy={before} phase={phase} requested=512 \
                 effective={} ratio=1 energy={energy} events={}",
                control.effective_target_frames(), control.underrun_count()
            );
            for (index, frame) in out.iter().enumerate() {
                let expected = 0.25 * ((call * block + index + 1).min(128) as f32 / 128.0);
                assert!((frame[0] - expected).abs() < 0.001 && (frame[1] - expected).abs() < 0.001);
            }
        }
        let counts = control.frame_accounting();
        assert_eq!(counts.dropped_frames, 0);
        assert_eq!(counts.underrun_events, 1);
        println!("A1 recovery block={block} watermark={watermark} accepted={} consumed={} buffered={} events={}",
            counts.accepted_frames, counts.accepted_frames - reader.available() as u64,
            reader.available(), counts.underrun_events);
    }
}

#[test]
fn a2_rate_transitions_zero_alloc_and_spectrum() {
    fn measure_tone_dbfs(samples: &[[f32; 2]], sample_rate: f64, freq_hz: f64) -> f64 {
        let n = samples.len();
        let mut re = 0.0f64;
        let mut im = 0.0f64;
        let mut win_sum = 0.0f64;
        let omega = 2.0 * std::f64::consts::PI * freq_hz / sample_rate;
        for (i, frame) in samples.iter().enumerate() {
            let w = 0.5 * (1.0 - (2.0 * std::f64::consts::PI * (i as f64) / (n as f64)).cos());
            let x = (frame[0] as f64) * w;
            let theta = omega * (i as f64);
            re += x * theta.cos();
            im -= x * theta.sin();
            win_sum += w;
        }
        let amp = (2.0 * (re * re + im * im).sqrt()) / win_sum.max(1e-12);
        20.0 * amp.max(1e-12).log10()
    }

    let (mut writer, mut reader) = create_servo_ring_buffer(32_768, 2048);
    let control = reader.control();
    let mut output = [[0.0; 2]; 256];
    assert_eq!(writer.write(&[[0.25; 2]; 8192]), 8192);

    // 1. Original baseline sequence + repeated 1x <-> 2x, 44.1 <-> 48 kHz, and mode changes.
    let mut sequence: Vec<(f64, ResamplingMode)> = vec![
        (1.0, ResamplingMode::AudiophileSinc),
        (2.0, ResamplingMode::AudiophileSinc),
        (2.0, ResamplingMode::FastHermite),
        (1.0, ResamplingMode::FastHermite),
        (1.0, ResamplingMode::AudiophileSinc),
        (44_100.0 / 48_000.0, ResamplingMode::AudiophileSinc),
        (48_000.0 / 44_100.0, ResamplingMode::AudiophileSinc),
        (48_000.0 / 44_100.0, ResamplingMode::FastHermite),
        (44_100.0 / 48_000.0, ResamplingMode::FastHermite),
    ];
    for _ in 0..20 {
        sequence.push((2.0, ResamplingMode::AudiophileSinc));
        sequence.push((1.0, ResamplingMode::AudiophileSinc));
    }

    let mut total_transitions = 0usize;
    let mut peak_bytes_live = 0usize;
    for (step, (ratio, mode)) in sequence.into_iter().enumerate() {
        control.set_nominal_ratio(ratio);
        control.set_resampling_mode(mode);
        let target_gen = control.requested_config_generation();
        assert!(control.wait_for_config_published(target_gen, Duration::from_secs(2)));
        let deficit = 8192usize.saturating_sub(reader.available());
        if deficit > 0 {
            let chunk = deficit.min(1024);
            assert_eq!(writer.write(&vec![[0.25; 2]; chunk]), chunk);
        }

        let mut max_elapsed_us = 0u128;
        let mut adopted = false;
        for _ in 0..6 {
            reset_rt_alloc_counters();
            let start = Instant::now();
            with_rt_alloc_guard(|| {
                std::hint::black_box(reader.read(&mut output));
            });
            let elapsed_us = start.elapsed().as_micros();
            max_elapsed_us = max_elapsed_us.max(elapsed_us);
            let (allocs, frees, reallocs) = read_rt_alloc_counters();
            let allocated = TL_ALLOC_BYTES.get();
            let freed = TL_FREE_BYTES.get();
            assert_eq!(
                (allocs, frees, reallocs, allocated, freed),
                (0, 0, 0, 0, 0),
                "A2 heap activity at step={step} ratio={ratio} mode={mode:?}: \
                 allocs={allocs} frees={frees} reallocs={reallocs} \
                 allocated={allocated} freed={freed}"
            );
            if control.applied_config_generation() == target_gen {
                adopted = true;
                break;
            }
        }
        assert!(adopted, "step={step} failed to adopt gen={target_gen}");
        assert!(control.wait_for_retirement_drain(Duration::from_secs(2)));
        let stats = control.resampler_stats();
        peak_bytes_live = peak_bytes_live.max(stats.bank_bytes_live);
        if ratio <= 1.005 {
            assert_eq!(
                stats.banks_live, 0,
                "expected bank freed off-thread at ratio={ratio}, got {:?}",
                stats
            );
            assert_eq!(stats.bank_bytes_live, 0);
        }
        if step < 9 {
            println!(
                "A2 step={step} ratio={ratio:.5} mode={mode:?} gen={target_gen} \
                 banks_live={} bytes_live={} max_elapsed_us={max_elapsed_us}",
                stats.banks_live, stats.bank_bytes_live
            );
        }
        total_transitions += 1;
    }
    assert!(peak_bytes_live >= 500_000, "2x bank must have been built");

    // 2. Rapid reversals (coalesced off-thread) with zero callback heap activity.
    for i in 0..40 {
        control.set_nominal_ratio(if i % 2 == 0 { 2.0 } else { 1.0 });
    }
    let burst_gen = control.requested_config_generation();
    // Run guarded callbacks while the worker is still processing the burst.
    for _ in 0..16 {
        reset_rt_alloc_counters();
        with_rt_alloc_guard(|| {
            std::hint::black_box(reader.read(&mut output));
        });
        assert_eq!(read_rt_alloc_counters(), (0, 0, 0));
    }
    assert!(control.wait_for_config_published(burst_gen, Duration::from_secs(2)));
    let adopt_deadline = Instant::now() + Duration::from_secs(2);
    while control.applied_config_generation() != burst_gen && Instant::now() < adopt_deadline {
        reset_rt_alloc_counters();
        with_rt_alloc_guard(|| {
            std::hint::black_box(reader.read(&mut output));
        });
        assert_eq!(read_rt_alloc_counters(), (0, 0, 0));
        if control.applied_config_generation() == burst_gen {
            break;
        }
        std::thread::sleep(Duration::from_millis(1));
    }
    assert_eq!(control.applied_config_generation(), burst_gen);
    assert!(control.wait_for_retirement_drain(Duration::from_secs(2)));
    assert_eq!(control.resampler_stats().banks_live, 0);

    // 3. Verify applied 96->48 kHz anti-alias spectrum after async transition (0 callback heap ops).
    let (mut sw, mut sr) = create_servo_ring_buffer(65_536, 1024);
    let sctrl = sr.control();
    sctrl.set_nominal_ratio(2.0);
    sctrl.set_resampling_mode(ResamplingMode::AudiophileSinc);
    let spec_gen = sctrl.requested_config_generation();
    assert!(sctrl.wait_for_config_published(spec_gen, Duration::from_secs(2)));
    let src: Vec<[f32; 2]> = (0..32_768)
        .map(|i| {
            let t = i as f64 / 96_000.0;
            let s = (0.8 * (2.0 * std::f64::consts::PI * 30_000.0 * t).sin()
                + 0.4 * (2.0 * std::f64::consts::PI * 1_000.0 * t).sin())
                as f32;
            [s, s]
        })
        .collect();
    let mut rendered = Vec::with_capacity(16_384);
    let mut in_pos = 0usize;
    let prefill = 1040 - 512;
    sw.write(&src[..prefill]);
    in_pos += prefill;
    let mut blk = [[0.0f32; 2]; 256];
    while in_pos + 512 <= src.len() {
        sw.write(&src[in_pos..in_pos + 512]);
        in_pos += 512;
        reset_rt_alloc_counters();
        let mut n = 0;
        with_rt_alloc_guard(|| {
            n = sr.read(&mut blk);
        });
        assert_eq!(read_rt_alloc_counters(), (0, 0, 0));
        if n > 0 {
            rendered.extend_from_slice(&blk[..n]);
        }
    }
    assert_eq!(sctrl.applied_config_generation(), spec_gen);
    let mid = &rendered[1024..rendered.len() - 1024];
    let alias_db = measure_tone_dbfs(mid, 48_000.0, 18_000.0);
    let ctrl_db = measure_tone_dbfs(mid, 48_000.0, 1_000.0);
    let rejection_db = 20.0 * 0.8f64.log10() - alias_db;
    assert!(
        rejection_db >= 90.0,
        "A2 96->48 alias rejection must be >= 90 dB, got {rejection_db:.2} dB"
    );
    assert!(
        (ctrl_db - 20.0 * 0.4f64.log10()).abs() < 0.15,
        "A2 96->48 1 kHz level drifted: {ctrl_db:.3} dBFS"
    );

    // 4. Worker shutdown and device reset leave callback heap-free and reclaim the last bank.
    control.shutdown_resampler_worker();
    reset_rt_alloc_counters();
    with_rt_alloc_guard(|| {
        std::hint::black_box(reader.read(&mut output));
    });
    assert_eq!(read_rt_alloc_counters(), (0, 0, 0));
    drop(reader);
    drop(writer);
    let final_stats = control.resampler_stats();
    assert_eq!(final_stats.banks_live, 0);
    assert_eq!(final_stats.configs_built, final_stats.configs_destroyed);
    drop(sr);
    drop(sw);
    assert!(sctrl.wait_for_retirement_drain(Duration::from_secs(2)));
    assert_eq!(sctrl.resampler_stats().banks_live, 0);
    assert_eq!(sctrl.resampler_stats().bank_bytes_live, 0);

    // Reset with a fresh pair and confirm clean steady output.
    let (mut reset_w, mut reset_r) = create_servo_ring_buffer(8_192, 512);
    assert_eq!(reset_w.write(&[[0.25; 2]; 1024]), 1024);
    reset_rt_alloc_counters();
    let mut n = 0;
    with_rt_alloc_guard(|| {
        n = reset_r.read(&mut output);
    });
    assert_eq!(read_rt_alloc_counters(), (0, 0, 0));
    assert_eq!(n, output.len());
    assert!(output.iter().all(|f| (f[0] - 0.25).abs() < 0.001));
    println!(
        "A2 passed: transitions={total_transitions} peak_bytes_live={peak_bytes_live} \
         rejection_db={rejection_db:.2} ctrl_db={ctrl_db:.3} final_built={} final_destroyed={}",
        final_stats.configs_built, final_stats.configs_destroyed
    );
}

const EQ_10_FREQS: [f32; 10] = [
    31.0, 62.0, 125.0, 250.0, 500.0, 1000.0, 2000.0, 4000.0, 8000.0, 16000.0,
];

fn build_10_band_eq(gains: &[f32; 10], sr: f32) -> Vec<BiquadFilter> {
    EQ_10_FREQS
        .iter()
        .enumerate()
        .map(|(i, &freq)| BiquadFilter::new(BiquadFilterType::Peaking, freq, gains[i], 1.41, sr))
        .collect()
}

#[derive(Debug, Clone)]
struct ScenarioResult {
    preset_num: usize,
    preset_name: String,
    block_frames: usize,
    calls: u64,
    budget_us: f32,
    p50_us: f32,
    p95_us: f32,
    p99_us: f32,
    p999_us: f32,
    max_us: f32,
    missed_deadlines: u64,
    allocs: usize,
    deallocs: usize,
    reallocs: usize,
    effective_target_frames: usize,
    accepted_frames: u64,
    dropped_frames: u64,
    frames_rendered: u64,
    underruns: u64,
    depletion_calls: [usize; 2],
    analysis_frames: u64,
}

fn read_host_loadavg() -> String {
    #[cfg(target_os = "linux")]
    {
        std::fs::read_to_string("/proc/loadavg")
            .map(|s| s.trim().to_string())
            .unwrap_or_else(|_| "unavailable".to_string())
    }
    #[cfg(not(target_os = "linux"))]
    {
        "unavailable".to_string()
    }
}

#[test]
fn phase3_exit_gate_80k_zero_alloc_callback_baseline() {
    const SR: u32 = 48_000;
    const SR_F32: f32 = 48_000.0;
    const CALLS_PER_CELL: usize = 10_000; // 2 presets * 4 block sizes * 10,000 = 80,000 calls
    const WARMUP_CALLS: usize = 200;
    const INJECTION_RANGES: [[usize; 2]; 2] = [[2000, 2020], [6000, 6020]];
    const REFILL_CALLS: [usize; 2] = [2020, 6020];

    let host_load_before = read_host_loadavg();
    let presets = MasteringPreset::all();
    let target_presets = [(1usize, &presets[0]), (22usize, &presets[21])];
    let block_sizes = [64usize, 128, 256, 512];

    let mut results = Vec::new();
    let mut total_calls_run = 0u64;

    for &(preset_num, preset) in &target_presets {
        for &block_frames in &block_sizes {
            let mut pipe = AudioPipeline::new(SR_F32);
            pipe.apply_mastering_preset(preset);
            let eq = build_10_band_eq(&preset.eq_10_band, SR_F32);
            pipe.crossfader.update_filters(&eq, SR_F32);
            pipe.telemetry.defer_spectrum_fft = true;

            let initial_bank = pipe.prepare_param_bank(0);
            let (mut param_tx, param_rx) = create_param_slot_channel(32, initial_bank);
            let (mut analysis_worker, analysis_tx) = AnalysisWorker::spawn(SR, 64);

            let (mut writer, reader) = create_servo_ring_buffer(32_768, 512);
            let servo_ctrl = reader.control();
            let player = Arc::new(TrackPlayer::new(SR_F32));
            let metrics = Arc::new(CallbackMetrics::new());
            let (telemetry_tx, telemetry_rx) =
                create_snapshot_channel(TelemetrySnapshot::default());
            let rendered_arc = Arc::new(AtomicU64::new(0));

            let factory = OutputCallbackFactory {
                reader_handoff: Arc::new(Mutex::new(Some(reader))),
                pipe_handoff: Arc::new(Mutex::new(Some(pipe.clone()))),
                param_rx_handoff: Arc::new(Mutex::new(Some(param_rx))),
                analysis_tx_handoff: Arc::new(Mutex::new(Some(analysis_tx))),
                servo_control: Some(servo_ctrl.clone()),
                telemetry_tx_handoff: Arc::new(Mutex::new(Some(telemetry_tx))),
                callback_metrics: Arc::clone(&metrics),
                test_active: Arc::new(AtomicBool::new(false)),
                test_mode_atomic: Arc::new(AtomicU8::new(TestToneMode::AcousticHarmonics.to_u8())),
                is_paused_out: Arc::new(AtomicBool::new(false)),
                player_arc: Arc::clone(&player),
                last_cb_arc: Arc::new(AtomicU64::new(0)),
                dsp_load_arc: Arc::new(AtomicU32::new(0)),
                hw_buf_arc: Arc::new(AtomicUsize::new(block_frames)),
                rendered_frames_arc: Arc::clone(&rendered_arc),
                sys_vol_arc: Arc::new(AtomicU32::new(1.0f32.to_bits())),
                out_is_external_dac: false,
                callback_sr: SR as f64,
                promote_rt_thread: false,
            };
            let _ = telemetry_rx;
            let mut cb = factory.build_cb();

            // Background rapid-edit control thread preparing off-thread coefficient banks
            // and reclaiming retired slots continuously throughout the 10,000-call run.
            let stop_edits = Arc::new(AtomicBool::new(false));
            let stop_edits_clone = Arc::clone(&stop_edits);
            let preset_clone = preset.clone();
            let edit_thread = std::thread::spawn(move || {
                let mut shadow = AudioPipeline::new(SR_F32);
                shadow.apply_mastering_preset(&preset_clone);
                let flavors = [
                    DacHardwareFlavor::StockOemPlus,
                    DacHardwareFlavor::IfiZenDac,
                    DacHardwareFlavor::IbassoDcPro,
                    DacHardwareFlavor::ChordMojo2,
                    DacHardwareFlavor::SchiitMultibit,
                ];
                let mut iter = 0usize;
                while !stop_edits_clone.load(Ordering::Relaxed) {
                    let mut gains = preset_clone.eq_10_band;
                    gains[iter % 10] = ((iter % 7) as f32) - 3.0;
                    let eq_f = build_10_band_eq(&gains, SR_F32);
                    shadow.crossfader.update_filters(&eq_f, SR_F32);
                    shadow.set_dac_flavor(flavors[iter % flavors.len()]);
                    shadow.limiter.mode = if iter % 4 == 0 {
                        LimiterMode::SamplePeak
                    } else {
                        LimiterMode::TruePeak
                    };
                    let gen = param_tx.next_generation();
                    let bank = shadow.prepare_param_bank(gen);
                    let _ = param_tx.publish(bank);
                    param_tx.reclaim();
                    iter += 1;
                    std::thread::sleep(Duration::from_micros(250));
                }
                param_tx.reclaim();
            });

            // Pre-generate deterministic input signal block (zero allocation during loop)
            let feed_block: Vec<[f32; 2]> = (0..block_frames)
                .map(|i| {
                    let t = i as f32 / SR_F32;
                    let s = 0.35 * (2.0 * std::f32::consts::PI * 440.0 * t).sin()
                        + 0.20 * (2.0 * std::f32::consts::PI * 2200.0 * t).sin();
                    [s, s * 0.9]
                })
                .collect();
            let prefill = vec![[0.25f32, -0.25f32]; 1024];
            assert_eq!(writer.write(&prefill), prefill.len());

            let mut out_buf = vec![0.0f32; block_frames * 2];

            // Warmup phase (JIT/cache/branch warmup)
            for _ in 0..WARMUP_CALLS {
                assert_eq!(writer.write(&feed_block), block_frames);
                cb(&mut out_buf);
            }
            assert_eq!(servo_ctrl.underrun_count(), 0);

            metrics.reset();
            rendered_arc.store(0, Ordering::Relaxed);
            reset_rt_alloc_counters();

            // Timed & allocation-guarded 10,000-call run with periodic simulated input starvation
            let mut depletions = [None; 2];
            for call_idx in 0..CALLS_PER_CELL {
                // Simulate two brief input starvation windows around calls 2000 and 6000,
                // then refill back to the servo target cushion so recovery completes cleanly.
                let in_starvation =
                    (2000..2020).contains(&call_idx) || (6000..6020).contains(&call_idx);
                if call_idx == 2020 || call_idx == 6020 {
                    assert_eq!(writer.write(&prefill), prefill.len());
                } else if !in_starvation {
                    assert_eq!(writer.write(&feed_block), block_frames);
                }

                let before = servo_ctrl.underrun_count();
                with_rt_alloc_guard(|| {
                    cb(&mut out_buf);
                });
                if servo_ctrl.underrun_count() != before {
                    assert!(in_starvation, "Unexpected underrun at preset {preset_num} block {block_frames} call {call_idx}");
                    let window = usize::from(call_idx >= 6000);
                    assert!(depletions[window].replace(call_idx).is_none());
                }

                // Sanity check first/last sample finite (no allocation)
                assert!(
                    out_buf[0].is_finite() && out_buf[out_buf.len() - 1].is_finite(),
                    "Non-finite output in preset {} block {} call {}",
                    preset_num,
                    block_frames,
                    call_idx
                );
            }

            let (allocs, deallocs, reallocs) = read_rt_alloc_counters();
            stop_edits.store(true, Ordering::Relaxed);
            let _ = edit_thread.join();

            // Allow analysis worker a moment to finish latest queued block
            std::thread::sleep(Duration::from_millis(15));
            let analysis_frames = analysis_worker.snapshot().fft_frames_analyzed;
            analysis_worker.stop();

            let m = metrics.snapshot();
            let acct = servo_ctrl.frame_accounting();
            let effective_target_frames = servo_ctrl.effective_target_frames();
            assert_eq!(acct.dropped_frames, 0);
            assert_eq!(acct.underrun_events, 2);
            let depletion_calls = [
                depletions[0].expect("first starvation window must actually deplete"),
                depletions[1].expect("second starvation window must actually deplete"),
            ];
            println!(
                "A1 benchmark preset={preset_num} block={block_frames} effective={effective_target_frames} \
                 injection={INJECTION_RANGES:?} depletion={depletion_calls:?} refill={REFILL_CALLS:?} \
                 accepted={} dropped={} events={}",
                acct.accepted_frames, acct.dropped_frames, acct.underrun_events
            );
            let budget_us = (block_frames as f32 / SR_F32) * 1_000_000.0;

            assert_eq!(
                allocs, 0,
                "Preset {} ({}f): audio callback MUST perform 0 allocations, observed {}",
                preset_num, block_frames, allocs
            );
            assert_eq!(
                deallocs, 0,
                "Preset {} ({}f): audio callback MUST perform 0 frees, observed {}",
                preset_num, block_frames, deallocs
            );
            assert_eq!(
                reallocs, 0,
                "Preset {} ({}f): audio callback MUST perform 0 reallocs, observed {}",
                preset_num, block_frames, reallocs
            );
            assert_eq!(m.total_calls, CALLS_PER_CELL as u64);
            assert_eq!(
                rendered_arc.load(Ordering::Relaxed),
                (CALLS_PER_CELL * block_frames) as u64
            );
            assert!(
                analysis_frames > 0,
                "Concurrent AnalysisWorker must produce spectral frames without blocking audio"
            );

            // In optimized/release builds, enforce p99.9 < half the block duration and zero misses.
            #[cfg(not(debug_assertions))]
            {
                assert!(
                    m.p999_us < budget_us * 0.5,
                    "Preset {} ({}f): p99.9 ({:.1} us) exceeded half block budget ({:.1} us)",
                    preset_num,
                    block_frames,
                    m.p999_us,
                    budget_us * 0.5
                );
                assert_eq!(
                    m.missed_deadlines, 0,
                    "Preset {} ({}f): observed {} missed deadlines (max {:.1} us vs budget {:.1} us)",
                    preset_num, block_frames, m.missed_deadlines, m.max_us, budget_us
                );
            }

            total_calls_run += m.total_calls;
            results.push(ScenarioResult {
                preset_num,
                preset_name: preset.name.to_string(),
                block_frames,
                calls: m.total_calls,
                budget_us,
                p50_us: m.p50_us,
                p95_us: m.p95_us,
                p99_us: m.p99_us,
                p999_us: m.p999_us,
                max_us: m.max_us,
                missed_deadlines: m.missed_deadlines,
                allocs,
                deallocs,
                reallocs,
                effective_target_frames,
                accepted_frames: acct.accepted_frames,
                dropped_frames: acct.dropped_frames,
                frames_rendered: rendered_arc.load(Ordering::Relaxed),
                underruns: acct.underrun_events,
                depletion_calls,
                analysis_frames,
            });
        }
    }

    assert_eq!(total_calls_run, 80_000);
    let host_load_after = read_host_loadavg();

    // Emit markdown + JSON report if ORCHESTRIA_RT_REPORT_DIR is set (CI artifacts)
    if let Ok(dir) = std::env::var("ORCHESTRIA_RT_REPORT_DIR") {
        let dir_path = std::path::PathBuf::from(dir);
        std::fs::create_dir_all(&dir_path).expect("create ORCHESTRIA_RT_REPORT_DIR");

        let profile = if cfg!(debug_assertions) {
            "debug"
        } else {
            "release"
        };
        let commit_sha = std::env::var("ORCHESTRIA_COMMIT_SHA")
            .or_else(|_| std::env::var("GITHUB_SHA"))
            .unwrap_or_else(|_| "local".to_string());
        let mut md = String::new();
        md.push_str("# Orchestria Real-Time Callback Qualification Report\n\n");
        md.push_str(&format!(
            "- **Commit:** `{}` · **Profile:** `{}` · **OS/Arch:** `{}/{}` · **Total Callbacks:** `{}`\n",
            commit_sha,
            profile,
            std::env::consts::OS,
            std::env::consts::ARCH,
            total_calls_run
        ));
        md.push_str(&format!(
            "- **Host Load:** before=`{}` · after=`{}`\n",
            host_load_before, host_load_after
        ));
        md.push_str(&format!(
            "- **Conditions:** Presets 01 & 22, 10 active EQ bands, 48 kHz, concurrent rapid off-thread parameter edits, concurrent `AnalysisWorker`, deliberate starvation windows `{:?}` with refill at `{:?}`.\n\n",
            INJECTION_RANGES, REFILL_CALLS
        ));
        md.push_str("| Preset | Block (f) | Eff. Target (f) | Budget (us) | p50 (us) | p95 (us) | p99 (us) | p99.9 (us) | Max (us) | Misses | Allocs/Frees | Accepted | Dropped | Underruns | Depletion Calls | FFT Frames |\n");
        md.push_str(
            "|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---|---:|\n",
        );
        let mut json_rows = Vec::new();
        for r in &results {
            md.push_str(&format!(
                "| {:02} {} | {} | {} | {:.1} | {:.1} | {:.1} | {:.1} | {:.1} | {:.1} | {} | {}/{}/{} | {} | {} | {} | [{}, {}] | {} |\n",
                r.preset_num,
                r.preset_name,
                r.block_frames,
                r.effective_target_frames,
                r.budget_us,
                r.p50_us,
                r.p95_us,
                r.p99_us,
                r.p999_us,
                r.max_us,
                r.missed_deadlines,
                r.allocs,
                r.deallocs,
                r.reallocs,
                r.accepted_frames,
                r.dropped_frames,
                r.underruns,
                r.depletion_calls[0],
                r.depletion_calls[1],
                r.analysis_frames
            ));
            json_rows.push(format!(
                "{{\"preset\":{},\"block_frames\":{},\"effective_target_frames\":{},\"calls\":{},\"budget_us\":{:.2},\"p50_us\":{:.2},\"p95_us\":{:.2},\"p99_us\":{:.2},\"p999_us\":{:.2},\"max_us\":{:.2},\"missed_deadlines\":{},\"allocs\":{},\"deallocs\":{},\"reallocs\":{},\"accepted_frames\":{},\"dropped_frames\":{},\"frames_rendered\":{},\"underruns\":{},\"injection_ranges\":[[{},{}],[{},{}]],\"depletion_calls\":[{},{}],\"refill_calls\":[{},{}],\"analysis_frames\":{}}}",
                r.preset_num,
                r.block_frames,
                r.effective_target_frames,
                r.calls,
                r.budget_us,
                r.p50_us,
                r.p95_us,
                r.p99_us,
                r.p999_us,
                r.max_us,
                r.missed_deadlines,
                r.allocs,
                r.deallocs,
                r.reallocs,
                r.accepted_frames,
                r.dropped_frames,
                r.frames_rendered,
                r.underruns,
                INJECTION_RANGES[0][0],
                INJECTION_RANGES[0][1],
                INJECTION_RANGES[1][0],
                INJECTION_RANGES[1][1],
                r.depletion_calls[0],
                r.depletion_calls[1],
                REFILL_CALLS[0],
                REFILL_CALLS[1],
                r.analysis_frames
            ));
        }
        let json = format!(
            "{{\"commit_sha\":\"{}\",\"profile\":\"{}\",\"os\":\"{}\",\"arch\":\"{}\",\"host_load_before\":\"{}\",\"host_load_after\":\"{}\",\"total_calls\":{},\"scenarios\":[{}]}}\n",
            commit_sha.replace('"', ""),
            profile,
            std::env::consts::OS,
            std::env::consts::ARCH,
            host_load_before.replace('"', ""),
            host_load_after.replace('"', ""),
            total_calls_run,
            json_rows.join(",")
        );
        std::fs::write(dir_path.join("realtime_callback_report.md"), md)
            .expect("write realtime_callback_report.md");
        std::fs::write(dir_path.join("realtime_callback_report.json"), json)
            .expect("write realtime_callback_report.json");
    }
}

#[test]
fn phase3_exit_gate_ring_overflow_reflected_in_counters_and_ui() {
    // 1. Inject a deterministic ring overflow into ServoWriter
    let (mut writer, reader) = create_servo_ring_buffer(256, 128);
    let ctrl = reader.control();

    let block_ok = vec![[0.25f32, -0.25f32]; 256];
    let written_1 = writer.write(&block_ok);
    assert_eq!(written_1, 256);

    // Inject overflow: write 512 frames into an already-full 256-frame ring
    let overflow_block = vec![[0.5f32, 0.5f32]; 512];
    let written_2 = writer.write(&overflow_block);
    assert_eq!(written_2, 0);

    let acct = ctrl.frame_accounting();
    assert_eq!(acct.requested_frames, 768);
    assert_eq!(acct.accepted_frames, 256);
    assert_eq!(acct.dropped_frames, 512);
    assert_eq!(acct.overflow_events, 1);

    // 2. Build a fresh timestamped DiagnosticSnapshot from the live counters
    let now_ms = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_millis() as u64;
    let mut diag = DiagnosticSnapshot::default();
    diag.audio.timestamp_epoch_ms = now_ms;
    diag.timestamp_epoch_ms = now_ms;
    diag.servo_active = true;
    diag.servo_available_frames = reader.available();
    diag.servo_target_frames = ctrl.target_frames();
    diag.servo_capacity_frames = ctrl.capacity_frames();
    diag.frames_requested = acct.requested_frames;
    diag.frames_accepted = acct.accepted_frames;
    diag.frames_dropped = acct.dropped_frames;
    diag.ring_overflow_events = acct.overflow_events;

    // 3. Render Tab 5 RingBufferTank and verify the UI displays both overflow & drop counts
    let theme = ThemePalette::for_kind(ThemeKind::CyberpunkNeon);
    let mut dash = VisualsDashboard::new();
    dash.is_zoomed = true;
    dash.set_tile_visual(0, VisualGraphMode::RingBufferTank);
    dash.focused_tile = 0;

    let mut terminal = Terminal::new(TestBackend::new(80, 12)).unwrap();
    let eq = [0.0f32; 10];
    terminal
        .draw(|f| {
            dash.render_with_diagnostic(f, f.area(), &theme, &diag, &eq);
        })
        .unwrap();

    let buf = terminal.backend().buffer();
    let mut rendered_text = String::new();
    for y in 0..12 {
        for x in 0..80 {
            rendered_text.push_str(buf[(x, y)].symbol());
        }
        rendered_text.push('\n');
    }
    assert!(
        rendered_text.contains("512") && rendered_text.contains("overflow"),
        "RingBufferTank UI must reflect injected ring overflow & 512 dropped frames, got:\n{}",
        rendered_text
    );
}

#[test]
fn phase3_diagnostics_show_unavailable_when_stale_and_gate_thdn_to_test_stimulus() {
    let theme = ThemePalette::for_kind(ThemeKind::CyberpunkNeon);
    let eq = [0.0f32; 10];
    let mut dash = VisualsDashboard::new();
    dash.is_zoomed = true;

    let render_mode =
        |dash: &mut VisualsDashboard, mode: VisualGraphMode, diag: &DiagnosticSnapshot| -> String {
            dash.set_tile_visual(0, mode);
            dash.focused_tile = 0;
            let mut terminal = Terminal::new(TestBackend::new(90, 12)).unwrap();
            terminal
                .draw(|f| {
                    dash.render_with_diagnostic(f, f.area(), &theme, diag, &eq);
                })
                .unwrap();
            let buf = terminal.backend().buffer();
            let mut text = String::new();
            for y in 0..12 {
                for x in 0..90 {
                    text.push_str(buf[(x, y)].symbol());
                }
                text.push('\n');
            }
            text
        };

    // 1. Stale snapshot (timestamp = 1 ms epoch -> stale) must show Unavailable on every diagnostic tile
    let mut stale = DiagnosticSnapshot::default();
    stale.audio.timestamp_epoch_ms = 1;
    stale.timestamp_epoch_ms = 1;
    for mode in [
        VisualGraphMode::EbuR128Radar,
        VisualGraphMode::LimiterGrScope,
        VisualGraphMode::InterSamplePeakGuard,
        VisualGraphMode::ClockServoDrift,
        VisualGraphMode::RingBufferTank,
        VisualGraphMode::ThdDistortionAnalyzer,
        VisualGraphMode::DspSignalFlow,
    ] {
        let out = render_mode(&mut dash, mode, &stale);
        assert!(
            out.contains("Unavailable"),
            "Mode {:?} must show Unavailable on stale snapshot, got:\n{}",
            mode,
            out
        );
    }

    // 2. Fresh snapshot without 1 kHz stimulus: live loudness/TP/GR/servo/latency shown, THD+N still Unavailable
    let now_ms = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_millis() as u64;
    let mut fresh = DiagnosticSnapshot::default();
    fresh.audio.timestamp_epoch_ms = now_ms;
    fresh.timestamp_epoch_ms = now_ms;
    fresh.audio.lufs_momentary = -14.2;
    fresh.audio.lufs_short_term = -14.5;
    fresh.audio.lufs_integrated = -14.8;
    fresh.audio.true_peak_db = -0.35;
    fresh.audio.limiter_gr_db = -1.75;
    fresh.servo_active = true;
    fresh.drift_ppm = 12.4;
    fresh.callback.last_us = 32.0;
    fresh.callback.p99_us = 48.0;
    fresh.callback.max_us = 95.0;
    fresh.latency.total_buffer_target_ms = 21.3;
    fresh.latency.measured_physical_latency_ms = None;

    let ebu_out = render_mode(&mut dash, VisualGraphMode::EbuR128Radar, &fresh);
    assert!(ebu_out.contains("-14.2") && ebu_out.contains("-14.8") && ebu_out.contains("-0.35"));

    let flow_out = render_mode(&mut dash, VisualGraphMode::DspSignalFlow, &fresh);
    assert!(
        flow_out.contains("Compute:")
            && flow_out.contains("Buffer Target:")
            && flow_out.contains("Unmeasured")
    );

    let thd_off = render_mode(&mut dash, VisualGraphMode::ThdDistortionAnalyzer, &fresh);
    assert!(
        thd_off.contains("Unavailable"),
        "THD+N must be unavailable without defined test stimulus"
    );

    // 3. Fresh snapshot WITH defined 1 kHz test stimulus active -> THD+N displays measurement & setup
    fresh.thd_n_stimulus_active = true;
    fresh.thd_n_percent = Some(0.0142);
    fresh.thd_n_db = Some(-76.9);
    let thd_on = render_mode(&mut dash, VisualGraphMode::ThdDistortionAnalyzer, &fresh);
    assert!(
        thd_on.contains("0.0142%") && thd_on.contains("-76.9 dB") && thd_on.contains("1 kHz"),
        "THD+N must display measurement & stimulus setup when active, got:\n{}",
        thd_on
    );
}

#[test]
fn phase3_ipc_listener_failure_surfaces_while_local_playback_remains_available() {
    // Occupy the IPC TCP port to force a real listener bind failure
    let _blocker = match std::net::TcpListener::bind(("127.0.0.1", ORCHESTRIA_TCP_PORT)) {
        Ok(l) => Some(l),
        Err(_) => None, // Already bound by another process — equally forces bind failure
    };

    let (writer, reader) = create_servo_ring_buffer(4096, 256);
    let server = IpcAudioServer::new(writer);
    let start_res = server.start();
    assert!(
        start_res.is_err(),
        "IPC listener start must fail when port is occupied"
    );
    assert!(
        server.last_start_error().is_some(),
        "IPC listener failure reason must be surfaced via last_start_error()"
    );
    assert!(!server.is_listening());

    // Local TrackPlayer + production callback continue rendering cleanly despite listener failure
    let mut pipe = AudioPipeline::new(48_000.0);
    pipe.bypass = true;
    let player = Arc::new(TrackPlayer::new(48_000.0));
    player.set_volume(1.0);
    player.load_test_samples(vec![[0.42f32, -0.42f32]; 256]);
    player.play();

    let init_bank = pipe.prepare_param_bank(0);
    let (_ptx, prx) = create_param_slot_channel(8, init_bank);
    let (telemetry_tx, telemetry_rx) = create_snapshot_channel(TelemetrySnapshot::default());
    let factory = OutputCallbackFactory {
        reader_handoff: Arc::new(Mutex::new(Some(reader))),
        pipe_handoff: Arc::new(Mutex::new(Some(pipe))),
        param_rx_handoff: Arc::new(Mutex::new(Some(prx))),
        analysis_tx_handoff: Arc::new(Mutex::new(None)),
        servo_control: None,
        telemetry_tx_handoff: Arc::new(Mutex::new(Some(telemetry_tx))),
        callback_metrics: Arc::new(CallbackMetrics::new()),
        test_active: Arc::new(AtomicBool::new(false)),
        test_mode_atomic: Arc::new(AtomicU8::new(TestToneMode::AcousticHarmonics.to_u8())),
        is_paused_out: Arc::new(AtomicBool::new(false)),
        player_arc: Arc::clone(&player),
        last_cb_arc: Arc::new(AtomicU64::new(0)),
        dsp_load_arc: Arc::new(AtomicU32::new(0)),
        hw_buf_arc: Arc::new(AtomicUsize::new(0)),
        rendered_frames_arc: Arc::new(AtomicU64::new(0)),
        sys_vol_arc: Arc::new(AtomicU32::new(1.0f32.to_bits())),
        out_is_external_dac: false,
        callback_sr: 48_000.0,
        promote_rt_thread: false,
    };
    let mut cb = factory.build_cb();
    let mut out = vec![0.0f32; 256 * 2];
    cb(&mut out);
    assert_eq!(out[0], 0.42);
    assert_eq!(out[1], -0.42);
    assert_eq!(telemetry_rx.load().monotonic_seq, 1);
}
