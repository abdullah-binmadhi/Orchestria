//! Mastering preset application, AutoEQ sync, DSP telemetry, and preset persistence.

use std::borrow::Cow;

use crate::autoeq::parse_parametric_eq;
use crate::autoeq::storage::{
    download_raw_preset, save_mastering_preset_to_disk, save_preset_to_disk, OrchestriaPreset,
};
use crate::dsp::biquad::{BiquadFilter, BiquadFilterType};
use crate::dsp::enhancer::MasteringPreset;
use crate::ui::preset_modal::PresetModalState;

use super::{App, FREQS_10_BAND};

impl App {
    /// Automatically synchronizes the active acoustic gear profile to match the active output device
    /// (checking saved linked gears first before falling back to transducer defaults).
    pub fn sync_active_transducer_gear(&mut self) {
        let out_name = self.streamer.active_output_name();
        if let Some(linked) = self.gear_library.find_gear_for_device(&out_name) {
            self.activate_gear_profile(linked, false);
            return;
        }
        let detected = self.streamer.hardware_chip_profile().transducer;
        if let Some(matching_gear) =
            crate::autoeq::storage::load_gear_for_transducer(detected, false)
        {
            self.gear_profile = matching_gear;
            self.apply_mastering_preset_index(self.active_mastering_preset_idx);
            self.sync_dsp_telemetry();
        }
    }

    /// Activates a saved gear profile, re-applies DSP tuning, and gently aligns the Hearing Safety
    /// power tier for the current output device if not yet manually calibrated.
    pub fn activate_gear_profile(
        &mut self,
        mut gear: crate::dsp::enhancer::AcousticGearProfile,
        persist_library: bool,
    ) {
        gear.ensure_id();
        self.gear_library.active_gear_id = Some(gear.id.clone());
        if persist_library {
            let _ = crate::autoeq::storage::save_gear_library(&self.gear_library);
        }
        self.gear_profile = gear.clone();
        self.apply_mastering_preset_index(self.active_mastering_preset_idx);

        // Align hearing safety power profile only if the user hasn't run manual ear matching on this device
        let out_name = self.streamer.active_output_name();
        let has_manual_cal = self
            .hearing_safety
            .config
            .devices
            .get(&out_name)
            .map(|c| c.personal_offset_db.abs() > 0.01)
            .unwrap_or(false);
        if !has_manual_cal && !out_name.is_empty() {
            let recommended = gear.recommended_hearing_drive_profile();
            let entry = self
                .hearing_safety
                .config
                .devices
                .entry(out_name)
                .or_insert_with(|| {
                    crate::dsp::hearing_safety::DeviceHearingCalibration::new(recommended)
                });
            entry.drive_profile = recommended;
            self.hearing_safety.config.save();
        }
        self.sync_dsp_telemetry();
    }

    /// Saves a new or edited gear profile into the multi-gear library and activates it immediately.
    pub fn save_gear_profile_to_library(
        &mut self,
        profile: crate::dsp::enhancer::AcousticGearProfile,
    ) {
        let _ = crate::autoeq::storage::save_gear_for_transducer(&profile);
        let id = self.gear_library.upsert(profile.clone());
        let mut stored = profile;
        stored.id = id;
        let _ = crate::autoeq::storage::save_gear_library(&self.gear_library);
        self.activate_gear_profile(stored, false);
        self.set_status(&format!(
            "Saved & switched to \"{}\" ({} · {})",
            self.gear_profile.name,
            self.gear_profile.form_factor_label(),
            self.gear_profile.tonal_label()
        ));
    }

    /// Deletes a saved gear profile from the library (falling back safely if empty).
    pub fn delete_gear_from_library(&mut self, id: &str) {
        if self.gear_library.delete(id) {
            let _ = crate::autoeq::storage::save_gear_library(&self.gear_library);
            if let Some(active) = self.gear_library.active_gear().cloned() {
                self.activate_gear_profile(active, false);
            }
            if self.gear_dropdown_idx >= self.gear_library.gears.len() {
                self.gear_dropdown_idx = self.gear_library.gears.len().saturating_sub(1);
            }
            self.set_status("Removed saved gear profile.");
        }
    }

    /// Opens the 4-step Gear Wizard pre-filled with smart suggestions for the current output device.
    pub fn open_new_gear_wizard(&mut self) {
        let out_name = self.streamer.active_output_name();
        let suggested =
            crate::dsp::hardware_detect::HardwareChipProfile::suggest_gear_profile_for_device(
                &out_name,
            );
        self.gear_dropdown_open = false;
        self.gear_modal.open_new(&suggested, &out_name);
    }

    /// Opens the 4-step Gear Wizard to edit an existing saved gear profile.
    pub fn open_edit_gear_wizard(&mut self, gear: &crate::dsp::enhancer::AcousticGearProfile) {
        let out_name = self.streamer.active_output_name();
        self.gear_dropdown_open = false;
        self.gear_modal.open_edit(gear, &out_name);
    }

    pub fn apply_mastering_preset_index(&mut self, idx: usize) {
        if idx >= self.mastering_presets.len() {
            return;
        }
        self.active_mastering_preset_idx = idx;
        self.selected_mastering_preset_idx = idx;
        let preset = self.mastering_presets[idx].clone();
        self.band_gains = preset.eq_10_band;
        self.sync_graphic_eq();
        if let Ok(mut pipe) = self.streamer.pipeline.lock() {
            pipe.apply_mastering_preset_with_gear(&preset, &self.gear_profile);
        }
        self.streamer.publish_pipeline_params();
        self.sync_dsp_telemetry();
        self.set_status(&format!(
            "Audiophile Preset Applied: {} (10-Band EQ & Gear Modulated)",
            preset.name
        ));
    }

    pub fn cycle_mastering_preset(&mut self, forward: bool) {
        if self.mastering_presets.is_empty() {
            return;
        }
        let next_idx = if forward {
            (self.active_mastering_preset_idx + 1) % self.mastering_presets.len()
        } else if self.active_mastering_preset_idx == 0 {
            self.mastering_presets.len() - 1
        } else {
            self.active_mastering_preset_idx - 1
        };
        self.apply_mastering_preset_index(next_idx);
    }

    /// Immediately synchronizes active preset name, recipe parameters, target curve, and gear model
    /// into StreamingHub's universal DSP telemetry panel.
    pub fn sync_dsp_telemetry(&mut self) {
        let (active_preset_name, target_curve, filter_count, preamp_db) =
            if let Some(preset) = self.mastering_presets.get(self.active_mastering_preset_idx) {
                let clean_name = preset
                    .name
                    .trim_start_matches(|c: char| c.is_ascii_digit() || c == '.' || c == ' ')
                    .trim();
                let active_filters = preset
                    .eq_10_band
                    .iter()
                    .filter(|&&g| g.abs() > 0.01)
                    .count()
                    .max(10);
                let target = if !preset.target.is_empty() {
                    preset.target.to_string()
                } else {
                    format!(
                        "{:?} Target [{:?}]",
                        self.gear_profile.tonal_balance, self.gear_profile.form_factor
                    )
                };
                (clean_name.to_string(), target, active_filters, 0.0)
            } else if let Some(prof) = self.profiles.get(self.selected_profile_idx) {
                (
                    prof.name.clone(),
                    format!(
                        "{:?} Target [{:?}]",
                        self.gear_profile.tonal_balance, self.gear_profile.form_factor
                    ),
                    prof.filters.len(),
                    prof.preamp_db,
                )
            } else {
                (
                    "Flat Studio Reference".to_string(),
                    "Harman Target Curve".to_string(),
                    0,
                    0.0,
                )
            };

        let (warmth, width, ceiling, pipe_preamp, is_bypassed, active_effects_summary) =
            if let Ok(pipe) = self.streamer.pipeline.lock() {
                let mut traits: Vec<&'static str> = Vec::new();
                if pipe.enhancer.tube_warmth > 0.05 || pipe.enhancer.tape_emulation {
                    traits.push("Warm");
                }
                if pipe.enhancer.spatial_width > 1.05 {
                    traits.push("Wide");
                } else if pipe.enhancer.crossfeed != crate::dsp::enhancer::CrossfeedMode::Off {
                    traits.push("Headphone Blend");
                }
                if pipe.enhancer.bass_punch_db > 0.2
                    || (pipe.enhancer.pultec_enabled && pipe.enhancer.pultec_low_boost > 0.2)
                {
                    traits.push("Deep Bass");
                }
                if pipe.enhancer.air_clarity_db > 0.2
                    || (pipe.enhancer.pultec_enabled && pipe.enhancer.pultec_air_boost > 0.2)
                {
                    traits.push("Crisp Air");
                }
                if pipe.enhancer.game_mode {
                    traits.push("Game Mode");
                }
                let summary = if pipe.bypass {
                    "Original Sound".to_string()
                } else if !traits.is_empty() {
                    traits.into_iter().take(2).collect::<Vec<_>>().join(" & ")
                } else if self.band_gains.iter().any(|&g| g.abs() > 0.2) {
                    "Custom EQ".to_string()
                } else {
                    "Clean Direct".to_string()
                };
                (
                    pipe.enhancer.tube_warmth,
                    pipe.enhancer.spatial_width,
                    20.0 * pipe.limiter.threshold.log10(),
                    pipe.preamp_db,
                    pipe.bypass,
                    summary,
                )
            } else {
                (0.0, 1.0, -0.2, 0.0, false, "Clean Direct".to_string())
            };

        let effective_preamp = if preamp_db.abs() > 0.01 {
            preamp_db
        } else {
            pipe_preamp
        };

        self.streaming_hub.dsp_telemetry = crate::ui::streaming_hub::DspTelemetryInfo {
            active_preset_name,
            target_curve,
            preamp_db: effective_preamp,
            tube_warmth: warmth,
            spatial_width: width,
            limiter_ceiling_db: ceiling,
            filter_count,
            active_gear_model: if self.gear_profile.name.is_empty() {
                "Universal Reference Gear".to_string()
            } else {
                self.gear_profile.name.clone()
            },
            is_bypassed,
            active_effects_summary,
        };
    }

    pub(super) fn sync_graphic_eq(&mut self) {
        let sr = self.streamer.active_sample_rate();
        let mut filters = Vec::with_capacity(10);
        for (i, &freq) in FREQS_10_BAND.iter().enumerate() {
            let gain = self.band_gains[i];
            filters.push(BiquadFilter::new(
                BiquadFilterType::Peaking,
                freq,
                gain,
                1.414,
                sr,
            ));
        }
        if let Ok(mut pipe) = self.streamer.pipeline.lock() {
            pipe.crossfader.update_filters(&filters, sr);
        }
        self.streamer.publish_pipeline_params();
    }

    /// Synchronizes DownloaderState EQ rails, HPF, Air Boost, and bypass directly into the live audio pipeline.
    pub fn sync_downloader_eq(&mut self) {
        let sr = self.streamer.active_sample_rate();
        let mut filters = Vec::with_capacity(12);

        // Keep App's band_gains aligned with DownloaderState's band_gains
        self.band_gains = self.downloader.eq.band_gains;

        if !self.downloader.eq.bypass {
            // High-Pass Filter (30Hz Sub-cut)
            if self.downloader.eq.hpf_30hz {
                filters.push(BiquadFilter::new(
                    BiquadFilterType::HighPass,
                    30.0,
                    0.0,
                    1.414,
                    sr,
                ));
            }

            // 10-Band Graphic EQ Bands
            for (i, &freq) in FREQS_10_BAND.iter().enumerate() {
                let gain = self.downloader.eq.band_gains[i];
                filters.push(BiquadFilter::new(
                    BiquadFilterType::Peaking,
                    freq,
                    gain,
                    1.414,
                    sr,
                ));
            }

            // Air Boost (+3.0dB @ 16kHz High-Shelf)
            if self.downloader.eq.air_boost {
                filters.push(BiquadFilter::new(
                    BiquadFilterType::HighShelf,
                    16000.0,
                    3.0,
                    0.707,
                    sr,
                ));
            }
        }

        if let Ok(mut pipe) = self.streamer.pipeline.lock() {
            pipe.crossfader.update_filters(&filters, sr);
            if !self.downloader.eq.bypass {
                let max_boost = self
                    .downloader
                    .eq
                    .band_gains
                    .iter()
                    .copied()
                    .fold(0.0f32, f32::max);
                let air_boost = if self.downloader.eq.air_boost {
                    3.0
                } else {
                    0.0
                };
                let total_boost = max_boost.max(air_boost);
                if total_boost > 0.1 {
                    pipe.preamp_db = -total_boost;
                }
            }
        }
        self.streamer.publish_pipeline_params();
    }

    /// Master Factory Reset: completely restores EQ, mastering suite, enhancer,
    /// volume/preamp, balance, AutoEQ profile, and sync cushion to pristine defaults.
    pub fn reset_all_settings(&mut self) {
        // 1. Reset 10-band graphic EQ
        self.band_gains = [0.0; 10];
        self.sync_graphic_eq();

        // 2. Reset Audio Pipeline mastering suite & enhancer
        let sr = self.streamer.active_sample_rate();
        if let Ok(mut pipe) = self.streamer.pipeline.lock() {
            pipe.preamp_db = 0.0;
            pipe.volume_boost_db = 0.0;
            pipe.balance = 0.0;
            pipe.bypass = false;
            pipe.enhancer = crate::dsp::enhancer::AudiophileEnhancer::new(sr);
            pipe.limiter = crate::dsp::limiter::BrickwallLimiter::new(sr);
        }
        self.streamer.publish_pipeline_params();

        // 3. Reset AutoEQ profiles and selection
        self.selected_profile_idx = 0;
        self.profile_list_state.select(Some(0));

        // 4. Restore Automatic / Balanced / High Precision Sinc buffering defaults
        let _ = self.streamer.restore_buffering_defaults(true);
        self.streamer.force_resync();

        // 5. Heal CoreAudio routing & unpause
        self.streamer.heal_routing();

        self.set_status("MASTER FACTORY RESET: All settings restored & CoreAudio routing healed.");
    }

    /// Save current active settings across all tabs as a named preset.
    pub fn save_active_settings_as_preset(&mut self, name: &str) {
        let (preamp_db, volume_boost_db, balance, tube_warmth, spatial_width, limiter_ceiling_db) =
            if let Ok(pipe) = self.streamer.pipeline.lock() {
                (
                    pipe.preamp_db,
                    pipe.volume_boost_db,
                    pipe.balance,
                    pipe.enhancer.tube_warmth,
                    pipe.enhancer.spatial_width,
                    20.0 * pipe.limiter.threshold.log10(),
                )
            } else {
                (0.0, 0.0, 0.0, 0.0, 1.0, -0.2)
            };

        let preset = OrchestriaPreset::from_active_state(
            name.to_string(),
            preamp_db,
            volume_boost_db,
            balance,
            tube_warmth,
            spatial_width,
            limiter_ceiling_db,
            self.band_gains,
            None,
        );

        let sr = self.streamer.active_sample_rate();
        let profile = preset.to_profile(sr);
        self.profiles.push(profile.clone());
        self.selected_profile_idx = self.profiles.len() - 1;
        self.profile_list_state
            .select(Some(self.selected_profile_idx));

        if let Ok(mut pipe) = self.streamer.pipeline.lock() {
            pipe.preamp_db = profile.preamp_db;
            pipe.crossfader.update_filters(&profile.filters, sr);
        }
        self.streamer.publish_pipeline_params();

        // Construct and persist full MasteringPreset into PRESET LIBRARY
        let new_mastering = if let Ok(pipe) = self.streamer.pipeline.lock() {
            let enh = &pipe.enhancer;
            let ceil_db = 20.0 * pipe.limiter.threshold.log10();
            MasteringPreset {
                name: Cow::Owned(name.to_string()),
                description: Cow::Owned(format!("User custom preset: {}", name)),
                target: Cow::Borrowed("User Customized"),
                spatial_width: enh.spatial_width,
                tube_warmth: enh.tube_warmth,
                air_clarity_db: enh.air_clarity_db,
                bass_punch_db: enh.bass_punch_db,
                mono_bass: enh.mono_bass,
                mono_bass_freq: enh.mono_bass_freq,
                loudness_contour: enh.loudness_contour,
                crossfeed: enh.crossfeed,
                subsonic_filter: enh.subsonic_filter,
                ultrasonic_filter: enh.ultrasonic_filter,
                deesser_enabled: enh.deesser_enabled,
                deesser_amount: enh.deesser_amount,
                deesser_freq: enh.deesser_freq,
                tape_emulation: enh.tape_emulation,
                tape_drive: enh.tape_drive,
                transient_shaper: enh.transient_shaper,
                transient_attack_db: enh.transient_attack_db,
                transient_sustain_db: enh.transient_sustain_db,
                ms_matrix_enabled: enh.ms_matrix_enabled,
                mid_gain_db: enh.mid_gain_db,
                side_gain_db: enh.side_gain_db,
                side_air_db: enh.side_air_db,
                deharsh_enabled: enh.deharsh_enabled,
                deharsh_amount: enh.deharsh_amount,
                deharsh_freq: enh.deharsh_freq,
                comp_enabled: enh.comp_enabled,
                comp_opto_drive: enh.comp_opto_drive,
                comp_vca_drive: enh.comp_vca_drive,
                pultec_enabled: enh.pultec_enabled,
                pultec_low_boost: enh.pultec_low_boost,
                pultec_air_boost: enh.pultec_air_boost,
                pultec_air_freq: enh.pultec_air_freq,
                limiter_ceiling_dbfs: ceil_db,
                eq_10_band: self.band_gains,
                game_mode: enh.game_mode,
                radar_eq: enh.radar_eq,
                spike_shield: enh.spike_shield,
            }
        } else {
            let mut p = MasteringPreset::all()[0].clone();
            p.name = Cow::Owned(name.to_string());
            p.description = Cow::Owned(format!("User custom preset: {}", name));
            p.target = Cow::Borrowed("User Customized");
            p.eq_10_band = self.band_gains;
            p
        };

        let res_mastering = save_mastering_preset_to_disk(&new_mastering);
        let res_preset = save_preset_to_disk(&preset);

        if let Some(pos) = self
            .mastering_presets
            .iter()
            .position(|p| p.name == new_mastering.name)
        {
            self.mastering_presets[pos] = new_mastering;
            self.selected_mastering_preset_idx = pos;
            self.active_mastering_preset_idx = pos;
        } else {
            self.mastering_presets.push(new_mastering);
            self.selected_mastering_preset_idx = self.mastering_presets.len() - 1;
            self.active_mastering_preset_idx = self.mastering_presets.len() - 1;
        }
        self.sync_dsp_telemetry();

        match (res_mastering, res_preset) {
            (Ok(_), Ok(_)) => {
                self.set_status(&format!(
                    "Saved preset '{}' into PRESET LIBRARY ({} total presets)",
                    name,
                    self.mastering_presets.len()
                ));
            }
            (Ok(_), Err(e)) | (Err(e), Ok(_)) => {
                self.set_status(&format!(
                    "Saved preset '{}' into PRESET LIBRARY ({}) (Disk note: {})",
                    name,
                    self.mastering_presets.len(),
                    e
                ));
            }
            (Err(e1), Err(e2)) => {
                self.set_status(&format!(
                    "Saved preset '{}' in session only (Disk errors: {}, {})",
                    name, e1, e2
                ));
            }
        }
    }

    /// Import raw EqualizerAPO / Squiglink parametric EQ text directly into AutoEQ profiles.
    pub fn import_squiglink_preset(&mut self, name: &str, text: &str) {
        let sr = self.streamer.active_sample_rate();
        let profile = parse_parametric_eq(name, text, sr);

        let (volume_boost_db, balance, tube_warmth, spatial_width, limiter_ceiling_db) =
            if let Ok(pipe) = self.streamer.pipeline.lock() {
                (
                    pipe.volume_boost_db,
                    pipe.balance,
                    pipe.enhancer.tube_warmth,
                    pipe.enhancer.spatial_width,
                    20.0 * pipe.limiter.threshold.log10(),
                )
            } else {
                (0.0, 0.0, 0.0, 1.0, -0.2)
            };

        let preset = OrchestriaPreset::from_active_state(
            name.to_string(),
            profile.preamp_db,
            volume_boost_db,
            balance,
            tube_warmth,
            spatial_width,
            limiter_ceiling_db,
            self.band_gains,
            Some(text.to_string()),
        );

        let _ = save_preset_to_disk(&preset);
        let new_mastering = preset.to_mastering_preset();
        let _ = save_mastering_preset_to_disk(&new_mastering);
        if let Some(pos) = self
            .mastering_presets
            .iter()
            .position(|p| p.name == new_mastering.name)
        {
            self.mastering_presets[pos] = new_mastering;
            self.selected_mastering_preset_idx = pos;
            self.active_mastering_preset_idx = pos;
        } else {
            self.mastering_presets.push(new_mastering);
            self.selected_mastering_preset_idx = self.mastering_presets.len() - 1;
            self.active_mastering_preset_idx = self.mastering_presets.len() - 1;
        }
        self.sync_dsp_telemetry();

        self.profiles.push(profile.clone());
        self.selected_profile_idx = self.profiles.len() - 1;
        self.profile_list_state
            .select(Some(self.selected_profile_idx));

        if let Ok(mut pipe) = self.streamer.pipeline.lock() {
            pipe.preamp_db = profile.preamp_db;
            pipe.crossfader.update_filters(&profile.filters, sr);
        }
        self.streamer.publish_pipeline_params();

        self.set_status(&format!(
            "Imported Squiglink preset: '{}' ({} filters)",
            name,
            profile.filters.len()
        ));
    }

    /// Download and parse parametric preset from a remote URL.
    pub async fn download_preset_from_url(&mut self, name: &str, url: &str) {
        if let PresetModalState::DownloadUrl {
            ref mut is_loading, ..
        } = self.preset_modal
        {
            *is_loading = true;
        }
        self.set_status(&format!("Fetching preset '{}' from {}...", name, url));
        match download_raw_preset(url).await {
            Ok(text) => {
                self.import_squiglink_preset(name, &text);
                self.preset_modal = PresetModalState::Hidden;
                self.set_status(&format!("Downloaded & applied preset '{}'!", name));
            }
            Err(e) => {
                if let PresetModalState::DownloadUrl {
                    ref mut status_msg,
                    ref mut is_loading,
                    ..
                } = self.preset_modal
                {
                    *status_msg = Some(format!("Error: {}", e));
                    *is_loading = false;
                } else {
                    self.set_status(&format!("Preset download error: {}", e));
                }
            }
        }
    }
}
