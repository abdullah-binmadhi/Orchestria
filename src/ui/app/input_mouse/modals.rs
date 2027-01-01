use super::super::actions::AppAction;
use super::super::modals::ActiveModal;
use super::super::App;
use crate::ui::context_menu::{ContextMenuState, ContextTarget};
use crate::ui::keybinds_modal::{rect_contains, KeybindsCategory, KeybindsHit};
use crate::ui::mode_modal::WorkstationMode;
use crate::ui::nicotine_modal::NicotineModalAction;
use crossterm::event::{KeyCode, MouseButton, MouseEvent, MouseEventKind};

impl App {
    pub(super) fn handle_global_modal_mouse(&mut self, mouse: MouseEvent) -> Option<bool> {
        let col = mouse.column;
        let row = mouse.row;
        // 0. Exit Confirmation Modal takes highest priority
        if self.exit_confirm.is_open {
            return Some(matches!(
                self.exit_confirm.handle_mouse(col, row, mouse.kind),
                crate::ui::exit_modal::ExitConfirmAction::ConfirmExit
            ));
        }

        // 1. Floating Right-Click Context Menu takes highest priority
        if let Some(ref mut menu) = self.context_menu {
            match mouse.kind {
                MouseEventKind::Moved => {
                    menu.update_hover(col, row);
                    return Some(false);
                }
                MouseEventKind::Down(MouseButton::Left) => {
                    if let Some(action) = menu.hit_test(col, row) {
                        self.context_menu = None;
                        if action != crate::ui::context_menu::ContextAction::OpenLayout {
                            self.clear_workspace_text_edit_flags();
                        }
                        return Some(self.execute_context_action(action));
                    }
                    self.context_menu = None;
                    return Some(false);
                }
                MouseEventKind::Down(MouseButton::Right) => {
                    // Close current menu and reopen at the newly right-clicked spot below
                    self.context_menu = None;
                }
                MouseEventKind::ScrollUp => {
                    menu.move_up();
                    return Some(false);
                }
                MouseEventKind::ScrollDown => {
                    menu.move_down();
                    return Some(false);
                }
                _ => return Some(false),
            }
        }

        // 1b. Command Bar open: any click dismisses command bar and is consumed
        if self.command_bar.is_open {
            if matches!(mouse.kind, MouseEventKind::Down(_)) {
                self.command_bar.close();
            }
            return Some(false);
        }

        // 2. Keybinds Popup Modal
        if self.keybinds_modal.is_open {
            match mouse.kind {
                MouseEventKind::ScrollUp => {
                    self.keybinds_modal.scroll_up(3);
                }
                MouseEventKind::ScrollDown => {
                    self.keybinds_modal.scroll_down(3);
                }
                MouseEventKind::Down(MouseButton::Left) => {
                    if let Some(hit) = self.keybinds_modal.hit_test(col, row) {
                        match hit {
                            KeybindsHit::SelectCategory(cat) => {
                                self.keybinds_modal.select_category(cat);
                            }
                            KeybindsHit::Close => {
                                self.keybinds_modal.close();
                            }
                            KeybindsHit::QuickSearch => {
                                self.keybinds_modal.close();
                                self.active_mode = WorkstationMode::Downloader;
                                self.downloader.open_search_modal();
                            }
                            KeybindsHit::QuickSoulseek => {
                                self.keybinds_modal.close();
                                self.nicotine_modal.open_accounts();
                            }
                            KeybindsHit::QuickTheme => {
                                self.dispatch_action(AppAction::CycleTheme { forward: true });
                            }
                            KeybindsHit::QuickQuit => {
                                self.keybinds_modal.close();
                                return Some(true);
                            }
                        }
                    } else if !self.keybinds_modal.contains(col, row) {
                        self.keybinds_modal.close();
                    }
                }
                _ => {}
            }
            return Some(false);
        }

        // 3. Global bottom `[ \ Settings ]` and `[ Keybinds ]` button clicks
        if matches!(mouse.kind, MouseEventKind::Down(MouseButton::Left))
            && rect_contains(self.settings_btn_rect, col, row)
            && matches!(
                self.active_modal(),
                None | Some(ActiveModal::Settings) | Some(ActiveModal::ModeSelector)
            )
        {
            self.dispatch_action(AppAction::OpenSettings);
            return Some(false);
        }
        if matches!(mouse.kind, MouseEventKind::Down(MouseButton::Left))
            && rect_contains(self.keybinds_btn_rect, col, row)
        {
            self.dispatch_action(AppAction::ToggleKeybindsModal);
            return Some(false);
        }

        None
    }

    pub(super) fn handle_account_and_mode_modal_mouse(
        &mut self,
        mouse: MouseEvent,
    ) -> Option<bool> {
        let col = mouse.column;
        let row = mouse.row;
        // 3b. Startup Mode Modal: hover highlights, single left-click immediately launches workspace!
        if self.mode_modal.is_open {
            match mouse.kind {
                MouseEventKind::Moved => {
                    if let Some(idx) = self.mode_modal.option_at(col, row) {
                        self.mode_modal.selected_index = idx;
                    }
                }
                MouseEventKind::ScrollUp => {
                    self.mode_modal.selected_index = if self.mode_modal.selected_index == 0 {
                        2
                    } else {
                        self.mode_modal.selected_index - 1
                    };
                }
                MouseEventKind::ScrollDown => {
                    self.mode_modal.selected_index = (self.mode_modal.selected_index + 1) % 3;
                }
                MouseEventKind::Down(MouseButton::Left) => {
                    if let Some(idx) = self.mode_modal.option_at(col, row) {
                        self.mode_modal.selected_index = idx;
                        let chosen = self.mode_modal.current_mode();
                        self.dispatch_action(AppAction::SwitchWorkspace(chosen));
                    } else if !rect_contains(self.mode_modal.modal_rect, col, row) {
                        self.mode_modal.is_open = false;
                    }
                }
                _ => {}
            }
            return Some(false);
        }

        // 3c. Soulseek Account / Nicotine Modal: full mouse support for accounts, manual login & buttons
        if self.nicotine_modal.is_open {
            match mouse.kind {
                MouseEventKind::ScrollUp => {
                    let _ = self.nicotine_modal.handle_key(KeyCode::Up);
                }
                MouseEventKind::ScrollDown => {
                    let _ = self.nicotine_modal.handle_key(KeyCode::Down);
                }
                MouseEventKind::Down(MouseButton::Left) => {
                    let dbl = self.is_double_click(col, row);
                    if let Some(action) = self.nicotine_modal.handle_click(col, row, dbl) {
                        match action {
                            NicotineModalAction::Close => {}
                            NicotineModalAction::SubmitSearch(q) => {
                                self.set_status(&format!("Soulseek query dispatched: {}", q));
                            }
                            NicotineModalAction::SelectCandidate(c) => {
                                self.set_status(&format!(
                                    "Selected lossless candidate: {}",
                                    c.filename
                                ));
                            }
                            NicotineModalAction::SelectAccount(acc) => {
                                self.downloader.active_soulseek_user = Some(acc.username.clone());
                                self.set_status(&format!(
                                    "Verified Soulseek account: {} ({})",
                                    acc.username, acc.source
                                ));
                            }
                            NicotineModalAction::Logout => {
                                crate::harvest::soulseek::SoulseekOrchestrator::global()
                                    .logout_blocking();
                                self.downloader.active_soulseek_user = None;
                                let msg =
                                    "Logged out of Soulseek (session disconnected).".to_string();
                                self.nicotine_modal.status_msg = msg.clone();
                                self.set_status(&msg);
                            }
                            NicotineModalAction::RemoveAccount(acc) => {
                                crate::harvest::soulseek::SoulseekOrchestrator::global()
                                    .logout_blocking();
                                self.downloader.active_soulseek_user = None;
                                let msg = match crate::harvest::nicotine::NicotineConfig::remove_account_from_orchestria(&acc.username, &acc.source) {
                                    Ok(crate::harvest::nicotine::RemoveAccountResult::RemovedCompletely) => {
                                        format!("Removed Soulseek account '{}' from Orchestria.", acc.username)
                                    }
                                    Ok(crate::harvest::nicotine::RemoveAccountResult::RemovedFromOrchestriaExternalRemains(ext)) => {
                                        format!("Removed '{}' from Orchestria (still saved in external {}).", acc.username, ext)
                                    }
                                    Err(e) => {
                                        format!("Failed to remove account '{}': {}", acc.username, e)
                                    }
                                };
                                self.nicotine_modal.rescan();
                                self.nicotine_modal.status_msg = msg.clone();
                                self.set_status(&msg);
                            }
                            NicotineModalAction::RestartDaemon => {
                                if let Some(acc) = self
                                    .nicotine_modal
                                    .accounts
                                    .get(self.nicotine_modal.selected_account_idx)
                                    .cloned()
                                {
                                    self.set_status(&format!(
                                        "Reconnecting to Soulseek as '{}'...",
                                        acc.username
                                    ));
                                    self.nicotine_modal.start_connect(acc);
                                } else {
                                    self.set_status("No Soulseek account configured. Click [M] Manual to sign in.");
                                    self.nicotine_modal.rescan();
                                }
                            }
                        }
                    }
                }
                _ => {}
            }
            return Some(false);
        }

        None
    }

    pub(super) fn handle_settings_modal_mouse(&mut self, mouse: MouseEvent) -> Option<bool> {
        let col = mouse.column;
        let row = mouse.row;
        // 3d. Other blocking modals (Preset / Gear / Setup / Update): scroll & right-click dismiss
        if self.preset_modal.is_active() {
            match mouse.kind {
                MouseEventKind::ScrollUp => {
                    let _ = self.preset_modal.handle_key(KeyCode::Up.into());
                }
                MouseEventKind::ScrollDown => {
                    let _ = self.preset_modal.handle_key(KeyCode::Down.into());
                }
                MouseEventKind::Down(MouseButton::Right) => {
                    let _ = self.preset_modal.handle_key(KeyCode::Esc.into());
                }
                _ => {}
            }
            return Some(false);
        }
        if self.gear_modal.is_open {
            match mouse.kind {
                MouseEventKind::Down(MouseButton::Left) => {
                    match self.gear_modal.handle_click(col, row) {
                        crate::ui::gear_modal::GearModalAction::None => {}
                        crate::ui::gear_modal::GearModalAction::PreviewChanged(preview) => {
                            self.gear_profile = preview;
                            self.apply_mastering_preset_index(self.active_mastering_preset_idx);
                        }
                        crate::ui::gear_modal::GearModalAction::Saved(profile) => {
                            self.save_gear_profile_to_library(profile);
                        }
                        crate::ui::gear_modal::GearModalAction::Cancelled(original) => {
                            self.gear_profile = original;
                            self.apply_mastering_preset_index(self.active_mastering_preset_idx);
                            self.set_status("Gear setup cancelled — restored previous sound.");
                        }
                    }
                }
                MouseEventKind::ScrollUp => {
                    if let crate::ui::gear_modal::GearModalAction::PreviewChanged(preview) =
                        self.gear_modal.handle_key_action(KeyCode::Up)
                    {
                        self.gear_profile = preview;
                        self.apply_mastering_preset_index(self.active_mastering_preset_idx);
                    }
                }
                MouseEventKind::ScrollDown => {
                    if let crate::ui::gear_modal::GearModalAction::PreviewChanged(preview) =
                        self.gear_modal.handle_key_action(KeyCode::Down)
                    {
                        self.gear_profile = preview;
                        self.apply_mastering_preset_index(self.active_mastering_preset_idx);
                    }
                }
                MouseEventKind::Down(MouseButton::Right) => {
                    if let crate::ui::gear_modal::GearModalAction::Cancelled(original) =
                        self.gear_modal.handle_key_action(KeyCode::Esc)
                    {
                        self.gear_profile = original;
                        self.apply_mastering_preset_index(self.active_mastering_preset_idx);
                    }
                }
                _ => {}
            }
            return Some(false);
        }
        if self.setup_modal.is_open {
            match mouse.kind {
                MouseEventKind::ScrollUp => {
                    let _ = self.setup_modal.handle_key(KeyCode::Up);
                }
                MouseEventKind::ScrollDown => {
                    let _ = self.setup_modal.handle_key(KeyCode::Down);
                }
                MouseEventKind::Down(MouseButton::Right) => {
                    let _ = self.setup_modal.handle_key(KeyCode::Esc);
                }
                _ => {}
            }
            return Some(false);
        }
        if self.update_modal.is_visible() {
            match self.update_modal.handle_mouse(mouse) {
                crate::ui::update_modal::UpdateModalAction::None
                | crate::ui::update_modal::UpdateModalAction::Close => {}
                crate::ui::update_modal::UpdateModalAction::StatusUpdate(msg) => {
                    self.set_status(&msg);
                }
                crate::ui::update_modal::UpdateModalAction::RestartIntoNewBinary => {
                    self.restart_requested_after_exit = true;
                    self.streamer.terminate();
                    return Some(true);
                }
            }
            return Some(false);
        }

        // 3e. Visuals Studio Picker Popup: full mouse support (tabs, pills, live preview, apply/cancel)
        if self.active_mode == WorkstationMode::SystemEq
            && self.active_tab == 4
            && self.visuals.picker.is_open
        {
            let dbl = matches!(mouse.kind, MouseEventKind::Down(MouseButton::Left))
                && self.is_double_click(col, row);
            let act = self.visuals.picker.handle_mouse(col, row, mouse.kind, dbl);
            if let Some(msg) = self.visuals.apply_picker_action(act) {
                self.set_status(&msg);
            }
            return Some(false);
        }

        // 3e2. Audio Diagnostics & Recovery Details modal: block background events
        if self.audio_diagnostics_modal.is_open {
            let act = self.audio_diagnostics_modal.handle_mouse(mouse);
            self.handle_audio_diagnostics_action(act);
            return Some(false);
        }

        // 3e3. Advanced Audio Settings modal: block background events
        if self.audio_settings_modal.is_some() {
            let snap = self.streamer.engine_snapshot();
            if let Some(ref mut modal) = self.audio_settings_modal {
                let act = modal.handle_mouse(mouse, &snap);
                self.handle_audio_settings_action(act);
            }
            return Some(false);
        }

        // 3f. Hearing Safety & Listening Comfort Popup: full mouse support
        if self.hearing_modal.is_open {
            let act = self.hearing_modal.handle_mouse(col, row, mouse.kind);
            self.apply_hearing_modal_action(act);
            return Some(false);
        }

        if let Some(modal) = &mut self.layout_modal {
            let action = modal.handle_mouse(mouse);
            self.handle_layout_action(action);
            return Some(false);
        }

        None
    }

    pub(super) fn handle_download_modal_mouse(&mut self, mouse: MouseEvent) -> Option<bool> {
        let col = mouse.column;
        let row = mouse.row;
        if self.active_mode == WorkstationMode::Downloader
            && self.downloader.details_job_id.is_some()
        {
            let hb = &self.downloader.hitboxes;
            let code = match mouse.kind {
                MouseEventKind::ScrollUp => Some(KeyCode::Up),
                MouseEventKind::ScrollDown => Some(KeyCode::Down),
                MouseEventKind::Down(MouseButton::Right) => Some(KeyCode::Esc),
                MouseEventKind::Down(MouseButton::Left)
                    if rect_contains(hb.details_back, col, row) =>
                {
                    Some(KeyCode::Esc)
                }
                MouseEventKind::Down(MouseButton::Left)
                    if rect_contains(hb.details_retry, col, row) =>
                {
                    Some(KeyCode::Char('r'))
                }
                MouseEventKind::Down(MouseButton::Left)
                    if rect_contains(hb.details_results, col, row) =>
                {
                    Some(KeyCode::Char('u'))
                }
                _ => None,
            };
            if let Some(code) = code {
                self.downloader.handle_key(code);
            }
            return Some(false);
        }
        // 4. Unified Search & Download Modal (Picture 4)
        if self.active_mode == WorkstationMode::Downloader && self.downloader.adv_search.is_open {
            match mouse.kind {
                MouseEventKind::Down(MouseButton::Left) => {
                    let hb = self.downloader.hitboxes.clone();
                    if rect_contains(hb.search_keybinds_btn, col, row) {
                        self.keybinds_modal.open(KeybindsCategory::Downloads);
                    } else if rect_contains(hb.search_field_link, col, row) {
                        self.downloader.adv_search.focused_field = 0;
                    } else if rect_contains(hb.search_field_artist, col, row) {
                        self.downloader.adv_search.focused_field = 1;
                    } else if rect_contains(hb.search_field_track, col, row) {
                        self.downloader.adv_search.focused_field = 2;
                    } else if rect_contains(hb.search_field_album, col, row) {
                        self.downloader.adv_search.focused_field = 3;
                    } else if rect_contains(hb.search_mode_lossless, col, row) {
                        self.downloader.adv_search.focused_field = 4;
                        self.downloader.adv_search.target_engine =
                            crate::ui::AcquisitionPolicy::LosslessOnly;
                    } else if rect_contains(hb.search_mode_fallback, col, row) {
                        self.downloader.adv_search.focused_field = 4;
                        self.downloader.adv_search.target_engine =
                            crate::ui::AcquisitionPolicy::Fallback;
                    } else if rect_contains(hb.search_mode_mp3, col, row) {
                        self.downloader.adv_search.focused_field = 4;
                        self.downloader.adv_search.target_engine =
                            crate::ui::AcquisitionPolicy::StandardMp3;
                    } else if rect_contains(hb.search_format_prev, col, row) {
                        self.downloader.adv_search.focused_field = 5;
                        self.downloader.selected_quality = self.downloader.selected_quality.prev();
                    } else if rect_contains(hb.search_format_next, col, row) {
                        self.downloader.adv_search.focused_field = 5;
                        self.downloader.selected_quality = self.downloader.selected_quality.next();
                    } else if rect_contains(hb.search_lyrics_toggle, col, row) {
                        self.downloader.adv_search.focused_field = 5;
                        self.downloader.download_lyrics = !self.downloader.download_lyrics;
                    } else if rect_contains(hb.search_submit_btn, col, row) {
                        self.downloader.submit_unified_search_modal();
                    } else if rect_contains(hb.search_cancel_btn, col, row)
                        || !rect_contains(hb.search_modal_rect, col, row)
                    {
                        self.downloader.adv_search.is_open = false;
                        self.set_status("Closed Search & Download.");
                    }
                }
                _ => {}
            }
            return Some(false);
        }

        // 5. Release Picker Modal (Picture 1 -> Pick a Download) & Manual Entry overlay
        if self.active_mode == WorkstationMode::Downloader && self.downloader.picker.is_open {
            let hb = self.downloader.hitboxes.clone();
            if self.downloader.picker.show_swarm_dropdown {
                if matches!(mouse.kind, MouseEventKind::Down(MouseButton::Left)) {
                    if rect_contains(hb.picker_swarm_dropdown_btn, col, row) {
                        self.downloader.picker.show_swarm_dropdown = false;
                        return Some(false);
                    }
                    let presets = crate::ui::downloader::SwarmDepthPreset::all();
                    for (idx, opt_rect) in hb.picker_swarm_option_rects.iter().enumerate() {
                        if rect_contains(*opt_rect, col, row) {
                            let chosen = presets[idx];
                            self.downloader.picker.deep_search_swarm_count = chosen.count();
                            self.downloader.picker.show_swarm_dropdown = false;
                            self.downloader.status_message = format!(
                                "Swarm depth set to {} — click [ + Search More ] to scan deeper.",
                                chosen.short_label()
                            );
                            return Some(false);
                        }
                    }
                    if !rect_contains(hb.picker_swarm_dropdown_rect, col, row) {
                        self.downloader.picker.show_swarm_dropdown = false;
                    }
                } else if matches!(mouse.kind, MouseEventKind::Down(MouseButton::Right)) {
                    self.downloader.picker.show_swarm_dropdown = false;
                }
                return Some(false);
            }
            if self.downloader.picker.show_manual_entry_modal {
                if matches!(mouse.kind, MouseEventKind::Down(MouseButton::Left)) {
                    for (idx, field_rect) in hb.manual_fields.iter().enumerate() {
                        if rect_contains(*field_rect, col, row) {
                            self.downloader.picker.manual_entry_focused_field = idx;
                            return Some(false);
                        }
                    }
                    if !rect_contains(hb.manual_modal_rect, col, row) {
                        self.downloader.picker.show_manual_entry_modal = false;
                    }
                } else if matches!(mouse.kind, MouseEventKind::Down(MouseButton::Right)) {
                    self.downloader.picker.show_manual_entry_modal = false;
                }
                return Some(false);
            }
            match mouse.kind {
                MouseEventKind::ScrollUp => {
                    self.downloader.scroll_lossless_picker(-3);
                }
                MouseEventKind::ScrollDown => {
                    self.downloader.scroll_lossless_picker(3);
                }
                MouseEventKind::Down(MouseButton::Left) => {
                    if rect_contains(hb.picker_back, col, row) {
                        self.downloader.close_picker();
                    } else if rect_contains(hb.picker_clear_filter, col, row) {
                        self.downloader.clear_picker_filter();
                    } else if rect_contains(hb.picker_keybinds_btn, col, row) {
                        self.downloader.picker.is_filtering = false;
                        self.keybinds_modal.open(KeybindsCategory::ReleasePicker);
                    } else if rect_contains(hb.picker_scope_single, col, row) {
                        self.downloader.picker.is_filtering = false;
                        self.downloader.picker.download_entire_album = false;
                        self.downloader.reset_picker_cursor();
                    } else if rect_contains(hb.picker_scope_album, col, row) {
                        self.downloader.picker.is_filtering = false;
                        self.downloader.picker.download_entire_album = true;
                        self.downloader.reset_picker_cursor();
                    } else if rect_contains(hb.picker_sort_btn, col, row) {
                        self.downloader.picker.is_filtering = false;
                        self.downloader.handle_key(KeyCode::Char('s'));
                    } else if rect_contains(hb.picker_filter_btn, col, row) {
                        self.downloader.picker.is_filtering = true;
                    } else if rect_contains(hb.picker_swarm_dropdown_btn, col, row) {
                        self.downloader.picker.is_filtering = false;
                        self.downloader.picker.show_swarm_dropdown =
                            !self.downloader.picker.show_swarm_dropdown;
                    } else if rect_contains(hb.picker_search_more_btn, col, row) {
                        self.downloader.picker.is_filtering = false;
                        if !self.downloader.picker.deep_search_running {
                            self.downloader.start_deep_swarm_search();
                        }
                    } else if rect_contains(hb.picker_stop_search_btn, col, row) {
                        self.downloader.stop_deep_swarm_search();
                    } else if rect_contains(hb.picker_download_btn, col, row) {
                        self.downloader.picker.is_filtering = false;
                        self.downloader.stop_deep_swarm_search();
                        self.downloader.confirm_lossless_selection();
                    } else if rect_contains(hb.picker_fast_web_btn, col, row) {
                        self.downloader.picker.is_filtering = false;
                        self.downloader.trigger_direct_cdn_ingest();
                    } else if rect_contains(hb.picker_check_quality_btn, col, row) {
                        self.downloader.picker.is_filtering = false;
                        self.downloader.probe_selected_candidate_authenticity();
                    } else if rect_contains(hb.picker_view_album_btn, col, row) {
                        self.downloader.picker.is_filtering = false;
                        self.downloader.jump_to_matching_album_for_selected_track();
                    } else if let Some(track_idx) = self.downloader.picker_album_track_at(col, row)
                    {
                        self.downloader.picker.is_filtering = false;
                        if self.is_double_click(col, row) {
                            self.downloader
                                .download_single_track_from_selected_album(track_idx);
                        }
                    } else if let Some(idx) = self.downloader.picker_row_at(col, row) {
                        self.downloader.picker.is_filtering = false;
                        self.downloader.picker.bypass_fake_warning = false;
                        self.downloader.picker.selected_idx = idx;
                        self.downloader.picker.list_state.select(Some(idx));
                        if self.is_double_click(col, row) {
                            self.downloader.confirm_lossless_selection();
                        }
                    }
                }
                MouseEventKind::Down(MouseButton::Right) => {
                    self.downloader.picker.is_filtering = false;
                    self.downloader.picker.bypass_fake_warning = false;
                    if let Some(idx) = self.downloader.picker_row_at(col, row) {
                        self.downloader.picker.selected_idx = idx;
                        self.downloader.picker.list_state.select(Some(idx));
                        self.context_menu = Some(ContextMenuState::open(
                            ContextTarget::ReleaseCandidate(idx),
                            col,
                            row,
                        ));
                    } else {
                        let idx = self.downloader.picker.selected_idx;
                        self.context_menu = Some(ContextMenuState::open(
                            ContextTarget::ReleaseCandidate(idx),
                            col,
                            row,
                        ));
                    }
                }
                _ => {}
            }
            return Some(false);
        }

        // 5b. Intercept Workspace Secondary Modals BEFORE Top Header so clicks never leak or strand modals
        if self.active_mode == WorkstationMode::Downloader && self.downloader.seed_expansion.is_open
        {
            let hb = self.downloader.hitboxes.clone();
            if matches!(mouse.kind, MouseEventKind::Down(MouseButton::Left)) {
                self.downloader.seed_expansion.editing_time = false;
                if rect_contains(hb.seed_btn_expand, col, row) {
                    self.downloader.handle_key(KeyCode::Char('p'));
                } else if rect_contains(hb.seed_btn_use, col, row) {
                    self.downloader.handle_key(KeyCode::Char('u'));
                } else if rect_contains(hb.seed_btn_cancel, col, row) {
                    self.downloader.handle_key(KeyCode::Char('a'));
                } else if rect_contains(hb.seed_back, col, row)
                    || !rect_contains(hb.seed_modal_rect, col, row)
                {
                    self.downloader.handle_key(KeyCode::Esc);
                }
            } else if matches!(mouse.kind, MouseEventKind::Down(MouseButton::Right)) {
                self.downloader.seed_expansion.editing_time = false;
                self.downloader.handle_key(KeyCode::Esc);
            }
            return Some(false);
        }
        if self.active_mode == WorkstationMode::Downloader
            && self.downloader.show_query_override_modal
        {
            let hb = self.downloader.hitboxes.clone();
            if matches!(mouse.kind, MouseEventKind::Down(MouseButton::Left))
                && rect_contains(hb.query_results, col, row)
            {
                self.downloader.handle_key(KeyCode::F(1));
            } else if matches!(mouse.kind, MouseEventKind::Down(MouseButton::Left))
                && rect_contains(hb.query_submit, col, row)
            {
                self.downloader.handle_key(KeyCode::Enter);
            } else if (matches!(mouse.kind, MouseEventKind::Down(MouseButton::Left))
                && (rect_contains(hb.query_back, col, row)
                    || !rect_contains(hb.query_override_rect, col, row)))
                || matches!(mouse.kind, MouseEventKind::Down(MouseButton::Right))
            {
                self.downloader.handle_key(KeyCode::Esc);
            }
            return Some(false);
        }
        None
    }

    pub(super) fn handle_streaming_modal_mouse(&mut self, mouse: MouseEvent) -> Option<bool> {
        let col = mouse.column;
        let row = mouse.row;
        if self.active_mode == WorkstationMode::StreamingHub
            && self.streaming_hub.match_picker_open
        {
            let mhb = self.streaming_hub.match_picker_hitboxes.clone();
            match mouse.kind {
                MouseEventKind::ScrollUp => {
                    self.streaming_hub.move_match_picker_selection(-1);
                }
                MouseEventKind::ScrollDown => {
                    self.streaming_hub.move_match_picker_selection(1);
                }
                MouseEventKind::Down(MouseButton::Right) => {
                    self.streaming_hub.close_match_picker();
                }
                MouseEventKind::Down(MouseButton::Left) => {
                    if rect_contains(mhb.btn_close, col, row)
                        || (mhb.modal_rect.width > 0 && !rect_contains(mhb.modal_rect, col, row))
                    {
                        self.streaming_hub.close_match_picker();
                    } else if rect_contains(mhb.query_rect, col, row)
                        || rect_contains(mhb.btn_refine, col, row)
                    {
                        self.streaming_hub.match_picker_editing_query = true;
                    } else if rect_contains(mhb.btn_search, col, row)
                        || rect_contains(mhb.btn_retry, col, row)
                    {
                        self.streaming_hub.trigger_match_picker_search();
                    } else if rect_contains(mhb.btn_copy_url, col, row) {
                        self.streaming_hub.copy_selected_match_url();
                    } else if rect_contains(mhb.btn_play, col, row) {
                        if let Some(cand) = self
                            .streaming_hub
                            .match_picker_candidates
                            .get(self.streaming_hub.match_picker_selected)
                            .cloned()
                        {
                            self.streaming_hub.select_alternate_match(cand);
                        }
                    } else if let Some((_, idx)) = mhb
                        .candidate_rows
                        .iter()
                        .find(|(r, _)| rect_contains(*r, col, row))
                    {
                        let idx = *idx;
                        self.streaming_hub.match_picker_editing_query = false;
                        self.streaming_hub.match_picker_selected = idx;
                        if self.is_double_click(col, row) {
                            if let Some(cand) = self
                                .streaming_hub
                                .match_picker_candidates
                                .get(idx)
                                .cloned()
                            {
                                self.streaming_hub.select_alternate_match(cand);
                            }
                        }
                    } else {
                        self.streaming_hub.match_picker_editing_query = false;
                    }
                }
                _ => {}
            }
            return Some(false);
        }
        if self.active_mode == WorkstationMode::StreamingHub
            && self.streaming_hub.saved_playlists_modal.is_open
        {
            let dbl = matches!(mouse.kind, MouseEventKind::Down(MouseButton::Left))
                && self.is_double_click(col, row);
            if let Some(action) = self
                .streaming_hub
                .saved_playlists_modal
                .handle_mouse(col, row, mouse.kind, dbl)
            {
                self.streaming_hub.apply_saved_playlists_action(action);
            }
            return Some(false);
        }
        if self.active_mode == WorkstationMode::StreamingHub
            && self.streaming_hub.account_modal.is_open
        {
            if self.streaming_hub.account_modal.link_bank_modal.is_open {
                match mouse.kind {
                    MouseEventKind::ScrollUp => {
                        self.streaming_hub
                            .account_modal
                            .link_bank_modal
                            .handle_key(KeyCode::Up);
                    }
                    MouseEventKind::ScrollDown => {
                        self.streaming_hub
                            .account_modal
                            .link_bank_modal
                            .handle_key(KeyCode::Down);
                    }
                    MouseEventKind::Down(MouseButton::Right) => {
                        self.streaming_hub
                            .account_modal
                            .link_bank_modal
                            .handle_key(KeyCode::Esc);
                    }
                    _ => {}
                }
                return Some(false);
            }
            let ahb = self.streaming_hub.account_modal.hitboxes.clone();
            match mouse.kind {
                MouseEventKind::ScrollUp => {
                    if rect_contains(ahb.track_list_area, col, row) {
                        self.streaming_hub.account_modal.focused_field = 7;
                    } else if rect_contains(ahb.playlist_list_area, col, row) {
                        self.streaming_hub.account_modal.focused_field = 6;
                    }
                    self.streaming_hub.handle_key(KeyCode::Up);
                }
                MouseEventKind::ScrollDown => {
                    if rect_contains(ahb.track_list_area, col, row) {
                        self.streaming_hub.account_modal.focused_field = 7;
                    } else if rect_contains(ahb.playlist_list_area, col, row) {
                        self.streaming_hub.account_modal.focused_field = 6;
                    }
                    self.streaming_hub.handle_key(KeyCode::Down);
                }
                MouseEventKind::Down(MouseButton::Left) => {
                    if rect_contains(ahb.btn_close, col, row)
                        || (ahb.modal_rect.width > 0 && !rect_contains(ahb.modal_rect, col, row))
                    {
                        self.streaming_hub.account_modal.pending_auto_action = None;
                        self.streaming_hub.account_modal.pending_wait_ids.clear();
                        self.streaming_hub.account_modal.is_open = false;
                        self.set_status("Closed Saved Playlists.");
                    } else if rect_contains(ahb.btn_add_scrape, col, row) {
                        self.streaming_hub.account_modal.submit_paste_url();
                    } else if rect_contains(ahb.url_input, col, row) {
                        self.streaming_hub.account_modal.focused_field = 8;
                    } else if rect_contains(ahb.btn_paste_mode, col, row) {
                        let mode = self.streaming_hub.account_modal.toggle_paste_mode();
                        self.set_status(&format!(
                            "Playlist paste mode: {} ({})",
                            mode.short_label(),
                            mode.description()
                        ));
                    } else if rect_contains(ahb.btn_sync_all, col, row) {
                        self.streaming_hub.account_modal.sync_all_saved_playlists();
                    } else if rect_contains(ahb.btn_browser_sync, col, row) {
                        self.streaming_hub.account_modal.auto_detect();
                    } else if rect_contains(ahb.btn_playlists_all, col, row) {
                        self.streaming_hub
                            .account_modal
                            .set_all_collections_checked(true);
                    } else if rect_contains(ahb.btn_playlists_none, col, row) {
                        self.streaming_hub
                            .account_modal
                            .set_all_collections_checked(false);
                    } else if rect_contains(ahb.btn_resync, col, row) {
                        self.streaming_hub.account_modal.resync_selected_playlist();
                    } else if rect_contains(ahb.btn_remove, col, row) {
                        self.streaming_hub.account_modal.remove_selected_playlist();
                    } else if rect_contains(ahb.btn_select_all, col, row) {
                        self.streaming_hub
                            .account_modal
                            .select_all_current_tracks(true);
                    } else if rect_contains(ahb.btn_clear_sel, col, row) {
                        self.streaming_hub
                            .account_modal
                            .select_all_current_tracks(false);
                    } else if rect_contains(ahb.btn_sort, col, row) {
                        self.streaming_hub.account_modal.focused_field = 5;
                        self.streaming_hub
                            .account_modal
                            .handle_key(KeyCode::Char('o'));
                    } else if rect_contains(ahb.btn_play_selected, col, row) {
                        if let Some(action) =
                            self.streaming_hub.account_modal.trigger_play_selected()
                        {
                            self.streaming_hub.apply_account_modal_action(action);
                        }
                    } else if rect_contains(ahb.btn_add_queue, col, row) {
                        if let Some(action) =
                            self.streaming_hub.account_modal.trigger_add_to_queue()
                        {
                            self.streaming_hub.apply_account_modal_action(action);
                        }
                    } else if rect_contains(ahb.btn_save_playlist, col, row) {
                        self.streaming_hub.account_modal.save_selected_playlist();
                        let msg = self.streaming_hub.account_modal.status_message.clone();
                        self.set_status(&msg);
                    } else if let Some((_, idx)) = ahb
                        .playlist_checkbox_rects
                        .iter()
                        .find(|(r, _)| rect_contains(*r, col, row))
                    {
                        self.streaming_hub
                            .account_modal
                            .toggle_collection_checked(*idx);
                    } else if let Some((_, idx)) = ahb
                        .playlist_rows
                        .iter()
                        .find(|(r, _)| rect_contains(*r, col, row))
                    {
                        let idx = *idx;
                        if self.is_double_click(col, row) {
                            if let Some(action) = self
                                .streaming_hub
                                .account_modal
                                .trigger_play_single_collection(idx)
                            {
                                self.streaming_hub.apply_account_modal_action(action);
                            }
                        } else {
                            self.streaming_hub.account_modal.select_collection(idx);
                        }
                    } else if let Some((_, idx)) = ahb
                        .track_rows
                        .iter()
                        .find(|(r, _)| rect_contains(*r, col, row))
                    {
                        self.streaming_hub
                            .account_modal
                            .toggle_track_selection(*idx);
                    }
                }
                MouseEventKind::Down(MouseButton::Right) => {
                    self.streaming_hub.account_modal.pending_auto_action = None;
                    self.streaming_hub.account_modal.pending_wait_ids.clear();
                    self.streaming_hub.account_modal.is_open = false;
                }
                _ => {}
            }
            return Some(false);
        }
        if self.active_mode == WorkstationMode::StreamingHub && self.streaming_hub.sort_modal_open {
            let shb = self.streaming_hub.hitboxes.clone();
            if matches!(mouse.kind, MouseEventKind::Down(MouseButton::Left)) {
                if rect_contains(shb.btn_queue_sort, col, row) {
                    self.streaming_hub.sort_modal_open = false;
                    return Some(false);
                }
                for (idx, r) in shb.sort_mode_rows.iter().enumerate() {
                    if rect_contains(*r, col, row) {
                        self.streaming_hub.sort_modal_selected_idx = idx;
                        self.streaming_hub.handle_key(KeyCode::Enter);
                        return Some(false);
                    }
                }
                let priorities = [
                    crate::harvest::library_sync::DividerPlatformPriority::SpotifyFirst,
                    crate::harvest::library_sync::DividerPlatformPriority::AppleMusicFirst,
                    crate::harvest::library_sync::DividerPlatformPriority::YouTubeFirst,
                ];
                for (idx, r) in shb.sort_platform_pills.iter().enumerate() {
                    if rect_contains(*r, col, row) {
                        self.streaming_hub
                            .set_divider_platform_priority(priorities[idx]);
                        return Some(false);
                    }
                }
                let subsorts = [
                    crate::harvest::library_sync::DividerSubSort::LatestAdded,
                    crate::harvest::library_sync::DividerSubSort::OldestAdded,
                    crate::harvest::library_sync::DividerSubSort::ArtistAZ,
                    crate::harvest::library_sync::DividerSubSort::TitleAZ,
                    crate::harvest::library_sync::DividerSubSort::DurationShortest,
                    crate::harvest::library_sync::DividerSubSort::DurationLongest,
                ];
                for (idx, r) in shb.sort_subsort_pills.iter().enumerate() {
                    if rect_contains(*r, col, row) {
                        self.streaming_hub.set_divider_sub_sort(subsorts[idx]);
                        return Some(false);
                    }
                }
                let colors = [
                    crate::harvest::library_sync::PlatformColorMode::None,
                    crate::harvest::library_sync::PlatformColorMode::Accent,
                    crate::harvest::library_sync::PlatformColorMode::Full,
                ];
                for (idx, r) in shb.sort_color_pills.iter().enumerate() {
                    if rect_contains(*r, col, row) {
                        self.streaming_hub.set_platform_color_mode(colors[idx]);
                        return Some(false);
                    }
                }
                if !rect_contains(shb.sort_modal_rect, col, row) {
                    self.streaming_hub.sort_modal_open = false;
                }
            } else if matches!(mouse.kind, MouseEventKind::Down(MouseButton::Right)) {
                self.streaming_hub.sort_modal_open = false;
            }
            return Some(false);
        }

        None
    }

    pub(super) fn handle_unified_settings_modal_mouse(&mut self, mouse: MouseEvent) -> Option<bool> {
        if self.settings_modal.is_some() {
            let snap = self.build_settings_snapshot();
            let action = if let Some(ref mut modal) = self.settings_modal {
                modal.handle_mouse(mouse, &snap)
            } else {
                crate::ui::settings_modal::SettingsAction::None
            };
            self.handle_settings_action(action);
            return Some(false);
        }
        None
    }
}
