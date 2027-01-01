use super::super::actions::AppAction;
use super::super::App;
use crate::ui::context_menu::{ContextAction, ContextMenuState, ContextTarget};
use crate::ui::keybinds_modal::rect_contains;
use crossterm::event::{KeyCode, MouseButton, MouseEvent, MouseEventKind};

impl App {
    pub(super) fn handle_system_eq_mouse(&mut self, mouse: MouseEvent) {
        let col = mouse.column;
        let row = mouse.row;
        let eq_hb = self.system_eq_hitboxes.clone();
        match mouse.kind {
            MouseEventKind::Down(MouseButton::Left) => {
                // Sub-tabs [1]..[5]
                for (i, tab_rect) in eq_hb.tabs.iter().enumerate() {
                    if rect_contains(*tab_rect, col, row) {
                        self.dispatch_action(AppAction::SelectSystemEqTab(i));
                        return;
                    }
                }

                match self.active_tab {
                    0 => {
                        // 10-Band EQ: click a band column to select & set gain from vertical position
                        for (i, band_rect) in eq_hb.eq_band_cols.iter().enumerate() {
                            if rect_contains(*band_rect, col, row) {
                                self.selected_band = i;
                                let track_top = band_rect.y.saturating_add(2);
                                let track_bottom = band_rect
                                    .y
                                    .saturating_add(band_rect.height.saturating_sub(2));
                                if row >= track_top && track_bottom > track_top {
                                    let norm = 1.0
                                        - ((row - track_top) as f32
                                            / (track_bottom - track_top) as f32)
                                            .clamp(0.0, 1.0);
                                    let raw_db = -12.0 + norm * 24.0;
                                    let snapped = (raw_db * 2.0).round() / 2.0;
                                    self.band_gains[i] = snapped.clamp(-12.0, 12.0);
                                    self.sync_graphic_eq();
                                }
                                return;
                            }
                        }
                    }
                    1 => {
                        // Redesigned [2] Sound Enhancer: top bar, 4 category tabs, direct slider & toggle clicks
                        if rect_contains(eq_hb.mastering_preset_prev, col, row) {
                            self.dispatch_action(AppAction::CycleMasteringPreset {
                                forward: false,
                            });
                        } else if rect_contains(eq_hb.mastering_preset_next, col, row)
                            || rect_contains(eq_hb.mastering_preset_label, col, row)
                        {
                            self.dispatch_action(AppAction::CycleMasteringPreset { forward: true });
                        } else if rect_contains(eq_hb.mastering_dac_prev, col, row) {
                            self.dispatch_action(AppAction::CycleDacFlavor { forward: false });
                        } else if rect_contains(eq_hb.mastering_dac_next, col, row)
                            || rect_contains(eq_hb.mastering_dac_label, col, row)
                        {
                            self.dispatch_action(AppAction::CycleDacFlavor { forward: true });
                        } else if rect_contains(eq_hb.mastering_reset_btn, col, row) {
                            self.dispatch_action(AppAction::ResetAllSettings);
                        } else {
                            // Check 4 category tabs
                            for (cat_idx, cat_rect) in eq_hb.mastering_cat_tabs.iter().enumerate() {
                                if rect_contains(*cat_rect, col, row) {
                                    self.dispatch_action(AppAction::SelectMasteringCategory(
                                        cat_idx,
                                    ));
                                    return;
                                }
                            }
                            // Check individual control rows & sliders/toggles
                            for &(ctrl_idx, full_row, ctrl_rect) in &eq_hb.mastering_rows {
                                if rect_contains(full_row, col, row) {
                                    let already = self.selected_mastering_idx == ctrl_idx;
                                    self.selected_mastering_idx = ctrl_idx;
                                    if rect_contains(ctrl_rect, col, row) && ctrl_rect.width > 1 {
                                        let ratio = col.saturating_sub(ctrl_rect.x) as f32
                                            / ctrl_rect.width.saturating_sub(1).max(1) as f32;
                                        if !self.set_mastering_slider_ratio(ctrl_idx, ratio) {
                                            self.cycle_mastering_control(true);
                                        }
                                    } else if already || self.is_double_click(col, row) {
                                        self.cycle_mastering_control(true);
                                    }
                                    return;
                                }
                            }
                        }
                    }
                    2 => {
                        // Redesigned [3] Audio Output: mode pills, status pill, individual devices, actions, 4 speed presets
                        if rect_contains(eq_hb.routing_actions_btn, col, row) {
                            self.context_menu =
                                Some(ContextMenuState::open(ContextTarget::AudioOutput, col, row));
                        } else if rect_contains(eq_hb.routing_mode_sys, col, row) {
                            let (_, msg) = self.streamer.set_input_capture_user(true);
                            self.routing_device_cache = None;
                            self.set_status(&msg);
                        } else if rect_contains(eq_hb.routing_mode_app, col, row) {
                            let (_, msg) = self.streamer.set_input_capture_user(false);
                            self.routing_device_cache = None;
                            self.set_status(&msg);
                        } else if rect_contains(eq_hb.routing_status_btn, col, row) {
                            let snap = self.streamer.engine_snapshot();
                            if matches!(
                                snap.phase,
                                crate::dsp::streamer::EnginePhase::Unavailable
                                    | crate::dsp::streamer::EnginePhase::Recovering { .. }
                            ) {
                                self.dispatch_action(AppAction::OpenAudioDiagnostics);
                            } else {
                                self.dispatch_action(AppAction::TogglePause);
                            }
                        } else if rect_contains(eq_hb.routing_pause_btn, col, row) {
                            self.dispatch_action(AppAction::TogglePause);
                        } else if rect_contains(eq_hb.routing_auto_btn, col, row) {
                            self.execute_context_action(ContextAction::ToggleOutputAutoPick);
                        } else if rect_contains(eq_hb.routing_refresh_btn, col, row) {
                            self.execute_context_action(ContextAction::RefreshOutputs);
                        } else if rect_contains(eq_hb.routing_advanced_btn, col, row) {
                            self.dispatch_action(AppAction::OpenAudioSettings);
                        } else if rect_contains(eq_hb.routing_details_btn, col, row) {
                            self.dispatch_action(AppAction::OpenAudioDiagnostics);
                        } else if rect_contains(eq_hb.routing_recover_btn, col, row) {
                            self.dispatch_action(AppAction::RecoverAudio);
                        } else if rect_contains(eq_hb.routing_choose_output_btn, col, row) {
                            self.execute_context_action(ContextAction::CycleOutput);
                        } else if rect_contains(eq_hb.routing_retry_capture_btn, col, row) {
                            self.dispatch_action(AppAction::RetryCapture);
                        } else if rect_contains(eq_hb.routing_use_auto_btn, col, row) {
                            self.execute_context_action(ContextAction::UseAutomaticBuffering);
                        } else if rect_contains(eq_hb.routing_resync_btn, col, row) {
                            self.execute_context_action(ContextAction::ResyncAudio);
                        } else if rect_contains(eq_hb.routing_hearing_lower_btn, col, row) {
                            let msg = self.lower_volume_to_safe_limit();
                            self.set_status(&msg);
                        } else if rect_contains(eq_hb.routing_hearing_limit_btn, col, row)
                            || rect_contains(eq_hb.routing_hearing_adjust_btn, col, row)
                        {
                            self.hearing_modal.open();
                            self.set_status("Opened Hearing Safety & Gear Calibration.");
                        } else {
                            // Individually clickable speaker / headphone rows
                            for (dev_name, dev_rect) in &eq_hb.routing_device_rows {
                                if rect_contains(*dev_rect, col, row) {
                                    let chosen =
                                        self.streamer.select_output_device_by_name(dev_name);
                                    self.routing_device_cache = None;
                                    self.sync_active_transducer_gear();
                                    self.set_status(&format!(
                                        "Sound output switched to: {}",
                                        chosen
                                    ));
                                    return;
                                }
                            }
                        }
                    }
                    3 => {
                        // Saved Gear Dropdown overlay interaction
                        if self.gear_dropdown_open {
                            if rect_contains(eq_hb.gear_dropdown_new_row, col, row) {
                                self.open_new_gear_wizard();
                                return;
                            }
                            for (id, sel_r, edit_r, del_r) in &eq_hb.gear_dropdown_rows {
                                if rect_contains(*edit_r, col, row) {
                                    if let Some(gear) = self
                                        .gear_library
                                        .gears
                                        .iter()
                                        .find(|g| g.id == *id)
                                        .cloned()
                                    {
                                        self.open_edit_gear_wizard(&gear);
                                    }
                                    return;
                                }
                                if rect_contains(*del_r, col, row) {
                                    self.delete_gear_from_library(id);
                                    return;
                                }
                                if rect_contains(*sel_r, col, row) {
                                    if let Some(gear) = self
                                        .gear_library
                                        .gears
                                        .iter()
                                        .find(|g| g.id == *id)
                                        .cloned()
                                    {
                                        self.activate_gear_profile(gear, true);
                                        self.gear_dropdown_open = false;
                                    }
                                    return;
                                }
                            }
                            if !rect_contains(eq_hb.gear_dropdown_area, col, row) {
                                self.gear_dropdown_open = false;
                            }
                            if !rect_contains(eq_hb.autoeq_gear_btn, col, row)
                                && !rect_contains(eq_hb.autoeq_gear_new_btn, col, row)
                            {
                                return;
                            }
                        }
                        // AutoEQ & Presets Library
                        if rect_contains(eq_hb.autoeq_gear_new_btn, col, row) {
                            self.open_new_gear_wizard();
                        } else if rect_contains(eq_hb.autoeq_gear_btn, col, row) {
                            self.gear_dropdown_open = !self.gear_dropdown_open;
                            if self.gear_dropdown_open {
                                let active_id =
                                    self.gear_library.active_gear_id.as_deref().unwrap_or("");
                                self.gear_dropdown_idx = self
                                    .gear_library
                                    .gears
                                    .iter()
                                    .position(|g| g.id == active_id)
                                    .unwrap_or(0);
                            }
                        } else if rect_contains(eq_hb.autoeq_preset_list, col, row) {
                            let rel_y = row.saturating_sub(eq_hb.autoeq_preset_list.y) as usize;
                            let idx = self.mastering_preset_list_state.offset() + rel_y;
                            if idx < self.mastering_presets.len() {
                                self.selected_mastering_preset_idx = idx;
                                self.mastering_preset_list_state.select(Some(idx));
                                if self.is_double_click(col, row) {
                                    self.apply_mastering_preset_index(idx);
                                }
                            }
                        } else if rect_contains(eq_hb.autoeq_graph_area, col, row) {
                            self.handle_tab_key(KeyCode::Char('v'));
                        }
                    }
                    4 => {
                        if let Some(idx) = self.visuals.tile_at(col, row) {
                            self.visuals.focus_tile(idx);
                            if self.is_double_click(col, row) {
                                self.visuals.toggle_zoom();
                            }
                        } else if rect_contains(eq_hb.visuals_area, col, row) {
                            self.visuals.handle_key(KeyCode::Tab);
                        }
                    }
                    _ => {}
                }
            }
            MouseEventKind::ScrollUp => match self.active_tab {
                0 => {
                    for (i, band_rect) in eq_hb.eq_band_cols.iter().enumerate() {
                        if rect_contains(*band_rect, col, row) {
                            self.selected_band = i;
                            break;
                        }
                    }
                    self.band_gains[self.selected_band] =
                        (self.band_gains[self.selected_band] + 0.5).min(12.0);
                    self.sync_graphic_eq();
                }
                1 => {
                    let mut hit_row = false;
                    for &(ctrl_idx, full_row, _) in &eq_hb.mastering_rows {
                        if rect_contains(full_row, col, row) {
                            self.selected_mastering_idx = ctrl_idx;
                            self.cycle_mastering_control(true);
                            hit_row = true;
                            break;
                        }
                    }
                    if !hit_row {
                        self.handle_tab_key(KeyCode::Up);
                    }
                }
                2 => {
                    let dev = self.streamer.step_output_device(-1);
                    self.routing_device_cache = None;
                    self.sync_active_transducer_gear();
                    self.set_status(&format!("Sound output switched to: {}", dev));
                }
                3 => {
                    self.selected_mastering_preset_idx =
                        self.selected_mastering_preset_idx.saturating_sub(2);
                    self.mastering_preset_list_state
                        .select(Some(self.selected_mastering_preset_idx));
                }
                4 => {
                    if let Some(idx) = self.visuals.tile_at(col, row) {
                        self.visuals.focus_tile(idx);
                    }
                    self.visuals.cycle_mode_prev();
                    self.set_status(&format!(
                        "Tile {}: {}",
                        self.visuals.focused_tile + 1,
                        self.visuals.mode.short_label()
                    ));
                }
                _ => {}
            },
            MouseEventKind::ScrollDown => match self.active_tab {
                0 => {
                    for (i, band_rect) in eq_hb.eq_band_cols.iter().enumerate() {
                        if rect_contains(*band_rect, col, row) {
                            self.selected_band = i;
                            break;
                        }
                    }
                    self.band_gains[self.selected_band] =
                        (self.band_gains[self.selected_band] - 0.5).max(-12.0);
                    self.sync_graphic_eq();
                }
                1 => {
                    let mut hit_row = false;
                    for &(ctrl_idx, full_row, _) in &eq_hb.mastering_rows {
                        if rect_contains(full_row, col, row) {
                            self.selected_mastering_idx = ctrl_idx;
                            self.cycle_mastering_control(false);
                            hit_row = true;
                            break;
                        }
                    }
                    if !hit_row {
                        self.handle_tab_key(KeyCode::Down);
                    }
                }
                2 => {
                    let dev = self.streamer.step_output_device(1);
                    self.routing_device_cache = None;
                    self.sync_active_transducer_gear();
                    self.set_status(&format!("Sound output switched to: {}", dev));
                }
                3 => {
                    if !self.mastering_presets.is_empty() {
                        self.selected_mastering_preset_idx = (self.selected_mastering_preset_idx
                            + 2)
                        .min(self.mastering_presets.len() - 1);
                        self.mastering_preset_list_state
                            .select(Some(self.selected_mastering_preset_idx));
                    }
                }
                4 => {
                    if let Some(idx) = self.visuals.tile_at(col, row) {
                        self.visuals.focus_tile(idx);
                    }
                    self.visuals.cycle_mode();
                    self.set_status(&format!(
                        "Tile {}: {}",
                        self.visuals.focused_tile + 1,
                        self.visuals.mode.short_label()
                    ));
                }
                _ => {}
            },
            MouseEventKind::Down(MouseButton::Right) => {
                if self.active_tab == 4 && rect_contains(eq_hb.visuals_area, col, row) {
                    let idx = self
                        .visuals
                        .tile_at(col, row)
                        .unwrap_or(self.visuals.focused_tile);
                    self.visuals.focus_tile(idx);
                    self.context_menu = Some(ContextMenuState::open(
                        ContextTarget::VisualsTile(idx),
                        col,
                        row,
                    ));
                } else if self.active_tab == 2
                    && rect_contains(eq_hb.routing_hearing_card, col, row)
                {
                    self.context_menu = Some(ContextMenuState::open(
                        ContextTarget::HearingSafetyPanel,
                        col,
                        row,
                    ));
                } else if self.active_tab == 2 {
                    self.context_menu =
                        Some(ContextMenuState::open(ContextTarget::AudioOutput, col, row));
                } else {
                    self.context_menu = Some(ContextMenuState::open(
                        ContextTarget::SystemEqCanvas,
                        col,
                        row,
                    ));
                }
            }
            _ => {}
        }
    }
}
