//! Real-time 10-stage audiophile DSP enhancer processor.

use super::gear::{
    AcousticGearProfile, CrossfeedMode, GearCoupling, GearEnclosure, GearFormFactor,
    GearTonalBalance, SpeakerCalibrationTarget, SpeakerPlacement,
};
use super::presets::MasteringPreset;
use crate::dsp::biquad::{BiquadFilter, BiquadFilterType, FastSosFilter, PreparedMiniSosBank};

/// Precomputed off-thread enhancer parameter & coefficient bank (zero heap allocations, `Copy`).
/// Prepared on the UI/control thread and applied directly on the audio thread with zero
/// allocations, zero frees, and zero trigonometric filter recalculations.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PreparedEnhancerBank {
    pub params: EnhancerParams,
    pub sample_rate: f32,
    pub boundary: PreparedMiniSosBank,
    pub mono_bass_side: PreparedMiniSosBank,
    pub air: PreparedMiniSosBank,
    pub punch: PreparedMiniSosBank,
    pub tape_bump: PreparedMiniSosBank,
    pub pultec_low: PreparedMiniSosBank,
    pub pultec_air: PreparedMiniSosBank,
    pub deharsh_band: PreparedMiniSosBank,
    pub deesser_band: PreparedMiniSosBank,
    pub crossfeed: PreparedMiniSosBank,
    pub radar_hpf: PreparedMiniSosBank,
    pub radar_presence: PreparedMiniSosBank,
    pub radar_air: PreparedMiniSosBank,
}

impl PreparedEnhancerBank {
    /// Computes all enhancer filter coefficients off-thread for `(params, sample_rate)`.
    pub fn build(params: EnhancerParams, sample_rate: f32) -> Self {
        let sr = if sample_rate > 0.0 {
            sample_rate
        } else {
            48000.0
        };

        let mut b_buf = [
            BiquadFilter::new(BiquadFilterType::HighPass, 18.0, 0.0, 0.707, sr),
            BiquadFilter::new(BiquadFilterType::LowPass, 21000.0, 0.0, 0.707, sr),
        ];
        let mut b_len = 0usize;
        if params.subsonic_filter {
            let freq = if params.subsonic_freq > 1.0 {
                params.subsonic_freq
            } else {
                18.0
            };
            b_buf[b_len] = BiquadFilter::new(BiquadFilterType::HighPass, freq, 0.0, 0.707, sr);
            b_len += 1;
        }
        if params.ultrasonic_filter && sr >= 88200.0 {
            b_buf[b_len] = BiquadFilter::new(BiquadFilterType::LowPass, 21000.0, 0.0, 0.707, sr);
            b_len += 1;
        }
        let boundary = PreparedMiniSosBank::from_slice(&b_buf[..b_len]);

        let mono_bass_side = if params.mono_bass {
            PreparedMiniSosBank::from_one(BiquadFilter::new(
                BiquadFilterType::HighPass,
                params.mono_bass_freq.clamp(40.0, 300.0),
                0.0,
                0.707,
                sr,
            ))
        } else {
            PreparedMiniSosBank::empty()
        };

        let air = if params.air_clarity_db > 0.01 {
            PreparedMiniSosBank::from_one(BiquadFilter::new(
                BiquadFilterType::HighShelf,
                12000.0,
                params.air_clarity_db,
                0.707,
                sr,
            ))
        } else {
            PreparedMiniSosBank::empty()
        };

        let punch = if params.bass_punch_db > 0.01 {
            PreparedMiniSosBank::from_one(BiquadFilter::new(
                BiquadFilterType::Peaking,
                45.0,
                params.bass_punch_db,
                1.414,
                sr,
            ))
        } else {
            PreparedMiniSosBank::empty()
        };

        let tape_bump = if params.tape_emulation {
            PreparedMiniSosBank::from_one(BiquadFilter::new(
                BiquadFilterType::Peaking,
                50.0,
                (params.tape_drive * 1.5).clamp(0.5, 4.0),
                1.2,
                sr,
            ))
        } else {
            PreparedMiniSosBank::empty()
        };

        let (pultec_low, pultec_air) = if params.pultec_enabled {
            let low = if params.pultec_low_boost > 0.01 {
                PreparedMiniSosBank::from_one(BiquadFilter::new(
                    BiquadFilterType::Peaking,
                    60.0,
                    params.pultec_low_boost,
                    1.0,
                    sr,
                ))
            } else {
                PreparedMiniSosBank::empty()
            };
            let air_p = if params.pultec_air_boost > 0.01 {
                PreparedMiniSosBank::from_one(BiquadFilter::new(
                    BiquadFilterType::HighShelf,
                    params.pultec_air_freq.clamp(8000.0, 22000.0),
                    params.pultec_air_boost,
                    0.707,
                    sr,
                ))
            } else {
                PreparedMiniSosBank::empty()
            };
            (low, air_p)
        } else {
            (PreparedMiniSosBank::empty(), PreparedMiniSosBank::empty())
        };

        let deharsh_band = if params.deharsh_enabled {
            PreparedMiniSosBank::from_one(BiquadFilter::new(
                BiquadFilterType::BandPass,
                params.deharsh_freq.clamp(2000.0, 9000.0),
                0.0,
                2.5,
                sr,
            ))
        } else {
            PreparedMiniSosBank::empty()
        };

        let deesser_band = if params.deesser_enabled {
            PreparedMiniSosBank::from_one(BiquadFilter::new(
                BiquadFilterType::BandPass,
                params.deesser_freq,
                0.0,
                2.0,
                sr,
            ))
        } else {
            PreparedMiniSosBank::empty()
        };

        let crossfeed = if params.crossfeed != CrossfeedMode::Off {
            PreparedMiniSosBank::from_one(BiquadFilter::new(
                BiquadFilterType::LowPass,
                700.0,
                0.0,
                0.707,
                sr,
            ))
        } else {
            PreparedMiniSosBank::empty()
        };

        let (radar_hpf, radar_presence, radar_air) = if params.radar_eq {
            (
                PreparedMiniSosBank::from_one(BiquadFilter::new(
                    BiquadFilterType::HighPass,
                    45.0,
                    0.0,
                    0.707,
                    sr,
                )),
                PreparedMiniSosBank::from_one(BiquadFilter::new(
                    BiquadFilterType::Peaking,
                    2400.0,
                    1.8,
                    2.0,
                    sr,
                )),
                PreparedMiniSosBank::from_one(BiquadFilter::new(
                    BiquadFilterType::HighShelf,
                    10000.0,
                    0.0,
                    0.707,
                    sr,
                )),
            )
        } else {
            (
                PreparedMiniSosBank::empty(),
                PreparedMiniSosBank::empty(),
                PreparedMiniSosBank::empty(),
            )
        };

        Self {
            params,
            sample_rate: sr,
            boundary,
            mono_bass_side,
            air,
            punch,
            tape_bump,
            pultec_low,
            pultec_air,
            deharsh_band,
            deesser_band,
            crossfeed,
            radar_hpf,
            radar_presence,
            radar_air,
        }
    }
}

/// Lightweight, copyable configuration snapshot for sending enhancer updates
/// from the UI thread to the audio-thread-owned `AudiophileEnhancer` without locking.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct EnhancerParams {
    pub enabled: bool,
    pub spatial_width: f32,
    pub tube_warmth: f32,
    pub air_clarity_db: f32,
    pub bass_punch_db: f32,
    pub mono_bass: bool,
    pub mono_bass_freq: f32,
    pub loudness_contour: bool,
    pub crossfeed: CrossfeedMode,
    pub subsonic_filter: bool,
    pub subsonic_freq: f32,
    pub ultrasonic_filter: bool,
    pub deesser_enabled: bool,
    pub deesser_amount: f32,
    pub deesser_freq: f32,
    pub tape_emulation: bool,
    pub tape_drive: f32,
    pub transient_shaper: bool,
    pub transient_attack_db: f32,
    pub transient_sustain_db: f32,
    pub ms_matrix_enabled: bool,
    pub mid_gain_db: f32,
    pub side_gain_db: f32,
    pub side_air_db: f32,
    pub deharsh_enabled: bool,
    pub deharsh_amount: f32,
    pub deharsh_freq: f32,
    pub comp_enabled: bool,
    pub comp_opto_drive: f32,
    pub comp_vca_drive: f32,
    pub pultec_enabled: bool,
    pub pultec_low_boost: f32,
    pub pultec_air_boost: f32,
    pub pultec_air_freq: f32,
    pub game_mode: bool,
    pub radar_eq: bool,
    pub spike_shield: bool,
}

#[derive(Debug, Clone)]
pub struct AudiophileEnhancer {
    pub enabled: bool,
    pub spatial_width: f32,
    pub tube_warmth: f32,
    pub air_clarity_db: f32,
    pub bass_punch_db: f32,
    pub mono_bass: bool,
    pub mono_bass_freq: f32,
    pub loudness_contour: bool,
    pub crossfeed: CrossfeedMode,
    pub subsonic_filter: bool,
    pub subsonic_freq: f32,
    pub ultrasonic_filter: bool,
    pub deesser_enabled: bool,
    pub deesser_amount: f32,
    pub deesser_freq: f32,
    pub deesser_reduction_db: f32,

    pub tape_emulation: bool,
    pub tape_drive: f32,
    pub transient_shaper: bool,
    pub transient_attack_db: f32,
    pub transient_sustain_db: f32,
    pub ms_matrix_enabled: bool,
    pub mid_gain_db: f32,
    pub side_gain_db: f32,
    pub side_air_db: f32,
    pub deharsh_enabled: bool,
    pub deharsh_amount: f32,
    pub deharsh_freq: f32,
    pub deharsh_reduction_db: f32,
    pub comp_enabled: bool,
    pub comp_opto_drive: f32,
    pub comp_vca_drive: f32,
    pub comp_reduction_db: f32,
    pub pultec_enabled: bool,
    pub pultec_low_boost: f32,
    pub pultec_air_boost: f32,
    pub pultec_air_freq: f32,
    pub game_mode: bool,
    pub radar_eq: bool,
    pub spike_shield: bool,

    sample_rate: f32,
    air_filter: FastSosFilter,
    punch_filter: FastSosFilter,
    boundary_filter: FastSosFilter,
    deesser_band_filter: FastSosFilter,
    crossfeed_filter: FastSosFilter,
    mono_bass_side_filter: FastSosFilter,
    tape_bump_filter: FastSosFilter,
    pultec_low_filter: FastSosFilter,
    pultec_air_filter: FastSosFilter,
    deharsh_band_filter: FastSosFilter,
    radar_hpf_filter: FastSosFilter,
    radar_presence_filter: FastSosFilter,
    radar_air_filter: FastSosFilter,

    deesser_env: f32,
    deharsh_env: f32,
    transient_fast_env: [f32; 2],
    transient_slow_env: [f32; 2],
    comp_opto_env: f32,
    comp_vca_env: f32,
    scratch: Vec<[f32; 2]>,
}

impl AudiophileEnhancer {
    pub fn new(sample_rate: f32) -> Self {
        let mut enh = Self {
            enabled: true,
            spatial_width: 1.0,
            tube_warmth: 0.0,
            air_clarity_db: 0.0,
            bass_punch_db: 0.0,
            mono_bass: false,
            mono_bass_freq: 85.0,
            loudness_contour: false,
            crossfeed: CrossfeedMode::Off,
            subsonic_filter: true,
            subsonic_freq: 18.0,
            ultrasonic_filter: true,
            deesser_enabled: false,
            deesser_amount: 0.5,
            deesser_freq: 6500.0,
            deesser_reduction_db: 0.0,
            tape_emulation: false,
            tape_drive: 0.0,
            transient_shaper: false,
            transient_attack_db: 0.0,
            transient_sustain_db: 0.0,
            ms_matrix_enabled: false,
            mid_gain_db: 0.0,
            side_gain_db: 0.0,
            side_air_db: 0.0,
            deharsh_enabled: false,
            deharsh_amount: 0.5,
            deharsh_freq: 3800.0,
            deharsh_reduction_db: 0.0,
            comp_enabled: false,
            comp_opto_drive: 0.0,
            comp_vca_drive: 0.0,
            comp_reduction_db: 0.0,
            pultec_enabled: false,
            pultec_low_boost: 0.0,
            pultec_air_boost: 0.0,
            pultec_air_freq: 16000.0,
            game_mode: false,
            radar_eq: false,
            spike_shield: false,
            sample_rate,
            air_filter: FastSosFilter::new(),
            punch_filter: FastSosFilter::new(),
            boundary_filter: FastSosFilter::new(),
            deesser_band_filter: FastSosFilter::new(),
            crossfeed_filter: FastSosFilter::new(),
            mono_bass_side_filter: FastSosFilter::new(),
            tape_bump_filter: FastSosFilter::new(),
            pultec_low_filter: FastSosFilter::new(),
            pultec_air_filter: FastSosFilter::new(),
            deharsh_band_filter: FastSosFilter::new(),
            radar_hpf_filter: FastSosFilter::new(),
            radar_presence_filter: FastSosFilter::new(),
            radar_air_filter: FastSosFilter::new(),
            deesser_env: 0.0,
            deharsh_env: 0.0,
            transient_fast_env: [0.0, 0.0],
            transient_slow_env: [0.0, 0.0],
            comp_opto_env: 0.0,
            comp_vca_env: 0.0,
            scratch: vec![[0.0f32; 2]; 2048],
        };
        enh.rebuild_filters();
        enh
    }

    /// Prepares an off-thread `PreparedEnhancerBank` containing all precomputed biquad
    /// coefficients so the audio callback applies updates with zero allocations and zero trig.
    pub fn prepare_bank(&self) -> PreparedEnhancerBank {
        PreparedEnhancerBank::build(self.snapshot_params(), self.sample_rate)
    }

    /// Real-time safe update: applies precomputed coefficients and scalar parameters with
    /// zero heap allocations, zero frees, and zero trigonometric calculations.
    #[inline]
    pub fn apply_prepared(&mut self, bank: &PreparedEnhancerBank) {
        let p = &bank.params;
        let same_params = self.snapshot_params() == *p;
        let same_rate = (self.sample_rate - bank.sample_rate).abs() <= 1.0;
        if same_params && same_rate {
            return;
        }
        self.sample_rate = bank.sample_rate;
        self.enabled = p.enabled;
        self.spatial_width = p.spatial_width;
        self.tube_warmth = p.tube_warmth;
        self.air_clarity_db = p.air_clarity_db;
        self.bass_punch_db = p.bass_punch_db;
        self.mono_bass = p.mono_bass;
        self.mono_bass_freq = p.mono_bass_freq;
        self.loudness_contour = p.loudness_contour;
        self.crossfeed = p.crossfeed;
        self.subsonic_filter = p.subsonic_filter;
        self.subsonic_freq = p.subsonic_freq;
        self.ultrasonic_filter = p.ultrasonic_filter;
        self.deesser_enabled = p.deesser_enabled;
        self.deesser_amount = p.deesser_amount;
        self.deesser_freq = p.deesser_freq;
        self.tape_emulation = p.tape_emulation;
        self.tape_drive = p.tape_drive;
        self.transient_shaper = p.transient_shaper;
        self.transient_attack_db = p.transient_attack_db;
        self.transient_sustain_db = p.transient_sustain_db;
        self.ms_matrix_enabled = p.ms_matrix_enabled;
        self.mid_gain_db = p.mid_gain_db;
        self.side_gain_db = p.side_gain_db;
        self.side_air_db = p.side_air_db;
        self.deharsh_enabled = p.deharsh_enabled;
        self.deharsh_amount = p.deharsh_amount;
        self.deharsh_freq = p.deharsh_freq;
        self.comp_enabled = p.comp_enabled;
        self.comp_opto_drive = p.comp_opto_drive;
        self.comp_vca_drive = p.comp_vca_drive;
        self.pultec_enabled = p.pultec_enabled;
        self.pultec_low_boost = p.pultec_low_boost;
        self.pultec_air_boost = p.pultec_air_boost;
        self.pultec_air_freq = p.pultec_air_freq;
        self.game_mode = p.game_mode;
        self.radar_eq = p.radar_eq;
        self.spike_shield = p.spike_shield;

        self.boundary_filter
            .apply_prepared_coeffs(bank.boundary.as_slice());
        self.mono_bass_side_filter
            .apply_prepared_coeffs(bank.mono_bass_side.as_slice());
        self.air_filter.apply_prepared_coeffs(bank.air.as_slice());
        self.punch_filter
            .apply_prepared_coeffs(bank.punch.as_slice());
        self.tape_bump_filter
            .apply_prepared_coeffs(bank.tape_bump.as_slice());
        self.pultec_low_filter
            .apply_prepared_coeffs(bank.pultec_low.as_slice());
        self.pultec_air_filter
            .apply_prepared_coeffs(bank.pultec_air.as_slice());
        self.deharsh_band_filter
            .apply_prepared_coeffs(bank.deharsh_band.as_slice());
        self.deesser_band_filter
            .apply_prepared_coeffs(bank.deesser_band.as_slice());
        self.crossfeed_filter
            .apply_prepared_coeffs(bank.crossfeed.as_slice());
        self.radar_hpf_filter
            .apply_prepared_coeffs(bank.radar_hpf.as_slice());
        self.radar_presence_filter
            .apply_prepared_coeffs(bank.radar_presence.as_slice());
        self.radar_air_filter
            .apply_prepared_coeffs(bank.radar_air.as_slice());
    }

    pub fn set_sample_rate(&mut self, sample_rate: f32) {
        if sample_rate > 0.0 && (self.sample_rate - sample_rate).abs() > 1.0 {
            self.sample_rate = sample_rate;
            self.rebuild_filters();
        }
    }

    pub fn snapshot_params(&self) -> EnhancerParams {
        EnhancerParams {
            enabled: self.enabled,
            spatial_width: self.spatial_width,
            tube_warmth: self.tube_warmth,
            air_clarity_db: self.air_clarity_db,
            bass_punch_db: self.bass_punch_db,
            mono_bass: self.mono_bass,
            mono_bass_freq: self.mono_bass_freq,
            loudness_contour: self.loudness_contour,
            crossfeed: self.crossfeed,
            subsonic_filter: self.subsonic_filter,
            subsonic_freq: self.subsonic_freq,
            ultrasonic_filter: self.ultrasonic_filter,
            deesser_enabled: self.deesser_enabled,
            deesser_amount: self.deesser_amount,
            deesser_freq: self.deesser_freq,
            tape_emulation: self.tape_emulation,
            tape_drive: self.tape_drive,
            transient_shaper: self.transient_shaper,
            transient_attack_db: self.transient_attack_db,
            transient_sustain_db: self.transient_sustain_db,
            ms_matrix_enabled: self.ms_matrix_enabled,
            mid_gain_db: self.mid_gain_db,
            side_gain_db: self.side_gain_db,
            side_air_db: self.side_air_db,
            deharsh_enabled: self.deharsh_enabled,
            deharsh_amount: self.deharsh_amount,
            deharsh_freq: self.deharsh_freq,
            comp_enabled: self.comp_enabled,
            comp_opto_drive: self.comp_opto_drive,
            comp_vca_drive: self.comp_vca_drive,
            pultec_enabled: self.pultec_enabled,
            pultec_low_boost: self.pultec_low_boost,
            pultec_air_boost: self.pultec_air_boost,
            pultec_air_freq: self.pultec_air_freq,
            game_mode: self.game_mode,
            radar_eq: self.radar_eq,
            spike_shield: self.spike_shield,
        }
    }

    /// Non-destructively applies updated configuration parameters while preserving
    /// filter delay states and envelope followers. Only rebuilds filters if params changed.
    pub fn apply_params(&mut self, p: &EnhancerParams) {
        if self.snapshot_params() == *p {
            return;
        }
        self.enabled = p.enabled;
        self.spatial_width = p.spatial_width;
        self.tube_warmth = p.tube_warmth;
        self.air_clarity_db = p.air_clarity_db;
        self.bass_punch_db = p.bass_punch_db;
        self.mono_bass = p.mono_bass;
        self.mono_bass_freq = p.mono_bass_freq;
        self.loudness_contour = p.loudness_contour;
        self.crossfeed = p.crossfeed;
        self.subsonic_filter = p.subsonic_filter;
        self.subsonic_freq = p.subsonic_freq;
        self.ultrasonic_filter = p.ultrasonic_filter;
        self.deesser_enabled = p.deesser_enabled;
        self.deesser_amount = p.deesser_amount;
        self.deesser_freq = p.deesser_freq;
        self.tape_emulation = p.tape_emulation;
        self.tape_drive = p.tape_drive;
        self.transient_shaper = p.transient_shaper;
        self.transient_attack_db = p.transient_attack_db;
        self.transient_sustain_db = p.transient_sustain_db;
        self.ms_matrix_enabled = p.ms_matrix_enabled;
        self.mid_gain_db = p.mid_gain_db;
        self.side_gain_db = p.side_gain_db;
        self.side_air_db = p.side_air_db;
        self.deharsh_enabled = p.deharsh_enabled;
        self.deharsh_amount = p.deharsh_amount;
        self.deharsh_freq = p.deharsh_freq;
        self.comp_enabled = p.comp_enabled;
        self.comp_opto_drive = p.comp_opto_drive;
        self.comp_vca_drive = p.comp_vca_drive;
        self.pultec_enabled = p.pultec_enabled;
        self.pultec_low_boost = p.pultec_low_boost;
        self.pultec_air_boost = p.pultec_air_boost;
        self.pultec_air_freq = p.pultec_air_freq;
        self.game_mode = p.game_mode;
        self.radar_eq = p.radar_eq;
        self.spike_shield = p.spike_shield;
        self.rebuild_filters();
    }

    /// Apply a mastering preset recipe to the enhancer.
    pub fn apply_preset(&mut self, preset: &MasteringPreset) {
        self.spatial_width = preset.spatial_width;
        self.tube_warmth = preset.tube_warmth;
        self.air_clarity_db = preset.air_clarity_db;
        self.bass_punch_db = preset.bass_punch_db;
        self.mono_bass = preset.mono_bass;
        self.mono_bass_freq = preset.mono_bass_freq;
        self.loudness_contour = preset.loudness_contour;
        self.crossfeed = preset.crossfeed;
        self.subsonic_filter = preset.subsonic_filter;
        self.subsonic_freq = 18.0;
        self.ultrasonic_filter = preset.ultrasonic_filter;
        self.deesser_enabled = preset.deesser_enabled;
        self.deesser_amount = preset.deesser_amount;
        self.deesser_freq = preset.deesser_freq;
        self.tape_emulation = preset.tape_emulation;
        self.tape_drive = preset.tape_drive;
        self.transient_shaper = preset.transient_shaper;
        self.transient_attack_db = preset.transient_attack_db;
        self.transient_sustain_db = preset.transient_sustain_db;
        self.ms_matrix_enabled = preset.ms_matrix_enabled;
        self.mid_gain_db = preset.mid_gain_db;
        self.side_gain_db = preset.side_gain_db;
        self.side_air_db = preset.side_air_db;
        self.deharsh_enabled = preset.deharsh_enabled;
        self.deharsh_amount = preset.deharsh_amount;
        self.deharsh_freq = preset.deharsh_freq;
        self.comp_enabled = preset.comp_enabled;
        self.comp_opto_drive = preset.comp_opto_drive;
        self.comp_vca_drive = preset.comp_vca_drive;
        self.pultec_enabled = preset.pultec_enabled;
        self.pultec_low_boost = preset.pultec_low_boost;
        self.pultec_air_boost = preset.pultec_air_boost;
        self.pultec_air_freq = preset.pultec_air_freq;
        self.game_mode = preset.game_mode;
        self.radar_eq = preset.radar_eq;
        self.spike_shield = preset.spike_shield;
        self.rebuild_filters();
    }

    /// Dynamically modulate and apply a preset tailored to the listener's acoustic gear profile.
    pub fn apply_preset_with_gear(&mut self, preset: &MasteringPreset, gear: &AcousticGearProfile) {
        self.apply_preset(preset);

        // 1. Form Factor Adaptations
        match gear.form_factor {
            GearFormFactor::BuiltinLaptopSpeakers => {
                // Built-in Laptop Speakers:
                // 1. Natural stereo widening for small chassis distance: 1.30x-1.50x
                self.spatial_width = (self.spatial_width * 1.35).clamp(1.15, 1.60);
                // 2. Disable headphone crossfeed (speakers already propagate into both ears)
                self.crossfeed = CrossfeedMode::Off;
                // 3. Subsonic protection high-pass at 45Hz to guard micro-woofers against excursion distortion
                self.subsonic_filter = true;
                self.subsonic_freq = 45.0;
                // 4. Do not engage IEM de-harshing or mono-bass clamping
                self.mono_bass = false;

                // 5. Dynamic Placement adaptations
                match gear.speaker_placement {
                    SpeakerPlacement::ElevatedStand => {
                        self.spatial_width = (self.spatial_width * 1.05).clamp(1.15, 1.65);
                    }
                    SpeakerPlacement::SoftSurfaceOrLap => {
                        self.air_clarity_db = (self.air_clarity_db + 0.8).min(6.0);
                    }
                    _ => {}
                }

                // 6. Dynamic Calibration Target adaptations
                match gear.speaker_target {
                    SpeakerCalibrationTarget::VocalClarity => {
                        self.air_clarity_db = (self.air_clarity_db + 1.0).min(6.0);
                        self.deharsh_enabled = true;
                        self.deharsh_amount = (self.deharsh_amount + 0.10).min(1.0);
                    }
                    SpeakerCalibrationTarget::SpatialExpansion => {
                        self.spatial_width = (self.spatial_width * 1.10).clamp(1.20, 1.70);
                    }
                    SpeakerCalibrationTarget::BassProtection => {
                        self.subsonic_freq = 52.0;
                        self.tube_warmth = (self.tube_warmth + 0.08).min(0.5);
                    }
                    SpeakerCalibrationTarget::FlatReference => {}
                }
            }
            GearFormFactor::DesktopBookshelfSpeakers => {
                // Desktop Bookshelf Speakers:
                // 1. True near-field stereo triangle imaging (clean, un-exaggerated 0.95x - 1.25x)
                self.spatial_width = (self.spatial_width * 1.05).clamp(0.85, 1.25);
                // 2. Disable headphone crossfeed
                self.crossfeed = CrossfeedMode::Off;
                // 3. Subsonic protection filter at 35Hz (protect nearfield woofers from subsonic rumble)
                self.subsonic_filter = true;
                self.subsonic_freq = 35.0;
                // 4. Leave natural stereo bass intact for stereo sub-bass imaging
                self.mono_bass = false;

                // 5. Enclosure and boundary adaptations
                if gear.enclosure == GearEnclosure::PortedRear
                    && gear.speaker_placement == SpeakerPlacement::NearWallCorner
                {
                    self.bass_punch_db = (self.bass_punch_db - 1.0).max(0.0);
                }
                if gear.speaker_placement == SpeakerPlacement::DeskSurface {
                    self.deharsh_enabled = true;
                }
            }
            GearFormFactor::InEar => {
                // IEMs bypass pinna: enforce tighter sub-bass mono and gentle spatial cap
                self.mono_bass = true;
                self.mono_bass_freq = self.mono_bass_freq.max(85.0);
                if self.spatial_width > 1.25 {
                    self.spatial_width = 1.25;
                }
                self.deesser_enabled = true;
                self.deesser_amount = (self.deesser_amount + 0.15).min(1.0);
                if self.crossfeed == CrossfeedMode::Off {
                    self.crossfeed = CrossfeedMode::Subtle;
                }
            }
            GearFormFactor::Earbuds => {
                // Open-fit earbuds leak sub-bass: add clean low-end recovery and mild crossfeed
                self.bass_punch_db = (self.bass_punch_db + 2.2).clamp(0.0, 6.0);
                self.pultec_enabled = true;
                self.pultec_low_boost = (self.pultec_low_boost + 1.5).clamp(0.0, 6.0);
                self.spatial_width = self.spatial_width.clamp(0.95, 1.30);
                if self.crossfeed == CrossfeedMode::Off {
                    self.crossfeed = CrossfeedMode::Subtle;
                }
            }
            GearFormFactor::OverEar => {
                match gear.enclosure {
                    GearEnclosure::ClosedBack | GearEnclosure::Anc => {
                        self.spatial_width = (self.spatial_width * 1.15).clamp(0.5, 1.65);
                        self.deharsh_enabled = true;
                        self.deharsh_amount = (self.deharsh_amount + 0.08).min(1.0);
                    }
                    GearEnclosure::SemiOpen => {
                        self.spatial_width = (self.spatial_width * 1.05).clamp(0.5, 1.65);
                        self.bass_punch_db = (self.bass_punch_db + 0.6).clamp(0.0, 6.0);
                    }
                    _ => {
                        // Open-back over-ear: preserve wide natural stage.
                        // Keep the untouched "Universal Reference Gear" baseline uncolored so presets apply verbatim;
                        // user-calibrated open-back headphones get gentle sub-bass support.
                        if gear.id != "universal_reference" {
                            self.bass_punch_db = (self.bass_punch_db + 1.2).clamp(0.0, 6.0);
                        }
                    }
                }
                if gear.coupling == GearCoupling::VelourPads {
                    self.bass_punch_db = (self.bass_punch_db + 0.5).min(6.0);
                }
            }
            GearFormFactor::OnEar => {
                // Supra-aural pads leak low end and accentuate upper-mids
                self.bass_punch_db = (self.bass_punch_db + 1.5).clamp(0.0, 6.0);
                self.deharsh_enabled = true;
                self.deharsh_amount = (self.deharsh_amount + 0.12).min(1.0);
                if self.crossfeed == CrossfeedMode::Off {
                    self.crossfeed = CrossfeedMode::Subtle;
                }
            }
            GearFormFactor::BoneConduction => {
                self.pultec_enabled = true;
                self.pultec_air_boost = (self.pultec_air_boost + 2.0).min(6.0);
                self.transient_shaper = true;
                self.transient_attack_db = (self.transient_attack_db + 1.5).min(5.0);
            }
        }

        // 2. Driver Transducer Adaptations
        if gear.drivers[1] {
            // Planar Magnetic: boost transient attack punch
            self.transient_shaper = true;
            self.transient_attack_db = (self.transient_attack_db + 1.2).min(5.0);
        }
        if gear.drivers[2] {
            // Balanced Armature: soften metallic highs with triode tube warmth
            self.tube_warmth = (self.tube_warmth + 0.08).min(0.6);
        }
        if gear.drivers[3] {
            // Electrostatic: ensure protection filters are active
            self.subsonic_filter = true;
            self.ultrasonic_filter = true;
        }

        // 3. Tonal Balance Adaptations
        let is_speaker = matches!(
            gear.form_factor,
            GearFormFactor::BuiltinLaptopSpeakers | GearFormFactor::DesktopBookshelfSpeakers
        );
        match gear.tonal_balance {
            GearTonalBalance::NeutralStudio => {}
            GearTonalBalance::AnalyticalBright => {
                if !is_speaker {
                    self.deharsh_enabled = true;
                    self.deharsh_amount = (self.deharsh_amount + 0.22).min(1.0);
                    self.air_clarity_db = (self.air_clarity_db - 1.2).max(0.0);
                    self.tube_warmth = (self.tube_warmth + 0.08).min(0.6);
                } else {
                    self.deharsh_enabled = true;
                    self.deharsh_amount = (self.deharsh_amount + 0.12).min(1.0);
                }
            }
            GearTonalBalance::DarkWarm => {
                self.pultec_enabled = true;
                self.pultec_air_boost = (self.pultec_air_boost + 1.6).min(6.0);
                self.air_clarity_db = (self.air_clarity_db + 1.4).clamp(0.0, 6.0);
            }
            GearTonalBalance::BassHeavy => {
                if !is_speaker {
                    self.mono_bass = true;
                    self.mono_bass_freq = 95.0;
                    self.bass_punch_db = (self.bass_punch_db - 1.8).max(0.0);
                    self.air_clarity_db = (self.air_clarity_db + 0.8).clamp(0.0, 6.0);
                } else {
                    self.bass_punch_db = (self.bass_punch_db - 1.2).max(0.0);
                }
            }
            GearTonalBalance::WeakBassThin => {
                self.bass_punch_db = (self.bass_punch_db + 2.4).clamp(0.0, 6.0);
                self.pultec_enabled = true;
                self.pultec_low_boost = (self.pultec_low_boost + 1.6).clamp(0.0, 6.0);
                self.tube_warmth = (self.tube_warmth + 0.06).min(0.6);
            }
            GearTonalBalance::VShaped => {
                // Restore recessed vocals & calm overly aggressive edges
                self.deharsh_enabled = true;
                self.deharsh_amount = (self.deharsh_amount + 0.15).min(1.0);
                self.bass_punch_db = (self.bass_punch_db - 0.8).max(0.0);
                self.air_clarity_db = (self.air_clarity_db + 0.9).clamp(0.0, 6.0);
                self.transient_shaper = true;
                self.transient_attack_db = (self.transient_attack_db + 0.6).min(5.0);
            }
        }

        self.rebuild_filters();
    }

    pub fn rebuild_filters(&mut self) {
        let bank = PreparedEnhancerBank::build(self.snapshot_params(), self.sample_rate);
        self.boundary_filter
            .apply_prepared_coeffs(bank.boundary.as_slice());
        self.mono_bass_side_filter
            .apply_prepared_coeffs(bank.mono_bass_side.as_slice());
        self.air_filter.apply_prepared_coeffs(bank.air.as_slice());
        self.punch_filter
            .apply_prepared_coeffs(bank.punch.as_slice());
        self.tape_bump_filter
            .apply_prepared_coeffs(bank.tape_bump.as_slice());
        self.pultec_low_filter
            .apply_prepared_coeffs(bank.pultec_low.as_slice());
        self.pultec_air_filter
            .apply_prepared_coeffs(bank.pultec_air.as_slice());
        self.deharsh_band_filter
            .apply_prepared_coeffs(bank.deharsh_band.as_slice());
        self.deesser_band_filter
            .apply_prepared_coeffs(bank.deesser_band.as_slice());
        self.crossfeed_filter
            .apply_prepared_coeffs(bank.crossfeed.as_slice());
        self.radar_hpf_filter
            .apply_prepared_coeffs(bank.radar_hpf.as_slice());
        self.radar_presence_filter
            .apply_prepared_coeffs(bank.radar_presence.as_slice());
        self.radar_air_filter
            .apply_prepared_coeffs(bank.radar_air.as_slice());
    }

    /// Process stereo buffer in-place through studio enhancer modules.
    #[inline]
    pub fn process(&mut self, buffer: &mut [[f32; 2]]) {
        if !self.enabled || buffer.is_empty() {
            return;
        }

        // 1. Boundary Guard Filters (Subsonic HPF & Ultrasonic LPF)
        self.boundary_filter.process(buffer);

        // 2. Sub-Bass Mono Consolidation (Elliptical Mono Maker)
        if self.mono_bass {
            let n = buffer.len();
            if self.scratch.len() < n {
                self.scratch.resize(n, [0.0f32; 2]);
            }
            let sc = &mut self.scratch[..n];
            for (i, frame) in buffer.iter().enumerate() {
                let s = (frame[0] - frame[1]) * 0.5;
                sc[i] = [s, s];
            }
            self.mono_bass_side_filter.process(sc);
            for (i, frame) in buffer.iter_mut().enumerate() {
                let m = (frame[0] + frame[1]) * 0.5;
                let s = sc[i][0];
                frame[0] = m + s;
                frame[1] = m - s;
            }
        }

        // 3. Mid/Side Spatial Tilt & 3D Soundstage Width
        let w = self.spatial_width;
        let ms_active = self.ms_matrix_enabled;
        let mid_mult = if ms_active {
            10.0f32.powf(self.mid_gain_db / 20.0)
        } else {
            1.0
        };
        let side_mult = if ms_active {
            10.0f32.powf(self.side_gain_db / 20.0) * w
        } else {
            w
        };
        if (mid_mult - 1.0).abs() > 1e-4 || (side_mult - 1.0).abs() > 1e-4 {
            for frame in buffer.iter_mut() {
                let mid = (frame[0] + frame[1]) * 0.5 * mid_mult;
                let side = (frame[0] - frame[1]) * 0.5 * side_mult;
                frame[0] = mid + side;
                frame[1] = mid - side;
            }
        }

        // 4. Audiophile Headphone Crossfeed (Meier / Bauer HRTF)
        if self.crossfeed != CrossfeedMode::Off {
            let feed_level = match self.crossfeed {
                CrossfeedMode::Subtle => 0.15,
                CrossfeedMode::Standard => 0.28,
                CrossfeedMode::Off => 0.0,
            };
            let n = buffer.len();
            if self.scratch.len() < n {
                self.scratch.resize(n, [0.0f32; 2]);
            }
            let sc = &mut self.scratch[..n];
            sc.copy_from_slice(buffer);
            self.crossfeed_filter.process(sc);
            for (i, frame) in buffer.iter_mut().enumerate() {
                let cross_l = sc[i][0] * feed_level;
                let cross_r = sc[i][1] * feed_level;
                frame[0] += cross_r;
                frame[1] += cross_l;
            }
        }

        // 5. 1/2-Inch Master Tape Emulation (50 Hz Head Bump & Tape Glue)
        if self.tape_emulation {
            self.tape_bump_filter.process(buffer);
            let drive = 1.0 + self.tape_drive * 0.4;
            for frame in buffer.iter_mut() {
                for ch in 0..2 {
                    let x = frame[ch] * drive;
                    let sat = x.tanh();
                    frame[ch] = sat / (1.0 + self.tape_drive * 0.08);
                }
            }
        }

        // 6. Class-A Tube Warmth (Continuous soft-knee saturation, zero DC offset)
        let t = self.tube_warmth;
        if t > 0.001 {
            let drive = 1.0 + t * 1.5;
            for frame in buffer.iter_mut() {
                for ch in 0..2 {
                    let x = frame[ch] * drive;
                    let sign = x.signum();
                    let abs_x = x.abs();
                    let sat = if abs_x < 0.6 {
                        abs_x
                    } else if abs_x < 1.4 {
                        let u = (abs_x - 0.6) / 0.8;
                        0.6 + 0.8 * (u - 0.5 * u * u)
                    } else {
                        1.0 + ((abs_x - 1.4) * 0.2).tanh() * 0.05
                    };
                    let y = sign * sat;
                    let warm = y + t * 0.08 * (y * y - 0.5 * abs_x.min(1.0));
                    frame[ch] = warm / (1.0 + t * 0.25);
                }
            }
        }

        // 7. Aural Air & Sub-Bass Punch & Pultec EQP-1A Velvet Inductor
        self.air_filter.process(buffer);
        self.punch_filter.process(buffer);
        if self.pultec_enabled {
            self.pultec_low_filter.process(buffer);
            self.pultec_air_filter.process(buffer);
        }

        // 8. Transient Attack & Punch Shaper
        if self.transient_shaper
            && (self.transient_attack_db.abs() > 0.05 || self.transient_sustain_db.abs() > 0.05)
        {
            let fast_coeff = 1.0 - (-1.0 / (self.sample_rate * 0.003)).exp();
            let slow_coeff = 1.0 - (-1.0 / (self.sample_rate * 0.040)).exp();
            let atk_scale = self.transient_attack_db / 6.0;
            let sus_scale = self.transient_sustain_db / 6.0;

            for frame in buffer.iter_mut() {
                for ch in 0..2 {
                    let mag = frame[ch].abs();
                    self.transient_fast_env[ch] += (mag - self.transient_fast_env[ch]) * fast_coeff;
                    self.transient_slow_env[ch] += (mag - self.transient_slow_env[ch]) * slow_coeff;
                    let delta = self.transient_fast_env[ch] - self.transient_slow_env[ch];
                    let trans_gain =
                        (1.0 + delta * atk_scale + self.transient_slow_env[ch] * sus_scale)
                            .clamp(0.2, 2.5);
                    frame[ch] *= trans_gain;
                }
            }
        }

        // 9. Dynamic Resonance De-Harshing
        if self.deharsh_enabled {
            let n = buffer.len();
            if self.scratch.len() < n {
                self.scratch.resize(n, [0.0f32; 2]);
            }
            let sc = &mut self.scratch[..n];
            sc.copy_from_slice(buffer);
            self.deharsh_band_filter.process(sc);
            let attack = 1.0 - (-1.0 / (self.sample_rate * 0.002)).exp();
            let release = 1.0 - (-1.0 / (self.sample_rate * 0.040)).exp();
            let threshold = 0.22;
            let mut max_gr = 0.0f32;

            for (i, frame) in buffer.iter_mut().enumerate() {
                let det_level = sc[i][0].abs().max(sc[i][1].abs());
                if det_level > self.deharsh_env {
                    self.deharsh_env += (det_level - self.deharsh_env) * attack;
                } else {
                    self.deharsh_env += (det_level - self.deharsh_env) * release;
                }

                if self.deharsh_env > threshold {
                    let excess = self.deharsh_env - threshold;
                    let gr = (1.0 - (excess * self.deharsh_amount * 2.2)).clamp(0.3, 1.0);
                    frame[0] *= gr;
                    frame[1] *= gr;
                    let gr_db = 20.0 * gr.log10();
                    if gr_db < max_gr {
                        max_gr = gr_db;
                    }
                }
            }
            self.deharsh_reduction_db = max_gr;
        } else {
            self.deharsh_reduction_db = 0.0;
        }

        // 10. Dynamic De-Esser (5.0k - 8.5k Hz Sibilance Limiter)
        if self.deesser_enabled {
            let n = buffer.len();
            if self.scratch.len() < n {
                self.scratch.resize(n, [0.0f32; 2]);
            }
            let sc = &mut self.scratch[..n];
            sc.copy_from_slice(buffer);
            self.deesser_band_filter.process(sc);
            let attack = 1.0 - (-1.0 / (self.sample_rate * 0.002)).exp();
            let release = 1.0 - (-1.0 / (self.sample_rate * 0.050)).exp();
            let threshold = 0.25;

            let mut max_gr = 0.0f32;
            for (i, frame) in buffer.iter_mut().enumerate() {
                let det_level = sc[i][0].abs().max(sc[i][1].abs());
                if det_level > self.deesser_env {
                    self.deesser_env += (det_level - self.deesser_env) * attack;
                } else {
                    self.deesser_env += (det_level - self.deesser_env) * release;
                }

                if self.deesser_env > threshold {
                    let excess = self.deesser_env - threshold;
                    let gr = (1.0 - (excess * self.deesser_amount * 2.0)).clamp(0.2, 1.0);
                    frame[0] *= gr;
                    frame[1] *= gr;
                    let gr_db = 20.0 * gr.log10();
                    if gr_db < max_gr {
                        max_gr = gr_db;
                    }
                }
            }
            self.deesser_reduction_db = max_gr;
        } else {
            self.deesser_reduction_db = 0.0;
        }

        // 11. Dual-Stage Mastering Bus Compressor (Opto Leveler + VCA Discrete Punch)
        if self.comp_enabled && (self.comp_opto_drive > 0.01 || self.comp_vca_drive > 0.01) {
            let opto_atk = 1.0 - (-1.0 / (self.sample_rate * 0.080)).exp();
            let opto_rel = 1.0 - (-1.0 / (self.sample_rate * 0.250)).exp();
            let vca_atk = 1.0 - (-1.0 / (self.sample_rate * 0.020)).exp();
            let vca_rel = 1.0 - (-1.0 / (self.sample_rate * 0.080)).exp();
            let threshold = 0.35;
            let mut max_comp_gr = 0.0f32;

            for frame in buffer.iter_mut() {
                let peak = frame[0].abs().max(frame[1].abs());

                if peak > self.comp_opto_env {
                    self.comp_opto_env += (peak - self.comp_opto_env) * opto_atk;
                } else {
                    self.comp_opto_env += (peak - self.comp_opto_env) * opto_rel;
                }

                if peak > self.comp_vca_env {
                    self.comp_vca_env += (peak - self.comp_vca_env) * vca_atk;
                } else {
                    self.comp_vca_env += (peak - self.comp_vca_env) * vca_rel;
                }

                let opto_gr = if self.comp_opto_env > threshold {
                    1.0 - ((self.comp_opto_env - threshold) * self.comp_opto_drive * 0.6)
                } else {
                    1.0
                }
                .clamp(0.4, 1.0);

                let vca_gr = if self.comp_vca_env > threshold {
                    1.0 - ((self.comp_vca_env - threshold) * self.comp_vca_drive * 0.9)
                } else {
                    1.0
                }
                .clamp(0.4, 1.0);

                let total_gr = (opto_gr * vca_gr).clamp(0.3, 1.0);
                frame[0] *= total_gr;
                frame[1] *= total_gr;

                let gr_db = 20.0 * total_gr.log10();
                if gr_db < max_comp_gr {
                    max_comp_gr = gr_db;
                }
            }
            self.comp_reduction_db = max_comp_gr;
        } else {
            self.comp_reduction_db = 0.0;
        }

        // 12. Footstep & Ability Radar EQ (Esports Gaming Cues)
        if self.radar_eq {
            self.radar_hpf_filter.process(buffer);
            self.radar_presence_filter.process(buffer);
            self.radar_air_filter.process(buffer);
        }

        // 13. Explosive Spike Ear Shield (Fast soft-knee burst suppression)
        if self.spike_shield {
            for frame in buffer.iter_mut() {
                for ch in 0..2 {
                    let s = frame[ch];
                    let abs_s = s.abs();
                    if abs_s > 0.95 {
                        let excess = abs_s - 0.95;
                        let compressed = 0.95 + (excess * 0.20).tanh() * 0.04;
                        frame[ch] = s.signum() * compressed;
                    }
                }
            }
        }
    }
}
