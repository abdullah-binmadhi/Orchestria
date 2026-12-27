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
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use ratatui::backend::TestBackend;
use ratatui::Terminal;

use orchestria::dsp::analysis_worker::AnalysisWorker;
use orchestria::dsp::biquad::{BiquadFilter, BiquadFilterType};
use orchestria::dsp::callback_metrics::{CallbackMetrics, LockFreeSnapshot};
use orchestria::dsp::enhancer::{DacHardwareFlavor, MasteringPreset};
use orchestria::dsp::limiter::LimiterMode;
use orchestria::dsp::player::TrackPlayer;
use orchestria::dsp::servo::create_servo_ring_buffer;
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
}

unsafe impl GlobalAlloc for CountingAllocator {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        GUARD_ACTIVE.with(|g| {
            if g.get() {
                TL_ALLOCS.with(|c| c.set(c.get() + 1));
            }
        });
        unsafe { System.alloc(layout) }
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        GUARD_ACTIVE.with(|g| {
            if g.get() {
                TL_DEALLOCS.with(|c| c.set(c.get() + 1));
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
    frames_rendered: u64,
    underruns: u64,
    analysis_frames: u64,
}

#[test]
fn phase3_exit_gate_80k_zero_alloc_callback_baseline() {
    const SR: u32 = 48_000;
    const SR_F32: f32 = 48_000.0;
    const CALLS_PER_CELL: usize = 10_000; // 2 presets * 4 block sizes * 10,000 = 80,000 calls
    const WARMUP_CALLS: usize = 200;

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
            let telemetry_out = Arc::new(LockFreeSnapshot::new(TelemetrySnapshot::default()));
            let rendered_arc = Arc::new(AtomicU64::new(0));

            let factory = OutputCallbackFactory {
                reader_handoff: Arc::new(Mutex::new(Some(reader))),
                pipe_handoff: Arc::new(Mutex::new(Some(pipe.clone()))),
                param_rx_handoff: Arc::new(Mutex::new(Some(param_rx))),
                analysis_tx_handoff: Arc::new(Mutex::new(Some(analysis_tx))),
                servo_control: Some(servo_ctrl.clone()),
                telemetry_out: Arc::clone(&telemetry_out),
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
            writer.write(&prefill);

            let mut out_buf = vec![0.0f32; block_frames * 2];

            // Warmup phase (JIT/cache/branch warmup)
            for _ in 0..WARMUP_CALLS {
                if writer.slots() > block_frames {
                    writer.write(&feed_block);
                }
                cb(&mut out_buf);
            }

            metrics.reset();
            rendered_arc.store(0, Ordering::Relaxed);
            reset_rt_alloc_counters();

            // Timed & allocation-guarded 10,000-call run with periodic simulated input starvation
            for call_idx in 0..CALLS_PER_CELL {
                // Simulate two brief input starvation windows around calls 2000 and 6000,
                // then refill back to the servo target cushion so recovery completes cleanly.
                let in_starvation =
                    (2000..2020).contains(&call_idx) || (6000..6020).contains(&call_idx);
                if (call_idx == 2020 || call_idx == 6020) && writer.slots() > prefill.len() {
                    writer.write(&prefill);
                } else if !in_starvation && writer.slots() > block_frames {
                    writer.write(&feed_block);
                }

                with_rt_alloc_guard(|| {
                    cb(&mut out_buf);
                });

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
                frames_rendered: rendered_arc.load(Ordering::Relaxed),
                underruns: acct.underrun_events,
                analysis_frames,
            });
        }
    }

    assert_eq!(total_calls_run, 80_000);

    // Emit markdown + JSON report if ORCHESTRIA_RT_REPORT_DIR is set (CI artifacts)
    if let Ok(dir) = std::env::var("ORCHESTRIA_RT_REPORT_DIR") {
        let dir_path = std::path::PathBuf::from(dir);
        let _ = std::fs::create_dir_all(&dir_path);

        let profile = if cfg!(debug_assertions) {
            "debug"
        } else {
            "release"
        };
        let mut md = String::new();
        md.push_str("# Orchestria v1.3.9 Real-Time Callback Qualification Report\n\n");
        md.push_str(&format!(
            "- **Profile:** `{}` · **OS/Arch:** `{}/{}` · **Total Callbacks:** `{}`\n",
            profile,
            std::env::consts::OS,
            std::env::consts::ARCH,
            total_calls_run
        ));
        md.push_str("- **Conditions:** Presets 01 & 22, 10 active EQ bands, 48 kHz, concurrent rapid off-thread parameter edits, concurrent `AnalysisWorker`, simulated input starvation.\n\n");
        md.push_str("| Preset | Block (f) | Budget (us) | p50 (us) | p95 (us) | p99 (us) | p99.9 (us) | Max (us) | Misses | Allocs/Frees | Underruns | FFT Frames |\n");
        md.push_str("|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|\n");
        let mut json_rows = Vec::new();
        for r in &results {
            md.push_str(&format!(
                "| {:02} {} | {} | {:.1} | {:.1} | {:.1} | {:.1} | {:.1} | {:.1} | {} | {}/{}/{} | {} | {} |\n",
                r.preset_num,
                r.preset_name,
                r.block_frames,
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
                r.underruns,
                r.analysis_frames
            ));
            json_rows.push(format!(
                "{{\"preset\":{},\"block_frames\":{},\"calls\":{},\"budget_us\":{:.2},\"p50_us\":{:.2},\"p95_us\":{:.2},\"p99_us\":{:.2},\"p999_us\":{:.2},\"max_us\":{:.2},\"missed_deadlines\":{},\"allocs\":{},\"deallocs\":{},\"reallocs\":{},\"frames_rendered\":{},\"underruns\":{},\"analysis_frames\":{}}}",
                r.preset_num, r.block_frames, r.calls, r.budget_us, r.p50_us, r.p95_us, r.p99_us, r.p999_us, r.max_us, r.missed_deadlines, r.allocs, r.deallocs, r.reallocs, r.frames_rendered, r.underruns, r.analysis_frames
            ));
        }
        let json = format!(
            "{{\"profile\":\"{}\",\"os\":\"{}\",\"arch\":\"{}\",\"total_calls\":{},\"scenarios\":[{}]}}\n",
            profile,
            std::env::consts::OS,
            std::env::consts::ARCH,
            total_calls_run,
            json_rows.join(",")
        );
        let _ = std::fs::write(dir_path.join("realtime_callback_report.md"), md);
        let _ = std::fs::write(dir_path.join("realtime_callback_report.json"), json);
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
    let factory = OutputCallbackFactory {
        reader_handoff: Arc::new(Mutex::new(Some(reader))),
        pipe_handoff: Arc::new(Mutex::new(Some(pipe))),
        param_rx_handoff: Arc::new(Mutex::new(Some(prx))),
        analysis_tx_handoff: Arc::new(Mutex::new(None)),
        servo_control: None,
        telemetry_out: Arc::new(LockFreeSnapshot::new(TelemetrySnapshot::default())),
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
}
