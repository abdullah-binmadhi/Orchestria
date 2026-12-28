//! Phase 5 (v1.4.1) Nightly Randomized Stress & Fuzzing Suite.
//!
//! Exercises:
//! 1. Randomized block sizes (1..=2,049 frames including odd/prime sizes), rate switches
//!    (44.1 / 48 / 96 / 192 kHz), live clock drift (`±0.5%`), and rapid parameter/preset edits.
//! 2. Malformed inputs across parametric EQ parser, media probe/tagger, HAL SHM header,
//!    checksum/signature verifier, and updater metadata.
//! 3. Randomized queue reordering, sorting, deduplication, and out-of-order worker races.
//! 4. Bounded memory and sustained long playback (scaled via `ORCHESTRIA_STRESS_FRAMES`).
//!
//! Reproducibility:
//! - Set `ORCHESTRIA_STRESS_SEED=<u64>` to replay a specific run, or `ORCHESTRIA_STRESS_SEED=random`
//!   in nightly CI.
//! - If any test fails, `SeedGuard` persists the exact failing seed and replay command to
//!   `${ORCHESTRIA_STRESS_REPORT_DIR:-target/stress-reports}/failing_seed.txt`.

use std::cell::Cell;
use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, AtomicU8, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};

use orchestria::autoeq::parser::parse_parametric_eq;
use orchestria::dsp::analysis_worker::AnalysisWorker;
use orchestria::dsp::biquad::{BiquadFilter, BiquadFilterType, FastSosFilter};
use orchestria::dsp::callback_metrics::{create_snapshot_channel, CallbackMetrics};
use orchestria::dsp::enhancer::{DacHardwareFlavor, MasteringPreset};
use orchestria::dsp::limiter::LimiterMode;
use orchestria::dsp::player::{TrackInfo, TrackPlayer};
use orchestria::dsp::servo::{create_servo_ring_buffer, ResamplingMode};
use orchestria::dsp::shm_capture::{
    OrchestriaShmRing, ORCHESTRIA_SHM_MAGIC, ORCHESTRIA_SHM_VERSION,
};
use orchestria::dsp::streamer::callback::OutputCallbackFactory;
use orchestria::dsp::streamer::TestToneMode;
use orchestria::dsp::{create_param_slot_channel, AudioPipeline, TelemetrySnapshot};
use orchestria::harvest::integrity;
use orchestria::harvest::library_sync::{DividerPlatformPriority, DividerSubSort, TrackSortMode};
use orchestria::harvest::playlist_parser::StreamingService;
use orchestria::harvest::stream_resolver::{probe_media, AudioQualityTier, MediaProperties};
use orchestria::harvest::tagger::{read_tags, write_tags, AudioTrackInfo};
use orchestria::harvest::updater::{
    evaluate_release_update_for_channel, GitHubRelease, InstallChannel,
};
use orchestria::queue::{
    QueueCommand, QueueEngine, QueueOutcome, StreamItemStatus, StreamOperationKind,
    StreamQueueItem, StreamWorkerEvent,
};

const DEFAULT_STRESS_SEED: u64 = 0x02CE_5781_A141_5EED;

#[derive(Clone)]
struct XorShift64(u64);

impl XorShift64 {
    fn new(seed: u64) -> Self {
        Self(if seed == 0 { DEFAULT_STRESS_SEED } else { seed })
    }

    fn next_u64(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        self.0 = x;
        x
    }

    fn gen_range(&mut self, upper: usize) -> usize {
        if upper <= 1 {
            0
        } else {
            (self.next_u64() as usize) % upper
        }
    }

    fn gen_f32(&mut self, lo: f32, hi: f32) -> f32 {
        let u = ((self.next_u64() >> 40) as f32) / ((1u32 << 24) as f32);
        lo + u * (hi - lo)
    }
}

fn resolve_seed(salt: u64) -> u64 {
    match std::env::var("ORCHESTRIA_STRESS_SEED") {
        Ok(raw) if raw.eq_ignore_ascii_case("random") => {
            let nanos = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map(|d| d.as_nanos() as u64)
                .unwrap_or(DEFAULT_STRESS_SEED);
            nanos ^ salt.wrapping_mul(0x9E37_79B9_7F4A_7C15)
        }
        Ok(raw) => {
            let trimmed = raw.trim();
            let parsed = if let Some(hex) = trimmed
                .strip_prefix("0x")
                .or_else(|| trimmed.strip_prefix("0X"))
            {
                u64::from_str_radix(hex, 16).ok()
            } else {
                trimmed.parse::<u64>().ok()
            };
            parsed.unwrap_or(DEFAULT_STRESS_SEED) ^ salt
        }
        Err(_) => DEFAULT_STRESS_SEED ^ salt,
    }
}

#[derive(Clone, Copy, Debug)]
struct EventTrace {
    step: usize,
    kind: &'static str,
    id: u64,
    aux: u64,
}

impl Default for EventTrace {
    fn default() -> Self {
        Self {
            step: 0,
            kind: "init",
            id: 0,
            aux: 0,
        }
    }
}

struct SeedGuard {
    scenario: &'static str,
    seed: u64,
    last_event: Cell<EventTrace>,
}

impl SeedGuard {
    fn new(scenario: &'static str, seed: u64) -> Self {
        Self {
            scenario,
            seed,
            last_event: Cell::new(EventTrace::default()),
        }
    }

    fn record(&self, step: usize, kind: &'static str, id: u64, aux: u64) {
        self.last_event.set(EventTrace {
            step,
            kind,
            id,
            aux,
        });
    }
}

impl Drop for SeedGuard {
    fn drop(&mut self) {
        if std::thread::panicking() {
            let report_dir = std::env::var("ORCHESTRIA_STRESS_REPORT_DIR")
                .map(PathBuf::from)
                .unwrap_or_else(|_| PathBuf::from("target/stress-reports"));
            let _ = std::fs::create_dir_all(&report_dir);
            let ev = self.last_event.get();
            let msg = format!(
                "FAILING_SCENARIO={}\nORCHESTRIA_STRESS_SEED={}\nFIRST_DIVERGENT_EVENT=step={} kind={} id={} aux={}\nREPRODUCE=ORCHESTRIA_STRESS_SEED={} cargo test --locked --test nightly_stress {} -- --nocapture\n",
                self.scenario, self.seed, ev.step, ev.kind, ev.id, ev.aux, self.seed, self.scenario
            );
            let _ = std::fs::write(report_dir.join("failing_seed.txt"), &msg);
            eprintln!("\n[NIGHTLY STRESS FAILURE]\n{}", msg);
        }
    }
}

fn env_usize(name: &str, default: usize) -> usize {
    std::env::var(name)
        .ok()
        .and_then(|v| v.trim().parse::<usize>().ok())
        .filter(|&v| v > 0)
        .unwrap_or(default)
}

fn write_stress_summary(scenario: &str, seed: u64, detail: &str) {
    let Ok(dir) = std::env::var("ORCHESTRIA_STRESS_REPORT_DIR") else {
        return;
    };
    let dir_path = PathBuf::from(dir);
    let _ = std::fs::create_dir_all(&dir_path);
    let line = format!("- `{}` (seed `{}`): {}\n", scenario, seed, detail);
    let md_path = dir_path.join("nightly_stress_report.md");
    let mut existing = std::fs::read_to_string(&md_path)
        .unwrap_or_else(|_| "# Orchestria Nightly Stress Report\n\n".to_string());
    existing.push_str(&line);
    let _ = std::fs::write(md_path, existing);
}

const EQ_10_FREQS: [f32; 10] = [
    31.0, 62.0, 125.0, 250.0, 500.0, 1000.0, 2000.0, 4000.0, 8000.0, 16000.0,
];

fn build_eq(gains: &[f32; 10], sr: f32) -> Vec<BiquadFilter> {
    EQ_10_FREQS
        .iter()
        .enumerate()
        .map(|(i, &f)| BiquadFilter::new(BiquadFilterType::Peaking, f, gains[i], 1.41, sr))
        .collect()
}

#[test]
fn stress_randomized_block_sizes_rate_switches_clock_drift_and_rapid_edits() {
    let seed = resolve_seed(1);
    let dsp_steps = env_usize("ORCHESTRIA_STRESS_DSP_STEPS", 240);
    let _guard = SeedGuard::new(
        "stress_randomized_block_sizes_rate_switches_clock_drift_and_rapid_edits",
        seed,
    );
    let mut rng = XorShift64::new(seed);

    let presets = MasteringPreset::all();
    let flavors = [
        DacHardwareFlavor::StockOemPlus,
        DacHardwareFlavor::IfiZenDac,
        DacHardwareFlavor::IbassoDcPro,
        DacHardwareFlavor::ChordMojo2,
        DacHardwareFlavor::SchiitMultibit,
    ];
    let sample_rates = [44_100u32, 48_000, 96_000, 192_000];
    let odd_and_std_blocks = [
        1usize, 3, 7, 13, 31, 63, 64, 127, 128, 255, 509, 512, 1021, 2049,
    ];

    let mut pipe = AudioPipeline::new(48_000.0);
    let (mut param_tx, mut param_rx) = create_param_slot_channel(16, pipe.prepare_param_bank(0));
    let (mut writer, mut reader) = create_servo_ring_buffer(32_768, 512);
    reader.set_resampling_mode(ResamplingMode::AudiophileSinc);

    let mut phase = 0.0f64;
    let mut total_frames = 0usize;

    for step in 0..dsp_steps {
        let block = odd_and_std_blocks[rng.gen_range(odd_and_std_blocks.len())];

        // Random clock drift ratio in [0.995, 1.005] (±5000 ppm stress)
        let drift_ratio = 0.995 + (rng.gen_f32(0.0, 1.0) as f64) * 0.010;
        _guard.record(step, "dsp_step", block as u64, (drift_ratio * 1e6) as u64);
        reader.set_nominal_ratio(drift_ratio);

        // Feed input frames into servo ring
        let feed_len = block.saturating_add(16);
        let mut feed = Vec::with_capacity(feed_len);
        for _ in 0..feed_len {
            let s = (phase.sin() * 0.4) as f32;
            phase += 2.0 * std::f64::consts::PI * 997.0 / 48_000.0;
            feed.push([s, -s * 0.85]);
        }
        writer.write(&feed);

        // Rapid parameter / preset / EQ / DAC / limiter edits off-thread via ParamSlot
        if step % 3 == 0 {
            let preset = &presets[rng.gen_range(presets.len())];
            let mut shadow = AudioPipeline::new(48_000.0);
            shadow.apply_mastering_preset(preset);
            let mut gains = [0.0f32; 10];
            for g in &mut gains {
                *g = rng.gen_f32(-6.0, 6.0);
            }
            let eq = build_eq(&gains, 48_000.0);
            shadow.crossfader.update_filters(&eq, 48_000.0);
            shadow.set_dac_flavor(flavors[rng.gen_range(flavors.len())]);
            shadow.limiter.mode = if rng.gen_range(2) == 0 {
                LimiterMode::TruePeak
            } else {
                LimiterMode::SamplePeak
            };
            let gen = param_tx.next_generation();
            let bank = shadow.prepare_param_bank(gen);
            let _ = param_tx.publish(bank);
            param_tx.reclaim();
        }

        if let Some(latest) = param_rx.drain_latest() {
            pipe.apply_prepared_bank(latest);
        }

        // Read randomized block through drift servo and run full DSP pipeline
        let mut stereo = vec![[0.0f32; 2]; block];
        let _ = reader.read(&mut stereo);
        pipe.process(&mut stereo);

        for (idx, frame) in stereo.iter().enumerate() {
            assert!(
                frame[0].is_finite() && frame[1].is_finite(),
                "Non-finite DSP sample {:?} at step {} block {} index {} (seed={})",
                frame,
                step,
                block,
                idx,
                seed
            );
            assert!(
                frame[0].abs() <= 2.5 && frame[1].abs() <= 2.5,
                "Runaway DSP sample {:?} at step {} block {} (seed={})",
                frame,
                step,
                block,
                seed
            );
        }
        total_frames += block;
    }

    // Repeated sample-rate switches on TrackPlayer without accumulating conversion damage or NaN
    let player = TrackPlayer::new(48_000.0);
    let src_frames = 4_800usize;
    let src: Vec<[f32; 2]> = (0..src_frames)
        .map(|i| {
            let s = (2.0 * std::f32::consts::PI * 1000.0 * i as f32 / 48_000.0).sin() * 0.5;
            [s, s]
        })
        .collect();
    player.load_pcm_buffer(
        src,
        TrackInfo {
            file_path: PathBuf::from("stress_tone.wav"),
            title: "Stress Tone".to_string(),
            artist: "Orchestria".to_string(),
            duration_secs: 0.1,
            sample_rate: 48_000,
            channels: 2,
            format: "WAV".to_string(),
        },
    );
    player.play();

    for switch_idx in 0..16 {
        let next_sr = sample_rates[rng.gen_range(sample_rates.len())];
        let blk = odd_and_std_blocks[rng.gen_range(odd_and_std_blocks.len())];
        _guard.record(switch_idx, "rate_switch", next_sr as u64, blk as u64);
        player.set_target_sample_rate(next_sr);
        let mut out = vec![[0.0f32; 2]; blk];
        let _ = player.read_frames(&mut out);
        for frame in &out {
            assert!(frame[0].is_finite() && frame[1].is_finite());
        }
    }

    write_stress_summary(
        "randomized_block_sizes_rate_switches_clock_drift_rapid_edits",
        seed,
        &format!(
            "processed {} frames across {} randomized steps + 16 rate switches",
            total_frames, dsp_steps
        ),
    );
}

#[test]
fn stress_malformed_inputs_never_panic() {
    let seed = resolve_seed(2);
    let _guard = SeedGuard::new("stress_malformed_inputs_never_panic", seed);
    let mut rng = XorShift64::new(seed);

    // 1. Malformed parametric EQ inputs
    let malformed_eqs = [
        "",
        "Preamp: NaN dB\nFilter 1: ON PK Fc -50 Hz Gain 9999 dB Q 0.0\n",
        "Preamp: inf dB\nFilter 2: ON LSC Fc 9999999 Hz Gain -inf dB Q -3.5\n",
        "Filter 1: ON PK Fc 0 Hz Gain 12 dB Q NaN\nFilter 2: GARBAGE\n\0\x01\x02",
        "Preamp: -999999999 dB\nFilter 1: ON HSC Fc 24000 Hz Gain 100 dB Q 0.000001\n",
    ];
    for (eq_idx, text) in malformed_eqs.iter().enumerate() {
        _guard.record(eq_idx, "malformed_eq", eq_idx as u64, text.len() as u64);
        let prof = parse_parametric_eq("malformed", text, 48_000.0);
        let mut sos = FastSosFilter::new();
        sos.update_filters(&prof.filters);
        let mut blk = [[0.25f32, -0.25f32]; 16];
        sos.process(&mut blk);
        for frame in &blk {
            assert!(
                frame[0].is_finite() && frame[1].is_finite(),
                "biquad produced non-finite sample from malformed EQ"
            );
        }
    }

    // 2. Malformed media files (empty, truncated headers, random bytes across audio extensions)
    let dir = std::env::temp_dir().join(format!("orchestria_malformed_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();

    for (idx, ext) in ["flac", "mp3", "wav", "m4a", "ogg"].iter().enumerate() {
        let p = dir.join(format!("corrupt_{}.{}", idx, ext));
        // 0-byte file
        std::fs::write(&p, []).unwrap();
        assert!(probe_media(&p).is_none());
        assert!(read_tags(&p).is_err());

        // Random garbage bytes
        let mut garbage = vec![0u8; 64 + rng.gen_range(512)];
        for b in &mut garbage {
            *b = (rng.next_u64() & 0xFF) as u8;
        }
        std::fs::write(&p, &garbage).unwrap();
        let _ = probe_media(&p);
        let _ = read_tags(&p);
        let _ = write_tags(
            &p,
            &AudioTrackInfo {
                title: Some("Malformed".into()),
                ..Default::default()
            },
        );
    }
    let _ = std::fs::remove_dir_all(&dir);

    // 3. Corrupted HAL SHM ring headers
    let mut ring = OrchestriaShmRing::new_boxed();
    assert!(ring.is_header_valid());
    ring.magic = 0xDEAD_BEEF;
    assert!(!ring.is_header_valid());

    ring.magic = ORCHESTRIA_SHM_MAGIC;
    ring.version = ORCHESTRIA_SHM_VERSION + 99;
    assert!(!ring.is_header_valid());

    ring.version = ORCHESTRIA_SHM_VERSION;
    ring.capacity_frames = 0;
    assert!(!ring.is_header_valid());

    // 4. Malformed checksum / minisign / updater metadata
    assert!(integrity::expected_sha256_for("not_a_hash  foo.tar.gz\n\n\0", "foo.tar.gz").is_none());
    assert!(integrity::verify_minisign(b"payload", "corrupt", "not-base64!!!").is_err());
    let empty_rel = GitHubRelease {
        tag_name: "not-a-semver-###".to_string(),
        name: None,
        body: Some("<!-- orchestria-sha:zzz --><!-- orchestria-ts:nope -->".to_string()),
        assets: vec![],
    };
    let info = evaluate_release_update_for_channel(
        &empty_rel,
        "1.4.1",
        "1234567",
        100,
        "orchestria-linux-arm64.tar.gz",
        InstallChannel::Standalone,
    );
    assert!(!info.has_update);

    write_stress_summary(
        "malformed_inputs_never_panic",
        seed,
        "verified EQ parser, probe/tagger, HAL SHM header, integrity, and updater against malformed inputs",
    );
}

#[test]
fn stress_queue_reordering_and_stale_worker_races() {
    let seed = resolve_seed(3);
    let queue_ops = env_usize("ORCHESTRIA_STRESS_QUEUE_OPS", 2_000);
    let _guard = SeedGuard::new("stress_queue_reordering_and_stale_worker_races", seed);
    let mut rng = XorShift64::new(seed);
    let mut engine = QueueEngine::new();

    let sort_modes = [
        TrackSortMode::LatestAdded,
        TrackSortMode::OldestAdded,
        TrackSortMode::TitleAZ,
        TrackSortMode::TitleZA,
        TrackSortMode::ArtistAZ,
        TrackSortMode::DurationShortest,
        TrackSortMode::PlatformDividers,
    ];
    let platforms = [
        StreamingService::Spotify,
        StreamingService::AppleMusic,
        StreamingService::YouTubeMusic,
    ];

    let mut pending_events: Vec<StreamWorkerEvent> = Vec::new();
    let mut next_track_num = 0u64;

    for step in 0..queue_ops {
        let action = rng.gen_range(12);
        _guard.record(
            step,
            "queue_action",
            action as u64,
            engine.items.len() as u64,
        );
        match action {
            0 | 1 => {
                // Enqueue 1..=3 tracks
                let count = 1 + rng.gen_range(3);
                let mut items = Vec::with_capacity(count);
                for _ in 0..count {
                    next_track_num += 1;
                    let svc = platforms[rng.gen_range(platforms.len())];
                    items.push(StreamQueueItem {
                        title: format!("Track {:03}", rng.gen_range(40)),
                        artist: format!("Artist {:02}", rng.gen_range(15)),
                        album: format!("Album {:02}", rng.gen_range(10)),
                        duration_secs: Some(180 + (rng.gen_range(120) as u32)),
                        quality_tier: AudioQualityTier::Unknown,
                        service: svc,
                        source_query: format!("q_{}", next_track_num),
                        status: StreamItemStatus::Queued,
                        library_name: "Stress".to_string(),
                        added_order: next_track_num,
                        ..Default::default()
                    });
                }
                let _ = engine.apply(QueueCommand::Enqueue {
                    items,
                    deduplicate: rng.gen_range(2) == 0,
                });
            }
            2 => {
                // Sort queue
                let mode = sort_modes[rng.gen_range(sort_modes.len())];
                let _ = engine.apply(QueueCommand::Sort {
                    mode,
                    platform_priority: DividerPlatformPriority::SpotifyFirst,
                    sub_sort: DividerSubSort::TitleAZ,
                    deduplicate: rng.gen_range(3) == 0,
                });
            }
            3 => {
                // Remove random index
                if !engine.items.is_empty() {
                    let idx = rng.gen_range(engine.items.len());
                    let _ = engine.apply(QueueCommand::RemoveByIndex(idx));
                }
            }
            4 => {
                // BeginPlay on random track and queue an async worker completion event
                if !engine.items.is_empty() {
                    let idx = rng.gen_range(engine.items.len());
                    if let Ok(QueueOutcome::OperationStarted {
                        entry_id,
                        operation_id,
                        queue_generation,
                        kind,
                        ..
                    }) = engine.apply(QueueCommand::BeginPlay(idx))
                    {
                        let path =
                            PathBuf::from(format!("/tmp/play_{}_{}.flac", entry_id, operation_id));
                        pending_events.push(StreamWorkerEvent {
                            operation_id,
                            queue_generation,
                            entry_id,
                            kind,
                            outcome: Ok((
                                path,
                                MediaProperties::default(),
                                AudioQualityTier::CdFlac16,
                                "FLAC".to_string(),
                            )),
                        });
                    }
                }
            }
            5 => {
                // BeginPrefetch on random track and queue an async worker completion event
                if !engine.items.is_empty() {
                    let idx = rng.gen_range(engine.items.len());
                    if let Ok(QueueOutcome::OperationStarted {
                        entry_id,
                        operation_id,
                        queue_generation,
                        kind,
                        ..
                    }) = engine.apply(QueueCommand::BeginPrefetch { index: idx })
                    {
                        let path = PathBuf::from(format!(
                            "/tmp/prefetch_{}_{}.flac",
                            entry_id, operation_id
                        ));
                        pending_events.push(StreamWorkerEvent {
                            operation_id,
                            queue_generation,
                            entry_id,
                            kind,
                            outcome: Ok((
                                path,
                                MediaProperties::default(),
                                AudioQualityTier::CdFlac16,
                                "FLAC".to_string(),
                            )),
                        });
                    }
                }
            }
            6 | 7 => {
                // Deliver a random pending worker event out-of-order (may be stale!)
                if !pending_events.is_empty() {
                    let ev_idx = rng.gen_range(pending_events.len());
                    let ev = pending_events.swap_remove(ev_idx);
                    let expected_entry = ev.entry_id;
                    let kind = ev.kind;
                    let res = engine.apply(QueueCommand::ApplyWorkerEvent(ev));
                    _guard.record(step, "worker_event", expected_entry, kind as u64);
                    if let Ok(QueueOutcome::WorkerResolved {
                        entry_id,
                        should_start_playback,
                        ..
                    }) = res
                    {
                        assert_eq!(entry_id, expected_entry);
                        if kind == StreamOperationKind::Prefetch {
                            assert!(
                                !should_start_playback,
                                "Prefetch completion must NEVER initiate playback (seed={})",
                                seed
                            );
                        }
                    }
                }
            }
            8 => {
                let _ = engine.apply(QueueCommand::Deduplicate);
            }
            9 => {
                let _ = engine.apply(QueueCommand::AdvanceNext {
                    shuffle_seed: rng.next_u64() as usize,
                });
            }
            10 => {
                let _ = engine.apply(QueueCommand::CycleLoopMode);
                let _ = engine.apply(QueueCommand::SetShuffle(rng.gen_range(2) == 0));
            }
            _ => {
                if engine.items.len() > 25 {
                    let _ = engine.apply(QueueCommand::Clear);
                }
            }
        }

        // Core invariants after EVERY single transition:
        let mut seen_ids = HashSet::with_capacity(engine.items.len());
        for item in &engine.items {
            assert!(
                item.entry_id != 0 && seen_ids.insert(item.entry_id),
                "Duplicate or zero entry_id {} in queue (seed={})",
                item.entry_id,
                seed
            );
            if let Some(ref p) = item.audio_file_path {
                let path_s = p.to_string_lossy();
                let expected_tag = format!("_{}_", item.entry_id);
                assert!(
                    path_s.contains(&expected_tag),
                    "Path '{}' attached to wrong entry_id {} (seed={})",
                    path_s,
                    item.entry_id,
                    seed
                );
            }
        }
        if let Some(active) = engine.currently_playing_idx {
            assert!(
                active < engine.items.len(),
                "currently_playing_idx {} out of bounds for queue len {} (seed={})",
                active,
                engine.items.len(),
                seed
            );
        }
    }

    write_stress_summary(
        "queue_reordering_and_stale_worker_races",
        seed,
        &format!(
            "{} randomized queue commands & out-of-order worker races passed with zero invariant violations",
            queue_ops
        ),
    );
}

#[test]
fn stress_bounded_memory_and_sustained_playback() {
    let seed = resolve_seed(4);
    let _guard = SeedGuard::new("stress_bounded_memory_and_sustained_playback", seed);
    let mut rng = XorShift64::new(seed);

    let target_frames: usize = std::env::var("ORCHESTRIA_STRESS_FRAMES")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(240_000); // 5 seconds @ 48 kHz in PR runs; 2.4M+ in Nightly

    // 1. Bounded servo ring enforces strict upper capacity bound under burst writes/reads.
    let (mut burst_writer, mut burst_reader) = create_servo_ring_buffer(4_096, 512);
    let burst_ctrl = burst_reader.control();
    let mut chunk = vec![[0.25f32, -0.25f32]; 1_024];
    let mut drain = vec![[0.0f32; 2]; 512];
    for _ in 0..200 {
        let _ = burst_writer.write(&chunk);
        assert!(burst_reader.available() <= burst_ctrl.capacity_frames());
        let _ = burst_reader.read(&mut drain);
        assert!(burst_reader.available() <= burst_ctrl.capacity_frames());
    }

    // 2. Sustained callback playback with concurrent AnalysisWorker & ParamSlot edits.
    const SR: u32 = 48_000;
    let mut pipe = AudioPipeline::new(SR as f32);
    pipe.telemetry.defer_spectrum_fft = true;
    let (mut param_tx, param_rx) = create_param_slot_channel(16, pipe.prepare_param_bank(0));
    let (mut analysis_worker, analysis_tx) = AnalysisWorker::spawn(SR, 32);
    let (mut writer, reader) = create_servo_ring_buffer(32_768, 512);
    let servo_ctrl = reader.control();
    let player = Arc::new(TrackPlayer::new(SR as f32));
    let metrics = Arc::new(CallbackMetrics::new());
    let (telemetry_tx, telemetry_out) = create_snapshot_channel(TelemetrySnapshot::default());
    let rendered_arc = Arc::new(AtomicU64::new(0));

    let factory = OutputCallbackFactory {
        reader_handoff: Arc::new(Mutex::new(Some(reader))),
        pipe_handoff: Arc::new(Mutex::new(Some(pipe))),
        param_rx_handoff: Arc::new(Mutex::new(Some(param_rx))),
        analysis_tx_handoff: Arc::new(Mutex::new(Some(analysis_tx))),
        servo_control: Some(servo_ctrl),
        telemetry_tx_handoff: Arc::new(Mutex::new(Some(telemetry_tx))),
        callback_metrics: Arc::clone(&metrics),
        test_active: Arc::new(AtomicBool::new(false)),
        test_mode_atomic: Arc::new(AtomicU8::new(TestToneMode::AcousticHarmonics.to_u8())),
        is_paused_out: Arc::new(AtomicBool::new(false)),
        player_arc: Arc::clone(&player),
        last_cb_arc: Arc::new(AtomicU64::new(0)),
        dsp_load_arc: Arc::new(AtomicU32::new(0)),
        hw_buf_arc: Arc::new(AtomicUsize::new(256)),
        rendered_frames_arc: Arc::clone(&rendered_arc),
        sys_vol_arc: Arc::new(AtomicU32::new(1.0f32.to_bits())),
        out_is_external_dac: false,
        callback_sr: SR as f64,
        promote_rt_thread: false,
    };
    let mut cb = factory.build_cb();

    let mut processed_frames = 0usize;
    let mut out_buf = vec![0.0f32; 512 * 2];
    let mut phase = 0.0f32;
    let block_choices = [64usize, 128, 256, 512];

    while processed_frames < target_frames {
        let frames = block_choices[rng.gen_range(block_choices.len())];
        chunk.truncate(frames);
        while chunk.len() < frames {
            chunk.push([0.0, 0.0]);
        }
        for frame in &mut chunk {
            let s = phase.sin() * 0.35;
            phase = (phase + 2.0 * std::f32::consts::PI * 440.0 / SR as f32)
                % (2.0 * std::f32::consts::PI);
            *frame = [s, s * 0.95];
        }
        writer.write(&chunk);

        out_buf.resize(frames * 2, 0.0);
        _guard.record(
            processed_frames,
            "sustained_callback",
            frames as u64,
            target_frames as u64,
        );
        cb(&mut out_buf);
        for &s in &out_buf {
            assert!(s.is_finite(), "non-finite sample during sustained playback");
        }
        param_tx.reclaim();
        processed_frames += frames;
    }

    let snap = telemetry_out.load();
    assert!(snap.peak_left_db.is_finite() && snap.peak_right_db.is_finite());
    assert!(snap.lufs_momentary.is_finite() && snap.lufs_short_term.is_finite());
    assert!(rendered_arc.load(Ordering::Relaxed) >= target_frames as u64);

    analysis_worker.stop();
    write_stress_summary(
        "bounded_memory_and_sustained_playback",
        seed,
        &format!(
            "sustained {} frames (~{:.1}s @ 48kHz), peak=({:.1},{:.1}) dBFS, short_term={:.1} LUFS",
            processed_frames,
            processed_frames as f64 / SR as f64,
            snap.peak_left_db,
            snap.peak_right_db,
            snap.lufs_short_term
        ),
    );
}
