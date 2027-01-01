use super::super::render_eq::mastering_controls_for_category;
use super::super::App;
use crate::dsp::enhancer::CrossfeedMode;
use crate::ui::preset_modal::PresetModalState;
use crossterm::event::KeyCode;

impl App {
    pub(in crate::ui::app) fn handle_tab_key(&mut self, code: KeyCode) {
        match self.active_tab {
            0 => match code {
                KeyCode::Left => {
                    self.selected_band = self.selected_band.saturating_sub(1);
                }
                KeyCode::Right => {
                    if self.selected_band < 9 {
                        self.selected_band += 1;
                    }
                }
                KeyCode::Up => {
                    self.band_gains[self.selected_band] =
                        (self.band_gains[self.selected_band] + 0.5).min(12.0);
                    self.sync_graphic_eq();
                }
                KeyCode::Down => {
                    self.band_gains[self.selected_band] =
                        (self.band_gains[self.selected_band] - 0.5).max(-12.0);
                    self.sync_graphic_eq();
                }
                KeyCode::Char('0') => {
                    self.band_gains[self.selected_band] = 0.0;
                    self.sync_graphic_eq();
                }
                KeyCode::Char('r') | KeyCode::Char('R') => {
                    self.band_gains = [0.0; 10];
                    self.sync_graphic_eq();
                    self.set_status("All 10 EQ bands reset to 0.0 dB.");
                }
                _ => {}
            },
            1 => {
                let controls = mastering_controls_for_category(self.mastering_category);
                let cur_pos = controls
                    .iter()
                    .position(|&c| c == self.selected_mastering_idx)
                    .unwrap_or(0);
                match code {
                    KeyCode::Up | KeyCode::Char('k') => {
                        let next_pos = if cur_pos == 0 {
                            controls.len().saturating_sub(1)
                        } else {
                            cur_pos - 1
                        };
                        self.selected_mastering_idx = controls[next_pos];
                    }
                    KeyCode::Down | KeyCode::Char('j') => {
                        let next_pos = (cur_pos + 1) % controls.len();
                        self.selected_mastering_idx = controls[next_pos];
                    }
                    KeyCode::Tab => {
                        self.mastering_category = (self.mastering_category + 1) % 4;
                        let next_ctrls = mastering_controls_for_category(self.mastering_category);
                        self.selected_mastering_idx = next_ctrls[0];
                    }
                    KeyCode::BackTab => {
                        self.mastering_category = if self.mastering_category == 0 {
                            3
                        } else {
                            self.mastering_category - 1
                        };
                        let next_ctrls = mastering_controls_for_category(self.mastering_category);
                        self.selected_mastering_idx = next_ctrls[0];
                    }
                    KeyCode::Right | KeyCode::Char('l') | KeyCode::Enter | KeyCode::Char(' ') => {
                        self.cycle_mastering_control(true);
                    }
                    KeyCode::Left | KeyCode::Char('h') => {
                        self.cycle_mastering_control(false);
                    }
                    KeyCode::Char('r') | KeyCode::Char('R') => {
                        self.reset_all_settings();
                    }
                    _ => {}
                }
            }
            3 => {
                if self.gear_dropdown_open {
                    match code {
                        KeyCode::Esc => {
                            self.gear_dropdown_open = false;
                        }
                        KeyCode::Up => {
                            self.gear_dropdown_idx = self.gear_dropdown_idx.saturating_sub(1);
                        }
                        KeyCode::Down => {
                            if self.gear_dropdown_idx + 1 < self.gear_library.gears.len() {
                                self.gear_dropdown_idx += 1;
                            }
                        }
                        KeyCode::Enter => {
                            if let Some(gear) =
                                self.gear_library.gears.get(self.gear_dropdown_idx).cloned()
                            {
                                self.activate_gear_profile(gear, true);
                                self.gear_dropdown_open = false;
                            }
                        }
                        KeyCode::Char('e') | KeyCode::Char('E') => {
                            if let Some(gear) =
                                self.gear_library.gears.get(self.gear_dropdown_idx).cloned()
                            {
                                self.open_edit_gear_wizard(&gear);
                            }
                        }
                        KeyCode::Char('d') | KeyCode::Char('D') | KeyCode::Delete => {
                            if let Some(id) = self
                                .gear_library
                                .gears
                                .get(self.gear_dropdown_idx)
                                .map(|g| g.id.clone())
                            {
                                self.delete_gear_from_library(&id);
                            }
                        }
                        KeyCode::Char('n') | KeyCode::Char('N') => {
                            self.open_new_gear_wizard();
                        }
                        _ => {}
                    }
                    return;
                }
                match code {
                    KeyCode::Char('g') | KeyCode::Char('G') => {
                        self.open_new_gear_wizard();
                    }
                    KeyCode::Left | KeyCode::PageUp => {
                        self.selected_mastering_preset_idx =
                            self.selected_mastering_preset_idx.saturating_sub(1);
                    }
                    KeyCode::Right | KeyCode::PageDown => {
                        if self.selected_mastering_preset_idx + 1 < self.mastering_presets.len() {
                            self.selected_mastering_preset_idx += 1;
                        }
                    }
                    KeyCode::Up => {
                        self.selected_mastering_preset_idx =
                            self.selected_mastering_preset_idx.saturating_sub(1);
                    }
                    KeyCode::Down => {
                        if self.selected_mastering_preset_idx + 1 < self.mastering_presets.len() {
                            self.selected_mastering_preset_idx += 1;
                        }
                    }
                    KeyCode::Enter => {
                        self.apply_mastering_preset_index(self.selected_mastering_preset_idx);
                    }
                    KeyCode::Char('s') | KeyCode::Char('S') => {
                        self.preset_modal = PresetModalState::new_save_current();
                    }
                    KeyCode::Char('r') | KeyCode::Char('R') => {
                        self.apply_mastering_preset_index(0);
                        self.set_status("Reset Mastering Preset to 01. Studio Reference Baseline.");
                    }
                    KeyCode::Char('v')
                    | KeyCode::Char('V')
                    | KeyCode::Char('f')
                    | KeyCode::Char('F') => {
                        self.autoeq_visual_mode = (self.autoeq_visual_mode + 1) % 5;
                        let mode_name = match self.autoeq_visual_mode {
                            0 => "High-Resolution Braille Curve",
                            1 => "Solid Frequency Response Bars",
                            2 => "Multi-Trace Overlay (Raw / Target / Corrected / Delta)",
                            3 => "Shaded Acoustic Tolerance Corridor (+/-1.5dB)",
                            4 => "Phase & Group Delay Acoustic Curve",
                            _ => "Acoustic Plot",
                        };
                        self.set_status(&format!("AutoEQ Visualizer: {}", mode_name));
                    }
                    _ => {}
                }
            }
            2 => match code {
                KeyCode::Char('.') if self.system_eq_hitboxes.routing_actions_btn.width > 0 => {
                    use crate::ui::context_menu::{ContextMenuState, ContextTarget};
                    let button = self.system_eq_hitboxes.routing_actions_btn;
                    self.context_menu = Some(ContextMenuState::open(
                        ContextTarget::AudioOutput,
                        button.x,
                        button.y,
                    ));
                }
                KeyCode::Up => {
                    let dev = self.streamer.step_output_device(-1);
                    self.routing_device_cache = None;
                    self.sync_active_transducer_gear();
                    self.set_status(&format!("Sound output switched to: {}", dev));
                }
                KeyCode::Down => {
                    let dev = self.streamer.step_output_device(1);
                    self.routing_device_cache = None;
                    self.sync_active_transducer_gear();
                    self.set_status(&format!("Sound output switched to: {}", dev));
                }
                KeyCode::Char('s') | KeyCode::Char('S') | KeyCode::Right | KeyCode::Enter => {
                    let (_, msg) = self.streamer.cycle_sync_mode(true);
                    self.set_status(&msg);
                }
                KeyCode::Left => {
                    let (_, msg) = self.streamer.cycle_sync_mode(false);
                    self.set_status(&msg);
                }
                _ => {}
            },
            4 => {
                self.visuals.handle_key(code);
                match code {
                    KeyCode::Char('b')
                    | KeyCode::Char('B')
                    | KeyCode::Char('v')
                    | KeyCode::Char('V')
                    | KeyCode::Enter => {
                        self.set_status(&format!(
                            "Tile {}: {}",
                            self.visuals.focused_tile + 1,
                            self.visuals.mode.short_label()
                        ));
                    }
                    KeyCode::Char('l') | KeyCode::Char('L') => {
                        self.set_status(&format!("Layout: {}", self.visuals.layout.label()));
                    }
                    KeyCode::Char('r') | KeyCode::Char('R') => {
                        self.set_status("Reset Visuals Studio to Neon Stage showcase.");
                    }
                    _ => {}
                }
            }
            _ => {}
        }
    }

    pub(in crate::ui::app) fn cycle_mastering_control(&mut self, forward: bool) {
        if self.selected_mastering_idx == 16 {
            let (_, msg) = self.streamer.toggle_input_capture();
            self.set_status(&msg);
            return;
        }
        if self.selected_mastering_idx == 17 {
            let (_, msg) = self.streamer.toggle_game_mode();
            self.set_status(&msg);
            return;
        }
        let mut status_msg: Option<&str> = None;
        if let Ok(mut pipe) = self.streamer.pipeline.lock() {
            match self.selected_mastering_idx {
                0 => {
                    // 3D Soundstage Width: 50% to 200%
                    let delta = if forward { 0.10 } else { -0.10 };
                    let new_w = ((pipe.enhancer.spatial_width + delta) * 100.0).round() / 100.0;
                    pipe.enhancer.spatial_width = new_w.clamp(0.5, 2.0);
                }
                1 => {
                    // Class-A Tube Warmth: 0.0 to 0.60
                    let step = if forward { 0.05 } else { -0.05 };
                    let new_t = ((pipe.enhancer.tube_warmth + step) * 100.0).round() / 100.0;
                    pipe.enhancer.tube_warmth = new_t.clamp(0.0, 0.6);
                }
                2 => {
                    // Aural Air: 0.0 to +6.0 dB
                    let step = if forward { 0.5 } else { -0.5 };
                    pipe.enhancer.air_clarity_db =
                        (pipe.enhancer.air_clarity_db + step).clamp(0.0, 6.0);
                    pipe.enhancer.rebuild_filters();
                }
                3 => {
                    // Sub-Bass Punch: 0.0 to +6.0 dB
                    let step = if forward { 0.5 } else { -0.5 };
                    pipe.enhancer.bass_punch_db =
                        (pipe.enhancer.bass_punch_db + step).clamp(0.0, 6.0);
                    pipe.enhancer.rebuild_filters();
                }
                4 => {
                    // Sub-Bass Mono Consolidation
                    if !pipe.enhancer.mono_bass {
                        pipe.enhancer.mono_bass = true;
                        pipe.enhancer.mono_bass_freq = 85.0;
                    } else if pipe.enhancer.mono_bass_freq < 110.0 {
                        pipe.enhancer.mono_bass_freq += 10.0;
                    } else {
                        pipe.enhancer.mono_bass = false;
                    }
                    pipe.enhancer.rebuild_filters();
                }
                5 => {
                    // Headphone Crossfeed
                    pipe.enhancer.crossfeed = match pipe.enhancer.crossfeed {
                        CrossfeedMode::Off => CrossfeedMode::Subtle,
                        CrossfeedMode::Subtle => CrossfeedMode::Standard,
                        CrossfeedMode::Standard => CrossfeedMode::Off,
                    };
                    pipe.enhancer.rebuild_filters();
                }
                6 => {
                    // 1/2-Inch Master Tape Emulation
                    if !pipe.enhancer.tape_emulation {
                        pipe.enhancer.tape_emulation = true;
                        pipe.enhancer.tape_drive = 1.0;
                    } else if pipe.enhancer.tape_drive < 2.0 {
                        pipe.enhancer.tape_drive += 0.4;
                    } else {
                        pipe.enhancer.tape_emulation = false;
                        pipe.enhancer.tape_drive = 0.0;
                    }
                    pipe.enhancer.rebuild_filters();
                }
                7 => {
                    // Pultec EQP-1A Velvet Air
                    if !pipe.enhancer.pultec_enabled {
                        pipe.enhancer.pultec_enabled = true;
                        pipe.enhancer.pultec_air_boost = 1.5;
                        pipe.enhancer.pultec_air_freq = 16000.0;
                        pipe.enhancer.pultec_low_boost = 1.0;
                    } else if pipe.enhancer.pultec_air_boost < 3.0 {
                        pipe.enhancer.pultec_air_boost += 0.5;
                    } else {
                        pipe.enhancer.pultec_enabled = false;
                        pipe.enhancer.pultec_air_boost = 0.0;
                    }
                    pipe.enhancer.rebuild_filters();
                }
                8 => {
                    // Transient Attack & Punch
                    if !pipe.enhancer.transient_shaper {
                        pipe.enhancer.transient_shaper = true;
                        pipe.enhancer.transient_attack_db = 1.5;
                    } else if pipe.enhancer.transient_attack_db < 3.5 {
                        pipe.enhancer.transient_attack_db += 1.0;
                    } else {
                        pipe.enhancer.transient_shaper = false;
                        pipe.enhancer.transient_attack_db = 0.0;
                    }
                }
                9 => {
                    // Dynamic De-Harshing & De-Esser
                    pipe.enhancer.deharsh_enabled = !pipe.enhancer.deharsh_enabled;
                    pipe.enhancer.deesser_enabled = pipe.enhancer.deharsh_enabled;
                    pipe.enhancer.rebuild_filters();
                }
                10 => {
                    // Dual-Stage Bus Compressor
                    if !pipe.enhancer.comp_enabled {
                        pipe.enhancer.comp_enabled = true;
                        pipe.enhancer.comp_opto_drive = 0.35;
                        pipe.enhancer.comp_vca_drive = 0.0;
                    } else if pipe.enhancer.comp_vca_drive < 0.01 {
                        pipe.enhancer.comp_vca_drive = 0.40;
                    } else {
                        pipe.enhancer.comp_enabled = false;
                        pipe.enhancer.comp_opto_drive = 0.0;
                        pipe.enhancer.comp_vca_drive = 0.0;
                    }
                }
                11 => {
                    // Boundary Guard Filters
                    pipe.enhancer.subsonic_filter = !pipe.enhancer.subsonic_filter;
                    pipe.enhancer.ultrasonic_filter = pipe.enhancer.subsonic_filter;
                    pipe.enhancer.rebuild_filters();
                }
                12 => {
                    // Sample-Peak Brickwall Limiter
                    pipe.limiter.enabled = !pipe.limiter.enabled;
                }
                13 => {
                    // Fletcher-Munson Dynamic Loudness Contour (ISO 226)
                    pipe.enhancer.loudness_contour = !pipe.enhancer.loudness_contour;
                    pipe.enhancer.rebuild_filters();
                }
                14 => {
                    // Mid/Side Spatial Matrix & Air
                    pipe.enhancer.ms_matrix_enabled = !pipe.enhancer.ms_matrix_enabled;
                    if pipe.enhancer.ms_matrix_enabled && pipe.enhancer.side_air_db < 0.1 {
                        pipe.enhancer.side_air_db = 1.5;
                    }
                }
                15 => {
                    // Pultec Low-End Transformer Boost
                    if !pipe.enhancer.pultec_enabled {
                        pipe.enhancer.pultec_enabled = true;
                        pipe.enhancer.pultec_low_boost = 1.5;
                    } else if pipe.enhancer.pultec_low_boost < 4.0 {
                        let step = if forward { 1.0 } else { -1.0 };
                        pipe.enhancer.pultec_low_boost =
                            (pipe.enhancer.pultec_low_boost + step).clamp(0.0, 5.0);
                    } else {
                        pipe.enhancer.pultec_low_boost = 0.0;
                    }
                    pipe.enhancer.rebuild_filters();
                }
                18 => {
                    // Footstep & Ability Radar EQ
                    pipe.enhancer.radar_eq = !pipe.enhancer.radar_eq;
                    pipe.enhancer.rebuild_filters();
                    status_msg = Some(if pipe.enhancer.radar_eq {
                        "Esports Radar EQ: ON (+4.5dB footsteps/reloads/spells, 45Hz sub rumble cut)."
                    } else {
                        "Esports Radar EQ: OFF."
                    });
                }
                19 => {
                    // Explosive Spike Ear Shield
                    pipe.enhancer.spike_shield = !pipe.enhancer.spike_shield;
                    status_msg = Some(if pipe.enhancer.spike_shield {
                        "Explosive Spike Ear Shield: ON (-6dB instantaneous soft-knee burst clamp)."
                    } else {
                        "Explosive Spike Ear Shield: OFF."
                    });
                }
                _ => {}
            }
        }
        self.streamer.publish_pipeline_params();
        if let Some(msg) = status_msg {
            self.set_status(msg);
        }
    }

    /// Sets a continuous Sound Enhancer slider directly from a 0.0..=1.0 click ratio.
    /// Returns `true` if the control is a continuous slider (and was updated), `false` for toggles/pills.
    pub(in crate::ui::app) fn set_mastering_slider_ratio(
        &mut self,
        ctrl_idx: usize,
        ratio: f32,
    ) -> bool {
        let r = ratio.clamp(0.0, 1.0);
        let updated = if let Ok(mut pipe) = self.streamer.pipeline.lock() {
            match ctrl_idx {
                0 => {
                    // Room Width: 50%..200% snapped to 10%
                    let raw = 0.5 + r * 1.5;
                    pipe.enhancer.spatial_width = ((raw * 10.0).round() / 10.0).clamp(0.5, 2.0);
                    true
                }
                1 => {
                    // Warmth: 0.0..0.6 snapped to 0.05
                    let raw = r * 0.6;
                    pipe.enhancer.tube_warmth = ((raw * 20.0).round() / 20.0).clamp(0.0, 0.6);
                    true
                }
                2 => {
                    // Crispness: 0.0..6.0 dB snapped to 0.5 dB
                    let raw = r * 6.0;
                    pipe.enhancer.air_clarity_db = ((raw * 2.0).round() / 2.0).clamp(0.0, 6.0);
                    pipe.enhancer.rebuild_filters();
                    true
                }
                3 => {
                    // Deep Bass: 0.0..6.0 dB snapped to 0.5 dB
                    let raw = r * 6.0;
                    pipe.enhancer.bass_punch_db = ((raw * 2.0).round() / 2.0).clamp(0.0, 6.0);
                    pipe.enhancer.rebuild_filters();
                    true
                }
                8 => {
                    // Punch & Impact: 0.0..3.5 dB snapped to 0.5 dB
                    let raw = r * 3.5;
                    let val = ((raw * 2.0).round() / 2.0).clamp(0.0, 3.5);
                    pipe.enhancer.transient_shaper = val > 0.05;
                    pipe.enhancer.transient_attack_db = val;
                    true
                }
                15 => {
                    // Full Bass Body: 0.0..5.0 dB snapped to 0.5 dB
                    let raw = r * 5.0;
                    let val = ((raw * 2.0).round() / 2.0).clamp(0.0, 5.0);
                    pipe.enhancer.pultec_low_boost = val;
                    if val > 0.05 {
                        pipe.enhancer.pultec_enabled = true;
                    }
                    pipe.enhancer.rebuild_filters();
                    true
                }
                _ => false,
            }
        } else {
            false
        };
        if updated {
            self.streamer.publish_pipeline_params();
        }
        updated
    }
}
