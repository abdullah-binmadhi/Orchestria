//! Dedicated off-thread visualization and spectral/THD+N analysis worker.
//!
//! Decouples 2,048-point FFT spectrum rendering and calibrated THD+N stimulus analysis from the
//! real-time audio callback thread:
//! - Audio callback pushes mono-summed blocks into a bounded lock-free `rtrb` ring (`push` never
//!   allocates and never blocks; if the worker falls behind, old display blocks are dropped and
//!   counted in `dropped_blocks` without dropping a single frame of output audio).
//! - Worker thread reuses preallocated `fft_buffer` and `fft_scratch` storage via
//!   `Fft::process_with_scratch` (zero per-FFT heap allocations).
//! - THD+N is strictly gated to a defined calibrated test stimulus (`TestToneMode::Sine1k`,
//!   1 kHz -7.96 dBFS sine) and reports `None` during normal music playback or idle.

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;
use std::thread;
use std::time::Duration;

use rustfft::{num_complex::Complex, FftPlanner};

use super::callback_metrics::{create_snapshot_channel, SnapshotReader};
use super::streamer::TestToneMode;
use super::telemetry::{ISO_32_CENTER_FREQS, SPECTRUM_FFT_SIZE, SPECTRUM_HOP_SIZE};

/// Fixed chunk capacity per lock-free analysis message (zero heap allocations, `Copy`).
pub const ANALYSIS_CHUNK_FRAMES: usize = 256;

/// Lock-free message pushed from the audio callback to the visualization analysis worker.
#[derive(Debug, Clone, Copy)]
pub struct AnalysisBlock {
    pub mono: [f32; ANALYSIS_CHUNK_FRAMES],
    pub len: u16,
    pub sample_rate: u32,
    pub test_tone_active: bool,
    pub test_tone_mode: TestToneMode,
    pub timestamp_epoch_ms: u64,
}

impl Default for AnalysisBlock {
    fn default() -> Self {
        Self {
            mono: [0.0; ANALYSIS_CHUNK_FRAMES],
            len: 0,
            sample_rate: 48_000,
            test_tone_active: false,
            test_tone_mode: TestToneMode::AcousticHarmonics,
            timestamp_epoch_ms: 0,
        }
    }
}

/// Output published asynchronously by `AnalysisWorker` into a lock-free snapshot slot.
#[derive(Debug, Clone, Copy)]
pub struct AnalysisSnapshot {
    pub calibrated_spectrum_32: [f32; 32],
    pub spectrum_32: [f32; 32],
    /// Measured THD+N in percent (`Some` ONLY when calibrated 1 kHz sine stimulus is active).
    pub thd_n_percent: Option<f32>,
    /// Measured THD+N in dB (`Some` ONLY when calibrated 1 kHz sine stimulus is active).
    pub thd_n_db: Option<f32>,
    pub thd_n_stimulus_active: bool,
    pub timestamp_epoch_ms: u64,
    pub fft_frames_analyzed: u64,
}

impl Default for AnalysisSnapshot {
    fn default() -> Self {
        Self {
            calibrated_spectrum_32: [-96.0; 32],
            spectrum_32: [-60.0; 32],
            thd_n_percent: None,
            thd_n_db: None,
            thd_n_stimulus_active: false,
            timestamp_epoch_ms: 0,
            fft_frames_analyzed: 0,
        }
    }
}

/// Real-time audio-thread producer handle for sending visualization samples without blocking.
pub struct AnalysisProducer {
    tx: rtrb::Producer<AnalysisBlock>,
    dropped_blocks: Arc<AtomicU64>,
    dropped_frames: Arc<AtomicU64>,
}

impl AnalysisProducer {
    /// Pushes stereo frames (downmixed to mono) into the bounded visualization ring.
    /// Zero allocations, zero locks, non-blocking: drops visualization data if the ring is full.
    #[inline]
    pub fn push_stereo(
        &mut self,
        stereo: &[[f32; 2]],
        sample_rate: u32,
        test_tone_active: bool,
        test_tone_mode: TestToneMode,
        timestamp_epoch_ms: u64,
    ) {
        let mut offset = 0usize;
        while offset < stereo.len() {
            let chunk = (stereo.len() - offset).min(ANALYSIS_CHUNK_FRAMES);
            let mut block = AnalysisBlock {
                mono: [0.0; ANALYSIS_CHUNK_FRAMES],
                len: chunk as u16,
                sample_rate,
                test_tone_active,
                test_tone_mode,
                timestamp_epoch_ms,
            };
            for i in 0..chunk {
                let f = stereo[offset + i];
                block.mono[i] = (f[0] + f[1]) * 0.5;
            }
            if self.tx.push(block).is_err() {
                self.dropped_blocks.fetch_add(1, Ordering::Relaxed);
                self.dropped_frames
                    .fetch_add(chunk as u64, Ordering::Relaxed);
            }
            offset += chunk;
        }
    }

    pub fn dropped_blocks(&self) -> u64 {
        self.dropped_blocks.load(Ordering::Relaxed)
    }
}

/// Reusable, zero-allocation FFT analyzer state used inside `AnalysisWorker`.
struct WorkerFftState {
    sample_rate: u32,
    fft: Arc<dyn rustfft::Fft<f32>>,
    fft_buffer: Vec<Complex<f32>>,
    fft_scratch: Vec<Complex<f32>>,
    hanning: Vec<f32>,
    hanning_sq_sum: f64,
    ring: Vec<f32>,
    ring_head: usize,
    hop_accum: usize,
    frames_analyzed: u64,
    stimulus_settled_samples: usize,
    calibrated_spectrum_32: [f32; 32],
    spectrum_32: [f32; 32],
}

impl WorkerFftState {
    fn new(sample_rate: u32) -> Self {
        let mut planner = FftPlanner::new();
        let fft = planner.plan_fft_forward(SPECTRUM_FFT_SIZE);
        let scratch_len = fft.get_inplace_scratch_len();
        let hanning: Vec<f32> = (0..SPECTRUM_FFT_SIZE)
            .map(|i| {
                0.5 * (1.0
                    - (2.0 * std::f32::consts::PI * i as f32 / SPECTRUM_FFT_SIZE as f32).cos())
            })
            .collect();
        let hanning_sq_sum: f64 = hanning.iter().map(|&w| (w as f64) * (w as f64)).sum();
        Self {
            sample_rate: sample_rate.max(8_000),
            fft,
            fft_buffer: vec![Complex::new(0.0, 0.0); SPECTRUM_FFT_SIZE],
            fft_scratch: vec![Complex::new(0.0, 0.0); scratch_len],
            hanning,
            hanning_sq_sum,
            ring: vec![0.0f32; SPECTRUM_FFT_SIZE],
            ring_head: 0,
            hop_accum: 0,
            frames_analyzed: 0,
            stimulus_settled_samples: 0,
            calibrated_spectrum_32: [-96.0; 32],
            spectrum_32: [-60.0; 32],
        }
    }

    fn evaluate(&mut self, compute_thd: bool, timestamp_epoch_ms: u64) -> AnalysisSnapshot {
        let mask = SPECTRUM_FFT_SIZE - 1;
        for i in 0..SPECTRUM_FFT_SIZE {
            let s = self.ring[(self.ring_head + i) & mask];
            self.fft_buffer[i] = Complex::new(s * self.hanning[i], 0.0);
        }
        // Reuses preallocated `self.fft_scratch` — zero allocations.
        self.fft
            .process_with_scratch(&mut self.fft_buffer, &mut self.fft_scratch);
        self.frames_analyzed += 1;

        let sr = self.sample_rate.max(8_000) as f64;
        let bin_hz = sr / (SPECTRUM_FFT_SIZE as f64);
        let power_scale = 2.0 / ((SPECTRUM_FFT_SIZE as f64) * self.hanning_sq_sum);
        let half_bins = SPECTRUM_FFT_SIZE / 2;

        for (b, &fc) in ISO_32_CENTER_FREQS.iter().enumerate() {
            let fc_f64 = fc as f64;
            let f_lower = fc_f64 * 0.8908987181403393;
            let f_upper = fc_f64 * 1.122462048309373;
            let nyquist = 0.5 * sr;

            let calibrated_db = if f_lower >= nyquist {
                -96.0f32
            } else {
                let mut start_bin = (f_lower / bin_hz).ceil() as usize;
                let mut end_bin = (f_upper / bin_hz).floor() as usize + 1;
                if start_bin >= end_bin {
                    let nearest = (fc_f64 / bin_hz).round() as usize;
                    start_bin = nearest.clamp(1, half_bins - 1);
                    end_bin = (start_bin + 1).min(half_bins);
                } else {
                    start_bin = start_bin.clamp(1, half_bins - 1);
                    end_bin = end_bin.clamp(start_bin + 1, half_bins);
                }

                let mut sum_sq = 0.0f64;
                for k in start_bin..end_bin {
                    let c = self.fft_buffer[k];
                    sum_sq += (c.re as f64) * (c.re as f64) + (c.im as f64) * (c.im as f64);
                }
                let band_power = sum_sq * power_scale;
                if band_power > 1e-10 {
                    (10.0 * band_power.log10()).clamp(-96.0, 6.0) as f32
                } else {
                    -96.0f32
                }
            };
            self.calibrated_spectrum_32[b] = calibrated_db;
            self.spectrum_32[b] = calibrated_db.clamp(-60.0, 0.0);
        }

        // THD+N strictly reserved for defined calibrated 1 kHz reference sine stimulus
        let (thd_n_percent, thd_n_db) = if compute_thd
            && self.stimulus_settled_samples >= SPECTRUM_FFT_SIZE
        {
            // Exclude +/- 6 bins (~140 Hz) around the 1 kHz fundamental to prevent Hann
            // main-lobe & near-sidelobe leakage on non-bin-centered 48 kHz/2048 FFTs from
            // masquerading as distortion while still capturing 2nd harmonic (2 kHz) & above.
            let fund_bin = (1000.0 / bin_hz).round() as usize;
            let lo = fund_bin.saturating_sub(4).max(1);
            let hi = (fund_bin + 4).min(half_bins - 1);
            let excl_lo = fund_bin.saturating_sub(6);
            let excl_hi = (fund_bin + 6).min(half_bins - 1);

            let mut fund_power = 0.0f64;
            for k in lo..=hi {
                let c = self.fft_buffer[k];
                fund_power += (c.re as f64) * (c.re as f64) + (c.im as f64) * (c.im as f64);
            }
            // Measure harmonics + noise from ~46 Hz (bin 2) up to 20 kHz
            let max_bin = ((20_000.0 / bin_hz).floor() as usize).min(half_bins - 1);
            let mut dist_noise_power = 0.0f64;
            for k in 2..=max_bin {
                if k >= excl_lo && k <= excl_hi {
                    continue;
                }
                let c = self.fft_buffer[k];
                dist_noise_power += (c.re as f64) * (c.re as f64) + (c.im as f64) * (c.im as f64);
            }
            if fund_power > 1e-6 {
                let ratio = (dist_noise_power / fund_power).sqrt().clamp(1e-7, 1.0);
                let pct = (ratio * 100.0) as f32;
                let db = (20.0 * ratio.log10()) as f32;
                (Some(pct), Some(db))
            } else {
                (None, None)
            }
        } else {
            (None, None)
        };

        AnalysisSnapshot {
            calibrated_spectrum_32: self.calibrated_spectrum_32,
            spectrum_32: self.spectrum_32,
            thd_n_percent,
            thd_n_db,
            thd_n_stimulus_active: compute_thd,
            timestamp_epoch_ms,
            fft_frames_analyzed: self.frames_analyzed,
        }
    }
}

/// Handle managing the off-thread visualization analysis worker lifecycle.
pub struct AnalysisWorker {
    stop_flag: Arc<AtomicBool>,
    snapshot: SnapshotReader<AnalysisSnapshot>,
    dropped_blocks: Arc<AtomicU64>,
    dropped_frames: Arc<AtomicU64>,
    thread: Option<thread::JoinHandle<()>>,
}

impl AnalysisWorker {
    /// Spawns a bounded background analysis worker and returns `(AnalysisWorker, AnalysisProducer)`.
    pub fn spawn(sample_rate: u32, ring_capacity_blocks: usize) -> (Self, AnalysisProducer) {
        let cap = ring_capacity_blocks.max(16);
        let (tx, mut rx) = rtrb::RingBuffer::<AnalysisBlock>::new(cap);
        let stop_flag = Arc::new(AtomicBool::new(false));
        let (mut snap_writer, snapshot) = create_snapshot_channel(AnalysisSnapshot::default());
        let dropped_blocks = Arc::new(AtomicU64::new(0));
        let dropped_frames = Arc::new(AtomicU64::new(0));

        let stop_clone = Arc::clone(&stop_flag);
        let initial_sr = sample_rate.max(8_000);

        let handle = thread::Builder::new()
            .name("orchestria-vis-analysis".to_string())
            .spawn(move || {
                let mut state = WorkerFftState::new(initial_sr);
                let mask = SPECTRUM_FFT_SIZE - 1;

                while !stop_clone.load(Ordering::Relaxed) {
                    let avail = rx.slots();
                    if avail == 0 {
                        thread::sleep(Duration::from_millis(4));
                        continue;
                    }

                    // If more than 16 blocks are queued, skip old intermediate FFT computations
                    // and only run FFT on the freshest window so visuals stay live without lagging.
                    let mut latest_ts = 0u64;
                    let mut latest_stimulus = false;
                    let mut ran_hop = false;
                    let mut popped = 0usize;

                    while let Ok(block) = rx.pop() {
                        popped += 1;
                        if block.sample_rate >= 8_000 && block.sample_rate != state.sample_rate {
                            state.sample_rate = block.sample_rate;
                            state.ring.fill(0.0);
                            state.ring_head = 0;
                            state.hop_accum = 0;
                            state.stimulus_settled_samples = 0;
                        }
                        let is_sine1k =
                            block.test_tone_active && block.test_tone_mode == TestToneMode::Sine1k;
                        latest_stimulus = is_sine1k;
                        latest_ts = block.timestamp_epoch_ms;
                        let n = (block.len as usize).min(ANALYSIS_CHUNK_FRAMES);

                        if is_sine1k {
                            state.stimulus_settled_samples =
                                state.stimulus_settled_samples.saturating_add(n);
                        } else {
                            state.stimulus_settled_samples = 0;
                        }

                        for &s in &block.mono[..n] {
                            state.ring[state.ring_head] = s;
                            state.ring_head = (state.ring_head + 1) & mask;
                            state.hop_accum += 1;
                            if state.hop_accum >= SPECTRUM_HOP_SIZE {
                                state.hop_accum -= SPECTRUM_HOP_SIZE;
                                ran_hop = true;
                            }
                        }

                        // Only evaluate immediately when drained or after a bounded batch so old
                        // backlogged displays are cleanly coalesced.
                        if rx.slots() == 0 && ran_hop {
                            let out = state.evaluate(latest_stimulus, latest_ts);
                            snap_writer.publish(out);
                            ran_hop = false;
                        }
                        if popped >= 64 {
                            break;
                        }
                    }

                    if ran_hop {
                        let out = state.evaluate(latest_stimulus, latest_ts);
                        snap_writer.publish(out);
                    }
                }
            })
            .ok();

        let producer = AnalysisProducer {
            tx,
            dropped_blocks: Arc::clone(&dropped_blocks),
            dropped_frames: Arc::clone(&dropped_frames),
        };

        let worker = Self {
            stop_flag,
            snapshot,
            dropped_blocks,
            dropped_frames,
            thread: handle,
        };
        (worker, producer)
    }

    pub fn snapshot(&self) -> AnalysisSnapshot {
        self.snapshot.load()
    }

    pub fn dropped_blocks(&self) -> u64 {
        self.dropped_blocks.load(Ordering::Relaxed)
    }

    pub fn dropped_frames(&self) -> u64 {
        self.dropped_frames.load(Ordering::Relaxed)
    }

    pub fn stop(&mut self) {
        self.stop_flag.store(true, Ordering::SeqCst);
        if let Some(h) = self.thread.take() {
            let _ = h.join();
        }
    }
}

impl Drop for AnalysisWorker {
    fn drop(&mut self) {
        self.stop();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_analysis_worker_measures_thd_only_for_1khz_stimulus() {
        let (mut worker, mut producer) = AnalysisWorker::spawn(48_000, 64);

        // 1. Feed normal audio (test tone inactive) -> THD+N must be None
        let mut buf = vec![[0.0f32; 2]; 512];
        for b in 0..8 {
            for (i, frame) in buf.iter_mut().enumerate() {
                let n = b * 512 + i;
                let s = 0.4 * (2.0 * std::f32::consts::PI * 1000.0 * n as f32 / 48_000.0).sin();
                *frame = [s, s];
            }
            producer.push_stereo(&buf, 48_000, false, TestToneMode::Sine1k, 1000 + b as u64);
        }
        let deadline = std::time::Instant::now() + Duration::from_secs(2);
        let snap_music = loop {
            let snap = worker.snapshot();
            if snap.fft_frames_analyzed > 0 || std::time::Instant::now() >= deadline {
                break snap;
            }
            thread::sleep(Duration::from_millis(5));
        };
        assert!(snap_music.fft_frames_analyzed > 0);
        assert!(
            snap_music.thd_n_percent.is_none(),
            "THD+N must be unavailable when test stimulus is off"
        );
        assert!(!snap_music.thd_n_stimulus_active);

        // 2. Enable calibrated 1 kHz sine stimulus -> THD+N becomes available and very low
        for b in 0..10 {
            for (i, frame) in buf.iter_mut().enumerate() {
                let n = b * 512 + i;
                let s = 0.4 * (2.0 * std::f32::consts::PI * 1000.0 * n as f32 / 48_000.0).sin();
                *frame = [s, s];
            }
            producer.push_stereo(&buf, 48_000, true, TestToneMode::Sine1k, 2000 + b as u64);
        }
        let deadline = std::time::Instant::now() + Duration::from_secs(2);
        let snap_stim = loop {
            let snap = worker.snapshot();
            if (snap.thd_n_stimulus_active && snap.thd_n_percent.is_some())
                || std::time::Instant::now() >= deadline
            {
                break snap;
            }
            thread::sleep(Duration::from_millis(5));
        };
        assert!(snap_stim.thd_n_stimulus_active);
        let pct = snap_stim
            .thd_n_percent
            .expect("THD+N must be present for 1kHz test stimulus");
        assert!(
            pct < 0.5,
            "Clean 1kHz sine should measure low THD+N, got {}%",
            pct
        );

        worker.stop();
    }

    #[test]
    fn test_analysis_producer_drops_old_blocks_without_blocking() {
        let (tx, _rx) = rtrb::RingBuffer::<AnalysisBlock>::new(4);
        let mut prod = AnalysisProducer {
            tx,
            dropped_blocks: Arc::new(AtomicU64::new(0)),
            dropped_frames: Arc::new(AtomicU64::new(0)),
        };
        let audio = vec![[0.25f32, 0.25f32]; 256];
        for i in 0..10 {
            prod.push_stereo(&audio, 48_000, false, TestToneMode::AcousticHarmonics, i);
        }
        assert_eq!(
            prod.dropped_blocks(),
            6,
            "Overflowed blocks must drop without blocking"
        );
    }
}
