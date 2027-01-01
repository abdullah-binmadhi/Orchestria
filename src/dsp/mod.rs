//! Digital Signal Processing (DSP) and Audio Pipeline module.

pub mod analysis_worker;
pub mod biquad;
pub mod buffering_storage;
pub mod callback_metrics;
pub mod editor_dsp;
pub mod enhancer;
pub mod hardware_detect;
pub mod hearing_safety;
pub mod limiter;
pub mod player;
pub mod resampler;
pub mod restoration;
pub mod rt_priority;
pub mod servo;
pub mod shm_capture;
pub mod streamer;
pub mod telemetry;
pub mod test_signals;
pub mod transport;
pub mod volume_storage;

pub use analysis_worker::{AnalysisBlock, AnalysisProducer, AnalysisSnapshot, AnalysisWorker};
pub use biquad::{
    BiquadFilter, BiquadFilterType, DualEngineCrossfader, FastSosFilter, PreparedMiniSosBank,
    PreparedSosBank, MAX_SOS_SECTIONS,
};
pub use callback_metrics::{
    create_snapshot_channel, CallbackMetrics, CallbackMetricsSnapshot, LatencyBreakdown,
    LockFreeSnapshot, SnapshotReader, SnapshotWriter,
};
pub use enhancer::{
    AcousticGearProfile, AudiophileEnhancer, CrossfeedMode, DacHardwareFlavor, DacMimickerEngine,
    EnhancerParams, GearCoupling, GearEnclosure, GearFormFactor, GearSourceAmp, GearTonalBalance,
    MasteringPreset, PreparedEnhancerBank,
};
pub use hardware_detect::{
    ChassisAcousticTier, HardwareChipProfile, SoundChipArchitecture, TransducerType,
};
pub use limiter::{BrickwallLimiter, LimiterMode};
pub use player::{
    PlaybackErrorKind, PlaybackOwner, PlaybackSession, TrackCompletion, TrackInfo, TrackPlayer,
    MAX_DECODE_WORKERS,
};
pub use resampler::{
    resample_stereo_hq, AntiAliasSincBank, FixedRateConverter, RateConversionSpec,
    SUPPORTED_SAMPLE_RATES,
};
pub use servo::{create_servo_ring_buffer, ServoControl, ServoReader, ServoWriter};
pub use streamer::{AudioHealthState, AudioStreamer, SyncMode};
pub use telemetry::{
    DiagnosticSnapshot, LoudnessMeasurementLocation, TelemetryEngine, TelemetrySnapshot,
    TELEMETRY_STALE_MS,
};
pub use test_signals::TestSignalGenerator;
pub use transport::{AudioPacketHeader, IpcAudioServer, ORCHESTRIA_SOCKET_PATH};

/// Off-thread prepared, zero-heap DSP parameter bank exchanged over preallocated slots.
///
/// All biquad and enhancer filter coefficients are computed on the control thread so the
/// real-time audio callback applies updates with zero allocations, zero frees, and zero trig.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PreparedPipelineBank {
    pub generation: u64,
    pub sample_rate: f32,
    pub preamp_db: f32,
    pub volume_boost_db: f32,
    pub balance: f32,
    pub bypass: bool,
    pub dac_flavor: DacHardwareFlavor,
    pub limiter_enabled: bool,
    pub limiter_threshold: f32,
    pub limiter_mode: LimiterMode,
    pub eq_bank: PreparedSosBank,
    pub enhancer_bank: PreparedEnhancerBank,
}

/// Control-thread side of a preallocated parameter slot channel.
/// Reclaims retired `Box<PreparedPipelineBank>` slots from the audio thread and reuses them
/// so the real-time audio callback never allocates or drops heap memory.
pub struct ParamSlotProducer {
    to_audio: rtrb::Producer<Box<PreparedPipelineBank>>,
    reclaim_rx: rtrb::Consumer<Box<PreparedPipelineBank>>,
    free_slots: Vec<Box<PreparedPipelineBank>>,
    generation: u64,
}

/// Audio-thread side of a preallocated parameter slot channel.
/// Never allocates and never frees: every retired slot is returned to `reclaim_tx`.
pub struct ParamSlotConsumer {
    from_control: rtrb::Consumer<Box<PreparedPipelineBank>>,
    reclaim_tx: rtrb::Producer<Box<PreparedPipelineBank>>,
    active_slot: Option<Box<PreparedPipelineBank>>,
}

/// Creates a paired preallocated parameter slot channel with `pool_size` slots.
pub fn create_param_slot_channel(
    pool_size: usize,
    initial: PreparedPipelineBank,
) -> (ParamSlotProducer, ParamSlotConsumer) {
    let cap = pool_size.max(8);
    let (to_audio, from_control) = rtrb::RingBuffer::new(cap);
    let (reclaim_tx, reclaim_rx) = rtrb::RingBuffer::new(cap + 2);
    let mut free_slots = Vec::with_capacity(cap);
    for _ in 0..cap {
        free_slots.push(Box::new(initial));
    }
    (
        ParamSlotProducer {
            to_audio,
            reclaim_rx,
            free_slots,
            generation: 0,
        },
        ParamSlotConsumer {
            from_control,
            reclaim_tx,
            active_slot: Some(Box::new(initial)),
        },
    )
}

impl ParamSlotProducer {
    /// Reclaims any retired slots returned by the audio thread back into the control-thread pool.
    pub fn reclaim(&mut self) -> usize {
        let mut count = 0;
        while let Ok(slot) = self.reclaim_rx.pop() {
            self.free_slots.push(slot);
            count += 1;
        }
        count
    }

    pub fn next_generation(&mut self) -> u64 {
        self.generation = self.generation.wrapping_add(1);
        self.generation
    }

    /// Writes `bank` into a preallocated slot and publishes it lock-free to the audio thread.
    /// Returns `Ok(())` on success or `Err(())` if the audio thread hasn't drained yet.
    pub fn publish(&mut self, bank: PreparedPipelineBank) -> Result<(), ()> {
        self.reclaim();
        let mut slot = match self.free_slots.pop() {
            Some(s) => s,
            None => {
                // Control thread fallback (off audio thread): allocate one extra slot if pool was momentarily exhausted.
                Box::new(bank)
            }
        };
        *slot = bank;
        match self.to_audio.push(slot) {
            Ok(()) => Ok(()),
            Err(rtrb::PushError::Full(returned)) => {
                self.free_slots.push(returned);
                Err(())
            }
        }
    }
}

impl ParamSlotConsumer {
    /// Drains all queued parameter slots on the real-time audio thread, retiring superseded slots
    /// back to the control thread without ever calling `drop` on the audio thread.
    /// Returns `Some(&PreparedPipelineBank)` if a new bank was received.
    #[inline]
    pub fn drain_latest(&mut self) -> Option<&PreparedPipelineBank> {
        let mut updated = false;
        while let Ok(new_slot) = self.from_control.pop() {
            if let Some(old_slot) = self.active_slot.replace(new_slot) {
                if let Err(rtrb::PushError::Full(unsent)) = self.reclaim_tx.push(old_slot) {
                    // Should never happen because reclaim ring capacity > pool_size;
                    // swap back so we still avoid dropping on the RT thread.
                    let cur = self.active_slot.replace(unsent);
                    if let Some(c) = cur {
                        let _ = self.reclaim_tx.push(c);
                    }
                    break;
                }
            }
            updated = true;
        }
        if updated {
            self.active_slot.as_deref()
        } else {
            None
        }
    }
}

/// Lightweight snapshot of audio configuration pushed over a lock-free ring
/// from the UI shadow `AudioPipeline` to the audio-thread-owned `AudioPipeline`.
#[derive(Debug, Clone)]
pub struct PipelineParams {
    pub sample_rate: f32,
    pub preamp_db: f32,
    pub volume_boost_db: f32,
    pub balance: f32,
    pub bypass: bool,
    pub dac_flavor: DacHardwareFlavor,
    pub limiter_enabled: bool,
    pub limiter_threshold: f32,
    pub limiter_mode: LimiterMode,
    pub eq_filters: Vec<BiquadFilter>,
    pub enhancer: EnhancerParams,
}

/// Complete mastering audio DSP pipeline.
#[derive(Debug, Clone)]
pub struct AudioPipeline {
    pub sample_rate: f32,
    pub preamp_db: f32,
    pub volume_boost_db: f32,
    pub balance: f32,
    pub bypass: bool,
    pub dac_mimicker: DacMimickerEngine,
    pub crossfader: DualEngineCrossfader,
    pub enhancer: AudiophileEnhancer,
    pub limiter: BrickwallLimiter,
    pub telemetry: TelemetryEngine,
    silent_frames: usize,
}

impl AudioPipeline {
    pub fn new(sample_rate: f32) -> Self {
        Self {
            sample_rate,
            preamp_db: 0.0,
            volume_boost_db: 0.0,
            balance: 0.0,
            bypass: false,
            dac_mimicker: DacMimickerEngine::new(sample_rate),
            crossfader: DualEngineCrossfader::new(),
            enhancer: AudiophileEnhancer::new(sample_rate),
            limiter: BrickwallLimiter::new(sample_rate),
            telemetry: TelemetryEngine::new(sample_rate),
            silent_frames: 0,
        }
    }

    /// Returns `true` when the pipeline is currently idling on sustained silence.
    #[inline]
    pub fn is_idle_silent(&self) -> bool {
        let idle_threshold = (self.sample_rate.max(8000.0) * 0.5) as usize;
        self.silent_frames >= idle_threshold
    }

    /// Process a stereo audio buffer in-place through the full mastering chain.
    #[inline]
    pub fn process(&mut self, buffer: &mut [[f32; 2]]) {
        if buffer.is_empty() {
            return;
        }

        // Silence fast-path: after ~0.5s of pure silence (allowing all IIR/limiter tails to decay),
        // skip the entire DSP & FFT chain until non-silent audio arrives again.
        let is_silent = buffer
            .iter()
            .all(|f| f[0].abs() <= 1e-7 && f[1].abs() <= 1e-7);
        if is_silent {
            let idle_threshold = (self.sample_rate.max(8000.0) * 0.5) as usize;
            self.silent_frames = self.silent_frames.saturating_add(buffer.len());
            if self.silent_frames >= idle_threshold {
                self.telemetry.measurement_location = if self.bypass {
                    LoudnessMeasurementLocation::BypassInput
                } else {
                    LoudnessMeasurementLocation::PostProcessingOutput
                };
                self.telemetry.update_silent_frames(buffer.len());
                return;
            }
        } else {
            self.silent_frames = 0;
        }

        if self.bypass {
            self.telemetry.measurement_location = LoudnessMeasurementLocation::BypassInput;
            self.telemetry
                .set_limiter_metrics(limiter::TruePeakDetector::measure_buffer_dbtp(buffer), 0.0);
            self.telemetry.update(buffer);
            return;
        }

        // 1. DAC/Amp Mimicker Stage (Hardware Filter Profile & Analog Stage Emulation)
        self.dac_mimicker.process(buffer);

        // 2. Preamp & Volume Boost Gain
        let preamp_mult = 10.0f32.powf(self.preamp_db / 20.0);
        let boost_mult = 10.0f32.powf(self.volume_boost_db / 20.0);
        let total_gain = preamp_mult * boost_mult;

        if (total_gain - 1.0).abs() > 1e-4 {
            for frame in buffer.iter_mut() {
                frame[0] *= total_gain;
                frame[1] *= total_gain;
            }
        }

        // 3. Stereo Pan Balance
        let bal = self.balance;
        if bal.abs() > 1e-4 {
            let left_mult = if bal > 0.0 { 1.0 - bal } else { 1.0 };
            let right_mult = if bal < 0.0 { 1.0 + bal } else { 1.0 };
            for frame in buffer.iter_mut() {
                frame[0] *= left_mult;
                frame[1] *= right_mult;
            }
        }

        // 4. Cascaded Biquad EQ (with clickless 15ms crossfade)
        self.crossfader.process(buffer);

        // 5. Studio Audiophile Enhancer Suite
        self.enhancer.process(buffer);

        // 6. Brickwall Limiter (True-Peak lookahead default, or selectable zero-latency Sample-Peak)
        self.limiter.process(buffer);

        // 7. Live Telemetry (Post-processing output)
        self.telemetry.measurement_location = LoudnessMeasurementLocation::PostProcessingOutput;
        let lim_ceiling_db = if self.limiter.threshold > 1e-6 {
            20.0 * self.limiter.threshold.log10()
        } else {
            -96.0
        };
        self.telemetry.set_dynamics_metrics(
            self.limiter.mode,
            self.limiter.lookahead_ms(),
            lim_ceiling_db,
            self.enhancer.deesser_reduction_db,
            self.enhancer.deharsh_reduction_db,
            self.enhancer.comp_reduction_db,
        );
        self.telemetry
            .set_limiter_metrics(self.limiter.true_peak_db(), self.limiter.last_block_gr_db());
        self.telemetry.update(buffer);
    }

    /// Update pipeline sample rate and recalculate dependent DSP filters across all sub-engines.
    pub fn set_sample_rate(&mut self, sample_rate: f32) {
        if sample_rate > 0.0 && (self.sample_rate - sample_rate).abs() > 1.0 {
            self.sample_rate = sample_rate;
            self.dac_mimicker.set_sample_rate(sample_rate);
            self.enhancer.set_sample_rate(sample_rate);
            self.limiter.set_sample_rate(sample_rate);
            self.telemetry.set_sample_rate(sample_rate);
            if !self.crossfader.last_filters().is_empty() {
                let mut filters = self.crossfader.last_filters().to_vec();
                for f in &mut filters {
                    f.sample_rate = sample_rate;
                }
                self.crossfader.update_filters(&filters, sample_rate);
            }
        }
    }

    /// Prepares an off-thread `PreparedPipelineBank` with all biquad & enhancer coefficients
    /// precomputed so the audio thread can apply it with zero allocations, zero frees, and zero trig.
    pub fn prepare_param_bank(&self, generation: u64) -> PreparedPipelineBank {
        PreparedPipelineBank {
            generation,
            sample_rate: self.sample_rate,
            preamp_db: self.preamp_db,
            volume_boost_db: self.volume_boost_db,
            balance: self.balance,
            bypass: self.bypass,
            dac_flavor: self.dac_mimicker.target_flavor,
            limiter_enabled: self.limiter.enabled,
            limiter_threshold: self.limiter.threshold,
            limiter_mode: self.limiter.mode,
            eq_bank: self.crossfader.prepare_bank(self.sample_rate),
            enhancer_bank: self.enhancer.prepare_bank(),
        }
    }

    /// Real-time safe parameter application: zero heap allocations, zero frees, zero trig.
    /// Note: sample-rate transitions require stream reconfiguration on the control thread;
    /// steady-state updates at the active device sample rate never resize buffers.
    #[inline]
    pub fn apply_prepared_bank(&mut self, bank: &PreparedPipelineBank) {
        self.preamp_db = bank.preamp_db;
        self.volume_boost_db = bank.volume_boost_db;
        self.balance = bank.balance;
        self.bypass = bank.bypass;
        self.limiter.enabled = bank.limiter_enabled;
        self.limiter.threshold = bank.limiter_threshold;
        self.limiter.set_mode(bank.limiter_mode);
        if self.dac_mimicker.target_flavor != bank.dac_flavor {
            self.dac_mimicker.set_flavor(bank.dac_flavor);
        }
        self.crossfader.apply_prepared(&bank.eq_bank);
        self.enhancer.apply_prepared(&bank.enhancer_bank);
    }

    pub fn snapshot_params(&self) -> PipelineParams {
        PipelineParams {
            sample_rate: self.sample_rate,
            preamp_db: self.preamp_db,
            volume_boost_db: self.volume_boost_db,
            balance: self.balance,
            bypass: self.bypass,
            dac_flavor: self.dac_mimicker.target_flavor,
            limiter_enabled: self.limiter.enabled,
            limiter_threshold: self.limiter.threshold,
            limiter_mode: self.limiter.mode,
            eq_filters: self.crossfader.last_filters().to_vec(),
            enhancer: self.enhancer.snapshot_params(),
        }
    }

    /// Non-destructively applies configuration updates while preserving live filter states
    /// and smooth crossfade ramps.
    pub fn apply_params(&mut self, p: &PipelineParams) {
        if p.sample_rate > 0.0 && (self.sample_rate - p.sample_rate).abs() > 1.0 {
            self.set_sample_rate(p.sample_rate);
        }
        let eq_bank = PreparedSosBank::from_filters(&p.eq_filters, self.sample_rate);
        let enhancer_bank = PreparedEnhancerBank::build(p.enhancer, self.sample_rate);
        let bank = PreparedPipelineBank {
            generation: 0,
            sample_rate: self.sample_rate,
            preamp_db: p.preamp_db,
            volume_boost_db: p.volume_boost_db,
            balance: p.balance,
            bypass: p.bypass,
            dac_flavor: p.dac_flavor,
            limiter_enabled: p.limiter_enabled,
            limiter_threshold: p.limiter_threshold,
            limiter_mode: p.limiter_mode,
            eq_bank,
            enhancer_bank,
        };
        self.apply_prepared_bank(&bank);
    }

    /// Set the DAC/Amp mimicker flavor.
    pub fn set_dac_flavor(&mut self, flavor: DacHardwareFlavor) {
        self.dac_mimicker.set_flavor(flavor);
    }

    /// Cycle to the next DAC/Amp mimicker flavor.
    pub fn cycle_dac_flavor(&mut self) -> DacHardwareFlavor {
        self.dac_mimicker.cycle_flavor()
    }

    /// Get current target DAC/Amp mimicker flavor.
    pub fn current_dac_flavor(&self) -> DacHardwareFlavor {
        self.dac_mimicker.target_flavor
    }

    /// Apply an audiophile mastering preset recipe across enhancer, preamp headroom, and limiter.
    pub fn apply_mastering_preset(&mut self, preset: &MasteringPreset) {
        self.enhancer.apply_preset(preset);
        self.preamp_db = -preset.recommended_headroom_db();
        self.limiter.threshold = 10.0f32.powf(preset.limiter_ceiling_dbfs / 20.0);
    }

    /// Apply an audiophile mastering preset recipe tailored with the acoustic gear profile.
    pub fn apply_mastering_preset_with_gear(
        &mut self,
        preset: &MasteringPreset,
        gear: &AcousticGearProfile,
    ) {
        self.enhancer.apply_preset_with_gear(preset, gear);
        self.preamp_db = -preset.recommended_headroom_db();
        self.limiter.threshold = 10.0f32.powf(preset.limiter_ceiling_dbfs / 20.0);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_pipeline_passthrough() {
        let mut pipeline = AudioPipeline::new(48000.0);
        let n_samples = 512;
        let mut audio = Vec::with_capacity(n_samples);
        for i in 0..n_samples {
            let t = i as f32 / 48000.0;
            let s = 0.5 * (2.0 * std::f32::consts::PI * 1000.0 * t).sin();
            audio.push([s, s]);
        }

        let input_clone = audio.clone();
        let latency = pipeline.limiter.latency_samples();
        pipeline.process(&mut audio);

        assert_eq!(audio.len(), 512);
        assert!(!audio[0][0].is_nan());
        // Passthrough with flat EQ should preserve signal within 0.05 (aligned for documented limiter lookahead)
        let diff = (audio[100 + latency][0] - input_clone[100][0]).abs();
        assert!(
            diff < 0.05,
            "Expected passthrough diff < 0.05, got {}",
            diff
        );
    }

    #[test]
    fn test_preset_headroom_compensation() {
        let mut pipeline = AudioPipeline::new(48000.0);
        let presets = crate::dsp::enhancer::MasteringPreset::all();
        assert_eq!(presets.len(), 35);

        // Preset 01 (Flat / Pure Direct) should have 0.0 dB headroom for bit-perfect transparent unity gain
        pipeline.apply_mastering_preset(&presets[0]);
        assert_eq!(pipeline.preamp_db, 0.0);

        // Preset 21 (Esports Tactical) must have significant negative preamp headroom to prevent clipping
        pipeline.apply_mastering_preset(&presets[20]);
        assert!(
            pipeline.preamp_db <= -3.0,
            "Expected preamp_db <= -3.0, got {}",
            pipeline.preamp_db
        );

        // Preset 22 (Hip-Hop Sub-Bass Precision) must have safe negative preamp headroom
        pipeline.apply_mastering_preset(&presets[21]);
        assert!(
            pipeline.preamp_db <= -2.5,
            "Expected preamp_db <= -2.5, got {}",
            pipeline.preamp_db
        );
    }

    #[test]
    fn test_esports_tactical_preset_zero_clipping() {
        let mut pipeline = AudioPipeline::new(48000.0);
        let presets = crate::dsp::enhancer::MasteringPreset::all();
        let esports_preset = &presets[20]; // 21. Esports Tactical
        pipeline.apply_mastering_preset(esports_preset);

        // Generate full-scale 0 dBFS signal at 2.4kHz (radar footstep frequency)
        let n_samples = 1024;
        let mut audio = Vec::with_capacity(n_samples);
        for i in 0..n_samples {
            let t = i as f32 / 48000.0;
            let s = (2.0 * std::f32::consts::PI * 2400.0 * t).sin();
            audio.push([s, s]);
        }

        pipeline.process(&mut audio);

        for (i, frame) in audio.iter().enumerate() {
            assert!(!frame[0].is_nan(), "Sample {} L is NaN", i);
            assert!(!frame[1].is_nan(), "Sample {} R is NaN", i);
            assert!(
                frame[0].abs() <= pipeline.limiter.threshold + 1e-4,
                "Sample {} L exceeded limiter threshold: {}",
                i,
                frame[0]
            );
            assert!(
                frame[1].abs() <= pipeline.limiter.threshold + 1e-4,
                "Sample {} R exceeded limiter threshold: {}",
                i,
                frame[1]
            );
        }
    }

    #[test]
    fn test_pipeline_set_sample_rate_syncs_dac_mimicker() {
        let mut pipeline = AudioPipeline::new(48000.0);
        assert_eq!(pipeline.sample_rate, 48000.0);
        assert_eq!(pipeline.dac_mimicker.sample_rate, 48000.0);

        // Switch to 96 kHz (e.g. external DAC high-res audio)
        pipeline.set_sample_rate(96000.0);
        assert_eq!(pipeline.sample_rate, 96000.0);
        assert_eq!(pipeline.dac_mimicker.sample_rate, 96000.0);

        // Switch to 44.1 kHz (CD quality external DAC)
        pipeline.set_sample_rate(44100.0);
        assert_eq!(pipeline.sample_rate, 44100.0);
        assert_eq!(pipeline.dac_mimicker.sample_rate, 44100.0);
    }

    #[test]
    fn test_pipeline_set_sample_rate_propagates_all_subengines() {
        let mut pipeline = AudioPipeline::new(48000.0);
        let eq = vec![
            BiquadFilter::new(BiquadFilterType::Peaking, 1000.0, 2.0, 1.0, 48000.0),
            BiquadFilter::new(BiquadFilterType::HighShelf, 8000.0, 1.5, 0.707, 48000.0),
        ];
        pipeline.crossfader.update_filters(&eq, 48000.0);
        assert_eq!(pipeline.crossfader.last_filters()[0].sample_rate, 48000.0);

        pipeline.set_sample_rate(44100.0);
        assert_eq!(pipeline.sample_rate, 44100.0);
        assert_eq!(pipeline.dac_mimicker.sample_rate, 44100.0);
        assert_eq!(pipeline.crossfader.last_filters()[0].sample_rate, 44100.0);

        let mut buf: Vec<[f32; 2]> = (0..1024)
            .map(|i| {
                let s = 0.4 * (2.0 * std::f32::consts::PI * 440.0 * i as f32 / 44100.0).sin();
                [s, s]
            })
            .collect();
        pipeline.process(&mut buf);
        for (i, frame) in buf.iter().enumerate() {
            assert!(
                frame[0].is_finite() && frame[1].is_finite(),
                "Non-finite sample at {}",
                i
            );
        }
    }

    #[test]
    fn test_pipeline_apply_params_smooth_continuity() {
        let mut live = AudioPipeline::new(48000.0);
        let mut shadow = AudioPipeline::new(48000.0);

        let make_block = |offset: usize, n: usize| -> Vec<[f32; 2]> {
            (0..n)
                .map(|i| {
                    let s = 0.35
                        * (2.0 * std::f32::consts::PI * 440.0 * (offset + i) as f32 / 48000.0)
                            .sin();
                    [s, s]
                })
                .collect()
        };

        let eq_flat = vec![BiquadFilter::new(
            BiquadFilterType::Peaking,
            1000.0,
            0.0,
            1.0,
            48000.0,
        )];
        shadow.crossfader.update_filters(&eq_flat, 48000.0);
        live.apply_params(&shadow.snapshot_params());

        let mut b1 = make_block(0, 512);
        live.process(&mut b1);
        let prev = b1[511][0];

        let eq_boost = vec![BiquadFilter::new(
            BiquadFilterType::Peaking,
            1000.0,
            4.0,
            1.0,
            48000.0,
        )];
        shadow.crossfader.update_filters(&eq_boost, 48000.0);
        shadow.set_dac_flavor(DacHardwareFlavor::IfiZenDac);
        shadow.enhancer.spatial_width = 1.25;
        shadow.enhancer.air_clarity_db = 1.5;
        shadow.enhancer.rebuild_filters();

        live.apply_params(&shadow.snapshot_params());

        let mut b2 = make_block(512, 512);
        live.process(&mut b2);
        assert!(b2.iter().all(|f| f[0].is_finite() && f[1].is_finite()));
        assert!(
            (b2[0][0] - prev).abs() < 0.25,
            "Unexpected click across apply_params boundary: prev={} next={}",
            prev,
            b2[0][0]
        );
    }
}
