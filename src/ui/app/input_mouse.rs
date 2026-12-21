//! Mouse hit-testing and click/scroll dispatch split by modal layer and workspace.

use std::time::{Duration, Instant};

use crossterm::event::{KeyCode, MouseButton, MouseEvent, MouseEventKind};

use crate::dsp::streamer::SyncMode;
use crate::ui::context_menu::{ContextMenuState, ContextTarget};
use crate::ui::downloader::{DownloaderTab, JobPhase};
use crate::ui::keybinds_modal::{rect_contains, KeybindsCategory, KeybindsHit};
use crate::ui::mode_modal::WorkstationMode;
use crate::ui::nicotine_modal::NicotineModalAction;

use super::render_eq::mastering_controls_for_category;
use super::App;

impl App {
    fn is_double_click(&mut self, col: u16, row: u16) -> bool {
        let now = Instant::now();
        let hit = if let Some((prev_time, prev_col, prev_row)) = self.last_click {
            now.duration_since(prev_time) <= Duration::from_millis(450)
                && prev_col.abs_diff(col) <= 2
                && prev_row == row
        } else {
            false
        };
        if hit {
            self.last_click = None;
        } else {
            self.last_click = Some((now, col, row));
        }
        hit
    }

    /// Handles all mouse interactions (Left-Click, Right-Click Context Menus, Hover, Scroll Wheel).
    /// Returns `true` if the user clicked Quit.
    /// Returns `true` if the user clicked Quit.
    pub fn handle_mouse_event(&mut self, mouse: MouseEvent) -> bool {
        if let Some(quit) = self.handle_blocking_modal_mouse(mouse) {
            return quit;
        }
        if self.handle_header_mouse(mouse) {
            return false;
        }
        match self.active_mode {
            WorkstationMode::Downloader => self.handle_downloader_mouse(mouse),
            WorkstationMode::SystemEq => self.handle_system_eq_mouse(mouse),
            WorkstationMode::StreamingHub => self.handle_streaming_hub_mouse(mouse),
        }
        false
    }

    fn handle_blocking_modal_mouse(&mut self, mouse: MouseEvent) -> Option<bool> {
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
                        self.clear_workspace_text_edit_flags();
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
                                self.theme.cycle();
                                self.set_status(&format!("Theme: {}", self.theme.name));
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

        // 3. Global bottom `[ Keybinds ]` button click
        if matches!(mouse.kind, MouseEventKind::Down(MouseButton::Left))
            && rect_contains(self.keybinds_btn_rect, col, row)
        {
            let cat = self.active_keybinds_category();
            self.keybinds_modal.toggle(cat);
            return Some(false);
        }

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
                        self.active_mode = self.mode_modal.current_mode();
                        self.mode_modal.is_open = false;
                        self.set_status(&format!("Workspace: {:?}", self.active_mode));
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
                                self.set_status(&format!("Selected lossless candidate: {}", c.filename));
                            }
                            NicotineModalAction::SelectAccount(acc) => {
                                self.downloader.active_soulseek_user = Some(acc.username.clone());
                                self.set_status(&format!("Verified Soulseek account: {} ({})", acc.username, acc.source));
                            }
                            NicotineModalAction::Logout => {
                                crate::harvest::soulseek::SoulseekOrchestrator::global().logout_blocking();
                                self.downloader.active_soulseek_user = None;
                                let msg = "Logged out of Soulseek (session disconnected).".to_string();
                                self.nicotine_modal.status_msg = msg.clone();
                                self.set_status(&msg);
                            }
                            NicotineModalAction::RemoveAccount(acc) => {
                                crate::harvest::soulseek::SoulseekOrchestrator::global().logout_blocking();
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
                                if let Some(acc) = self.nicotine_modal.accounts.get(self.nicotine_modal.selected_account_idx).cloned() {
                                    self.set_status(&format!("Reconnecting to Soulseek as '{}'...", acc.username));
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

        // 3f. Hearing Safety & Listening Comfort Popup: full mouse support
        if self.hearing_modal.is_open {
            let act = self.hearing_modal.handle_mouse(col, row, mouse.kind);
            self.apply_hearing_modal_action(act);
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
                        self.downloader.adv_search.target_engine = crate::ui::AcquisitionPolicy::LosslessOnly;
                    } else if rect_contains(hb.search_mode_fallback, col, row) {
                        self.downloader.adv_search.focused_field = 4;
                        self.downloader.adv_search.target_engine = crate::ui::AcquisitionPolicy::Fallback;
                    } else if rect_contains(hb.search_mode_mp3, col, row) {
                        self.downloader.adv_search.focused_field = 4;
                        self.downloader.adv_search.target_engine = crate::ui::AcquisitionPolicy::StandardMp3;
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
                    if rect_contains(hb.picker_keybinds_btn, col, row) {
                        self.downloader.picker.is_filtering = false;
                        self.keybinds_modal.open(KeybindsCategory::ReleasePicker);
                    } else if rect_contains(hb.picker_scope_single, col, row) {
                        self.downloader.picker.is_filtering = false;
                        self.downloader.picker.download_entire_album = false;
                        self.downloader.picker.selected_idx = 0;
                        self.downloader.picker.list_state.select(Some(0));
                    } else if rect_contains(hb.picker_scope_album, col, row) {
                        self.downloader.picker.is_filtering = false;
                        self.downloader.picker.download_entire_album = true;
                        self.downloader.picker.selected_idx = 0;
                        self.downloader.picker.list_state.select(Some(0));
                    } else if rect_contains(hb.picker_sort_btn, col, row) {
                        self.downloader.picker.is_filtering = false;
                        self.downloader.handle_key(KeyCode::Char('s'));
                    } else if rect_contains(hb.picker_filter_btn, col, row) {
                        self.downloader.picker.is_filtering = true;
                    } else if rect_contains(hb.picker_swarm_dropdown_btn, col, row) {
                        self.downloader.picker.is_filtering = false;
                        self.downloader.picker.show_swarm_dropdown = !self.downloader.picker.show_swarm_dropdown;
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
                    } else if let Some(track_idx) = self.downloader.picker_album_track_at(col, row) {
                        self.downloader.picker.is_filtering = false;
                        if self.is_double_click(col, row) {
                            self.downloader.download_single_track_from_selected_album(track_idx);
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
        if self.active_mode == WorkstationMode::Downloader && self.downloader.seed_expansion.is_open {
            let hb = self.downloader.hitboxes.clone();
            if matches!(mouse.kind, MouseEventKind::Down(MouseButton::Left)) {
                self.downloader.seed_expansion.editing_time = false;
                if rect_contains(hb.seed_btn_expand, col, row) {
                    self.downloader.handle_key(KeyCode::Char('p'));
                } else if rect_contains(hb.seed_btn_use, col, row) {
                    self.downloader.handle_key(KeyCode::Char('u'));
                } else if rect_contains(hb.seed_btn_cancel, col, row)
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
        if self.active_mode == WorkstationMode::Downloader && self.downloader.show_query_override_modal {
            let hb = self.downloader.hitboxes.clone();
            if (matches!(mouse.kind, MouseEventKind::Down(MouseButton::Left))
                && !rect_contains(hb.query_override_rect, col, row))
                || matches!(mouse.kind, MouseEventKind::Down(MouseButton::Right))
            {
                self.downloader.handle_key(KeyCode::Esc);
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
        if self.active_mode == WorkstationMode::StreamingHub && self.streaming_hub.account_modal.is_open {
            if self.streaming_hub.account_modal.link_bank_modal.is_open {
                match mouse.kind {
                    MouseEventKind::ScrollUp => {
                        self.streaming_hub.account_modal.link_bank_modal.handle_key(KeyCode::Up);
                    }
                    MouseEventKind::ScrollDown => {
                        self.streaming_hub.account_modal.link_bank_modal.handle_key(KeyCode::Down);
                    }
                    MouseEventKind::Down(MouseButton::Right) => {
                        self.streaming_hub.account_modal.link_bank_modal.handle_key(KeyCode::Esc);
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
                        self.streaming_hub.account_modal.set_all_collections_checked(true);
                    } else if rect_contains(ahb.btn_playlists_none, col, row) {
                        self.streaming_hub.account_modal.set_all_collections_checked(false);
                    } else if rect_contains(ahb.btn_resync, col, row) {
                        self.streaming_hub.account_modal.resync_selected_playlist();
                    } else if rect_contains(ahb.btn_remove, col, row) {
                        self.streaming_hub.account_modal.remove_selected_playlist();
                    } else if rect_contains(ahb.btn_select_all, col, row) {
                        self.streaming_hub.account_modal.select_all_current_tracks(true);
                    } else if rect_contains(ahb.btn_clear_sel, col, row) {
                        self.streaming_hub.account_modal.select_all_current_tracks(false);
                    } else if rect_contains(ahb.btn_sort, col, row) {
                        self.streaming_hub.account_modal.focused_field = 5;
                        self.streaming_hub.account_modal.handle_key(KeyCode::Char('o'));
                    } else if rect_contains(ahb.btn_play_selected, col, row) {
                        if let Some(action) = self.streaming_hub.account_modal.trigger_play_selected() {
                            self.streaming_hub.apply_account_modal_action(action);
                        }
                    } else if rect_contains(ahb.btn_add_queue, col, row) {
                        if let Some(action) = self.streaming_hub.account_modal.trigger_add_to_queue() {
                            self.streaming_hub.apply_account_modal_action(action);
                        }
                    } else if rect_contains(ahb.btn_save_playlist, col, row) {
                        self.streaming_hub.account_modal.save_selected_playlist();
                        let msg = self.streaming_hub.account_modal.status_message.clone();
                        self.set_status(&msg);
                    } else if let Some((_, idx)) = ahb.playlist_checkbox_rects.iter().find(|(r, _)| rect_contains(*r, col, row)) {
                        self.streaming_hub.account_modal.toggle_collection_checked(*idx);
                    } else if let Some((_, idx)) = ahb.playlist_rows.iter().find(|(r, _)| rect_contains(*r, col, row)) {
                        let idx = *idx;
                        if self.is_double_click(col, row) {
                            if let Some(action) = self.streaming_hub.account_modal.trigger_play_single_collection(idx) {
                                self.streaming_hub.apply_account_modal_action(action);
                            }
                        } else {
                            self.streaming_hub.account_modal.select_collection(idx);
                        }
                    } else if let Some((_, idx)) = ahb.track_rows.iter().find(|(r, _)| rect_contains(*r, col, row)) {
                        self.streaming_hub.account_modal.toggle_track_selection(*idx);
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
                        self.streaming_hub.set_divider_platform_priority(priorities[idx]);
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

    fn handle_header_mouse(&mut self, mouse: MouseEvent) -> bool {
        let col = mouse.column;
        let row = mouse.row;
        // 6. Top Header Workspace Pills & Interactive Status Controls (Sound / DAC / Theme / DSP / Update)
        match mouse.kind {
            MouseEventKind::Down(MouseButton::Left) => {
                for &(rect, mode) in &self.header_mode_hitboxes {
                    if rect_contains(rect, col, row) {
                        self.clear_workspace_text_edit_flags();
                        self.active_mode = mode;
                        self.set_status(&format!("Switched to {:?}", mode));
                        return true;
                    }
                }
                if rect_contains(self.header_hitboxes.btn_sound_engine, col, row) {
                    let (_, msg) = self.streamer.toggle_input_capture();
                    self.set_status(&msg);
                    return true;
                }
                if rect_contains(self.header_hitboxes.btn_dac, col, row) {
                    let new_flavor = self.streamer.cycle_dac_flavor();
                    self.set_status(&format!("DAC: {}", new_flavor.label()));
                    return true;
                }
                if rect_contains(self.header_hitboxes.btn_theme, col, row) {
                    self.theme.cycle();
                    self.set_status(&format!("Theme: {}", self.theme.name));
                    return true;
                }
                if rect_contains(self.header_hitboxes.btn_dsp_status, col, row) {
                    let toggled = if let Ok(mut pipe) = self.streamer.pipeline.lock() {
                        pipe.bypass = !pipe.bypass;
                        Some(pipe.bypass)
                    } else {
                        None
                    };
                    if let Some(bypassed) = toggled {
                        self.streamer.publish_pipeline_params();
                        self.set_status(if bypassed {
                            "DSP Bypass: ON (Clean Pass-Through)"
                        } else {
                            "DSP Bypass: OFF (Active)"
                        });
                    }
                    return true;
                }
                if rect_contains(self.header_hitboxes.btn_update, col, row) {
                    let _ = self.update_modal.open_or_check_now();
                    return true;
                }
            }
            MouseEventKind::Down(MouseButton::Right) => {
                if rect_contains(self.header_hitboxes.btn_dac, col, row) {
                    let new_flavor = self.streamer.cycle_dac_flavor_reverse();
                    self.set_status(&format!("DAC: {}", new_flavor.label()));
                    return true;
                }
                if rect_contains(self.header_hitboxes.btn_theme, col, row) {
                    self.theme.cycle_reverse();
                    self.set_status(&format!("Theme: {}", self.theme.name));
                    return true;
                }
            }
            _ => {}
        }

        false
    }

    fn handle_downloader_mouse(&mut self, mouse: MouseEvent) {
        let col = mouse.column;
        let row = mouse.row;
                let hb = self.downloader.hitboxes.clone();
                // Secondary Downloader Modals (Seed Expansion & Query Override)
                if self.downloader.seed_expansion.is_open {
                    if matches!(mouse.kind, MouseEventKind::Down(MouseButton::Left)) {
                        if rect_contains(hb.seed_btn_expand, col, row) {
                            self.downloader.handle_key(KeyCode::Char('p'));
                        } else if rect_contains(hb.seed_btn_use, col, row) {
                            self.downloader.handle_key(KeyCode::Char('u'));
                        } else if rect_contains(hb.seed_btn_cancel, col, row)
                            || !rect_contains(hb.seed_modal_rect, col, row)
                        {
                            self.downloader.handle_key(KeyCode::Esc);
                        }
                    }
                    return;
                }
                if self.downloader.show_query_override_modal {
                    if matches!(mouse.kind, MouseEventKind::Down(MouseButton::Left))
                        && !rect_contains(hb.query_override_rect, col, row)
                    {
                        self.downloader.handle_key(KeyCode::Esc);
                    }
                    return;
                }

                if self.downloader.export_modal.is_open {
                    if matches!(mouse.kind, MouseEventKind::Down(MouseButton::Left)) {
                        if rect_contains(hb.export_confirm_btn, col, row) {
                            self.downloader.start_export();
                        } else if rect_contains(hb.export_cancel_btn, col, row)
                            || !rect_contains(hb.export_modal_rect, col, row)
                        {
                            self.downloader.export_modal.close();
                        }
                    }
                    return;
                }

                match mouse.kind {
                    MouseEventKind::ScrollUp => match self.downloader.active_tab {
                        DownloaderTab::Queue => {
                            self.downloader.scroll_queue(-2);
                        }
                        DownloaderTab::Library => {
                            self.downloader.library.scroll(-2);
                        }
                        DownloaderTab::Eq => {
                            for (i, band_rect) in hb.eq_band_cols.iter().enumerate() {
                                if rect_contains(*band_rect, col, row) {
                                    self.downloader.eq.selected_band = i;
                                    break;
                                }
                            }
                            self.downloader.handle_key(KeyCode::Up);
                            self.sync_downloader_eq();
                        }
                        DownloaderTab::Editor => {
                            self.downloader.editor.zoom_in();
                        }
                        DownloaderTab::Visuals => {
                            self.downloader.handle_key(KeyCode::Up);
                        }
                    },
                    MouseEventKind::ScrollDown => match self.downloader.active_tab {
                        DownloaderTab::Queue => {
                            self.downloader.scroll_queue(2);
                        }
                        DownloaderTab::Library => {
                            self.downloader.library.scroll(2);
                        }
                        DownloaderTab::Eq => {
                            for (i, band_rect) in hb.eq_band_cols.iter().enumerate() {
                                if rect_contains(*band_rect, col, row) {
                                    self.downloader.eq.selected_band = i;
                                    break;
                                }
                            }
                            self.downloader.handle_key(KeyCode::Down);
                            self.sync_downloader_eq();
                        }
                        DownloaderTab::Editor => {
                            self.downloader.editor.zoom_out();
                        }
                        DownloaderTab::Visuals => {
                            self.downloader.handle_key(KeyCode::Down);
                        }
                    },
                    MouseEventKind::Down(MouseButton::Left) => {
                        if rect_contains(hb.tab_queue, col, row) {
                            self.downloader.active_tab = DownloaderTab::Queue;
                        } else if rect_contains(hb.tab_library, col, row) {
                            self.downloader.active_tab = DownloaderTab::Library;
                            if self.downloader.library.root_dir.is_none() {
                                self.downloader.library.scan_directory(
                                    &crate::ui::downloader::DownloaderState::downloads_directory(),
                                );
                            }
                        } else if rect_contains(hb.tab_eq, col, row) {
                            self.downloader.active_tab = DownloaderTab::Eq;
                        } else if rect_contains(hb.tab_editor, col, row) {
                            self.downloader.active_tab = DownloaderTab::Editor;
                        } else if rect_contains(hb.tab_visuals, col, row) {
                            self.downloader.active_tab = DownloaderTab::Visuals;
                            if !self.downloader.player.has_loaded_audio() {
                                self.downloader.load_selected_track_into_player();
                            }
                        } else if rect_contains(hb.btn_search_download, col, row) {
                            self.downloader.open_search_modal();
                        } else if rect_contains(hb.btn_soulseek_account, col, row) {
                            self.nicotine_modal.open_accounts();
                            self.set_status("Opened Soulseek Account & Sharing settings.");
                        } else {
                            match self.downloader.active_tab {
                                DownloaderTab::Queue => {
                                    if let Some(idx) = self.downloader.queue_row_at(col, row) {
                                        self.downloader.queue.selected_idx = idx;
                                        self.downloader.queue.list_state.select(Some(idx));
                                        if self.is_double_click(col, row) {
                                            if let Some(job) = self.downloader.queue.jobs.get(idx) {
                                                match &job.phase {
                                                    JobPhase::AwaitingSelection(_, _) => {
                                                        self.downloader.open_picker_for_job(idx);
                                                    }
                                                    JobPhase::Completed => {
                                                        self.downloader.active_tab = DownloaderTab::Visuals;
                                                        self.downloader.load_selected_track_into_player();
                                                    }
                                                    _ => {}
                                                }
                                            }
                                        }
                                    }
                                }
                                DownloaderTab::Library => {
                                    if rect_contains(hb.mini_play_btn, col, row) {
                                        self.downloader.player.toggle();
                                    } else if rect_contains(hb.mini_seek_bar, col, row) && hb.mini_seek_bar.width > 2 {
                                        let rel = col.saturating_sub(hb.mini_seek_bar.x + 1) as f32
                                            / (hb.mini_seek_bar.width - 2).max(1) as f32;
                                        let (_, total) = self.downloader.player.position();
                                        if total > 0.0 {
                                            self.downloader.player.seek_to_secs(rel.clamp(0.0, 1.0) * total);
                                        }
                                    } else if rect_contains(hb.lib_refresh_btn, col, row) {
                                        self.downloader.handle_key(KeyCode::Char('r'));
                                    } else if let Some(row_idx) = self.downloader.lib_row_at(col, row) {
                                        self.downloader.library.selected_row = row_idx;
                                        self.downloader.library.list_state.select(Some(row_idx));
                                        self.downloader.library.cancel_pending_delete();
                                        if self.is_double_click(col, row) {
                                            self.downloader.handle_key(KeyCode::Enter);
                                        }
                                    }
                                }
                                DownloaderTab::Eq => {
                                    if rect_contains(hb.mini_play_btn, col, row) {
                                        self.downloader.handle_key(KeyCode::Char(' '));
                                    } else if rect_contains(hb.eq_export_btn, col, row) {
                                        self.downloader.open_export_modal_for_context();
                                    } else if rect_contains(hb.mini_seek_bar, col, row) && hb.mini_seek_bar.width > 2 {
                                        let rel = col.saturating_sub(hb.mini_seek_bar.x + 1) as f32
                                            / (hb.mini_seek_bar.width - 2).max(1) as f32;
                                        let (_, total) = self.downloader.player.position();
                                        if total > 0.0 {
                                            self.downloader.player.seek_to_secs(rel.clamp(0.0, 1.0) * total);
                                        }
                                    } else if rect_contains(hb.eq_bypass_btn, col, row) {
                                        self.downloader.handle_key(KeyCode::Char('b'));
                                        self.sync_downloader_eq();
                                    } else if rect_contains(hb.eq_hpf_btn, col, row) {
                                        self.downloader.handle_key(KeyCode::Char('h'));
                                        self.sync_downloader_eq();
                                    } else if rect_contains(hb.eq_air_btn, col, row) {
                                        self.downloader.handle_key(KeyCode::Char('a'));
                                        self.sync_downloader_eq();
                                    } else {
                                        for (i, band_rect) in hb.eq_band_cols.iter().enumerate() {
                                            if rect_contains(*band_rect, col, row) {
                                                self.downloader.eq.selected_band = i;
                                                let track_top = band_rect.y.saturating_add(2);
                                                let track_bottom = band_rect.y.saturating_add(band_rect.height.saturating_sub(2));
                                                if row >= track_top && track_bottom > track_top {
                                                    let norm = 1.0 - ((row - track_top) as f32 / (track_bottom - track_top) as f32).clamp(0.0, 1.0);
                                                    let raw_db = -12.0 + norm * 24.0;
                                                    let snapped = (raw_db * 2.0).round() / 2.0;
                                                    self.downloader.eq.band_gains[i] = snapped.clamp(-12.0, 12.0);
                                                    self.sync_downloader_eq();
                                                }
                                                break;
                                            }
                                        }
                                    }
                                }
                                DownloaderTab::Editor => {
                                    if rect_contains(hb.editor_style_btn, col, row) {
                                        self.downloader.handle_key(KeyCode::Char('v'));
                                    } else if rect_contains(hb.editor_waveform_area, col, row)
                                        && self.downloader.editor.has_buffer()
                                        && hb.editor_waveform_area.width > 0
                                    {
                                        let denom = hb.editor_waveform_area.width.saturating_sub(1).max(1) as f32;
                                        let rel = col.saturating_sub(hb.editor_waveform_area.x) as f32 / denom;
                                        let (r0, r1) = self.downloader.editor.visible_ratio_range();
                                        let abs_ratio = (r0 + rel.clamp(0.0, 1.0) * (r1 - r0)).clamp(0.0, 1.0);
                                        let target_secs = abs_ratio * self.downloader.editor.duration_secs();
                                        self.downloader.player.seek_to_secs(target_secs);
                                    } else if rect_contains(hb.editor_btn_in, col, row) {
                                        self.downloader.handle_key(KeyCode::Char('a'));
                                    } else if rect_contains(hb.editor_btn_out, col, row) {
                                        self.downloader.handle_key(KeyCode::Char('b'));
                                    } else if rect_contains(hb.editor_btn_trim, col, row) {
                                        self.downloader.handle_key(KeyCode::Char('t'));
                                    } else if rect_contains(hb.editor_btn_cut, col, row) {
                                        self.downloader.handle_key(KeyCode::Char('d'));
                                    } else if rect_contains(hb.editor_btn_loop_preview, col, row) {
                                        self.downloader.handle_key(KeyCode::Char('l'));
                                    } else if rect_contains(hb.editor_btn_loop_bake, col, row) {
                                        self.downloader.handle_key(KeyCode::Char('o'));
                                    } else if rect_contains(hb.editor_btn_fade, col, row) {
                                        self.downloader.handle_key(KeyCode::Char('f'));
                                    } else if rect_contains(hb.editor_btn_norm, col, row) {
                                        self.downloader.handle_key(KeyCode::Char('n'));
                                    } else if rect_contains(hb.editor_btn_export, col, row) {
                                        self.downloader.open_export_modal_for_context();
                                    } else if rect_contains(hb.editor_btn_undo, col, row) {
                                        self.downloader.handle_key(KeyCode::Char('u'));
                                    } else if rect_contains(hb.editor_btn_redo, col, row) {
                                        self.downloader.handle_key(KeyCode::Char('y'));
                                    } else if rect_contains(hb.editor_btn_merge, col, row) {
                                        self.downloader.bake_merge_queue();
                                    } else if rect_contains(hb.editor_transition_btn, col, row) {
                                        self.downloader.handle_key(KeyCode::Char('g'));
                                    } else {
                                        for &(mr, idx) in &hb.editor_merge_rows {
                                            if rect_contains(mr, col, row) {
                                                self.downloader.editor.merge_selected_idx = idx;
                                                break;
                                            }
                                        }
                                    }
                                }
                                DownloaderTab::Visuals => {
                                    if rect_contains(hb.player_state_btn, col, row) {
                                        self.downloader.handle_key(KeyCode::Char(' '));
                                    } else if rect_contains(hb.player_vol_btn, col, row) {
                                        self.downloader.handle_key(KeyCode::Char('m'));
                                    } else if rect_contains(hb.player_seek_bar, col, row) && hb.player_seek_bar.width > 2 {
                                        let rel = col.saturating_sub(hb.player_seek_bar.x + 1) as f32
                                            / (hb.player_seek_bar.width - 2).max(1) as f32;
                                        let (cur, total) = self.downloader.player.position();
                                        if total > 0.0 {
                                            let target = rel.clamp(0.0, 1.0) * total;
                                            self.downloader.player.seek_by(target - cur);
                                        }
                                    }
                                }
                            }
                        }
                    }
                    MouseEventKind::Down(MouseButton::Right) => {
                        match self.downloader.active_tab {
                            DownloaderTab::Library => {
                                if let Some(row_idx) = self.downloader.lib_row_at(col, row) {
                                    self.downloader.library.selected_row = row_idx;
                                    self.downloader.library.list_state.select(Some(row_idx));
                                    if let Some(item) = self.downloader.library.selected_row_item() {
                                        let target = match item {
                                            crate::ui::downloader::LibraryRow::AlbumHeader(ai) => {
                                                ContextTarget::LibraryAlbum(ai)
                                            }
                                            _ => {
                                                if let Some(p) = self.downloader.library.selected_track_path() {
                                                    ContextTarget::LibraryTrack(p)
                                                } else {
                                                    ContextTarget::DownloaderCanvas
                                                }
                                            }
                                        };
                                        self.context_menu = Some(ContextMenuState::open(target, col, row));
                                    }
                                } else {
                                    self.context_menu = Some(ContextMenuState::open(
                                        ContextTarget::DownloaderCanvas,
                                        col,
                                        row,
                                    ));
                                }
                            }
                            DownloaderTab::Eq => {
                                self.context_menu = Some(ContextMenuState::open(
                                    ContextTarget::DownloaderEqCanvas,
                                    col,
                                    row,
                                ));
                            }
                            DownloaderTab::Visuals => {
                                self.context_menu = Some(ContextMenuState::open(
                                    ContextTarget::DownloaderPlayerCanvas,
                                    col,
                                    row,
                                ));
                            }
                            DownloaderTab::Editor => {
                                let target = if rect_contains(hb.editor_waveform_area, col, row)
                                    && self.downloader.editor.has_buffer()
                                    && hb.editor_waveform_area.width > 0
                                {
                                    let denom = hb.editor_waveform_area.width.saturating_sub(1).max(1) as f32;
                                    let rel = col.saturating_sub(hb.editor_waveform_area.x) as f32 / denom;
                                    let (r0, r1) = self.downloader.editor.visible_ratio_range();
                                    let abs_ratio = (r0 + rel.clamp(0.0, 1.0) * (r1 - r0)).clamp(0.0, 1.0);
                                    let frame = (abs_ratio * self.downloader.editor.samples.len() as f32)
                                        .round() as usize;
                                    ContextTarget::EditorWaveform(
                                        frame.min(self.downloader.editor.samples.len()),
                                    )
                                } else {
                                    ContextTarget::EditorCanvas
                                };
                                self.context_menu = Some(ContextMenuState::open(target, col, row));
                            }
                            _ => {
                                if let Some(idx) = self.downloader.queue_row_at(col, row) {
                                    self.downloader.queue.selected_idx = idx;
                                    self.downloader.queue.list_state.select(Some(idx));
                                    self.context_menu = Some(ContextMenuState::open(
                                        ContextTarget::DownloadJob(idx),
                                        col,
                                        row,
                                    ));
                                } else {
                                    self.context_menu = Some(ContextMenuState::open(
                                        ContextTarget::DownloaderCanvas,
                                        col,
                                        row,
                                    ));
                                }
                            }
                        }
                    }
                    _ => {}
                }
    }

    fn handle_system_eq_mouse(&mut self, mouse: MouseEvent) {
        let col = mouse.column;
        let row = mouse.row;
                let eq_hb = self.system_eq_hitboxes.clone();
                match mouse.kind {
                    MouseEventKind::Down(MouseButton::Left) => {
                        // Sub-tabs [1]..[5]
                        for (i, tab_rect) in eq_hb.tabs.iter().enumerate() {
                            if rect_contains(*tab_rect, col, row) {
                                self.active_tab = i;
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
                                        let track_bottom = band_rect.y.saturating_add(band_rect.height.saturating_sub(2));
                                        if row >= track_top && track_bottom > track_top {
                                            let norm = 1.0 - ((row - track_top) as f32 / (track_bottom - track_top) as f32).clamp(0.0, 1.0);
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
                                    self.cycle_mastering_preset(false);
                                } else if rect_contains(eq_hb.mastering_preset_next, col, row)
                                    || rect_contains(eq_hb.mastering_preset_label, col, row)
                                {
                                    self.cycle_mastering_preset(true);
                                } else if rect_contains(eq_hb.mastering_dac_prev, col, row) {
                                    let flavor = self.streamer.cycle_dac_flavor_reverse();
                                    self.set_status(&format!("Sound Flavor: {}", flavor.label()));
                                } else if rect_contains(eq_hb.mastering_dac_next, col, row)
                                    || rect_contains(eq_hb.mastering_dac_label, col, row)
                                {
                                    let flavor = self.streamer.cycle_dac_flavor();
                                    self.set_status(&format!("Sound Flavor: {}", flavor.label()));
                                } else if rect_contains(eq_hb.mastering_reset_btn, col, row) {
                                    self.reset_all_settings();
                                } else {
                                    // Check 4 category tabs
                                    for (cat_idx, cat_rect) in eq_hb.mastering_cat_tabs.iter().enumerate() {
                                        if rect_contains(*cat_rect, col, row) {
                                            self.mastering_category = cat_idx;
                                            let ctrls = mastering_controls_for_category(cat_idx);
                                            self.selected_mastering_idx = ctrls[0];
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
                                if rect_contains(eq_hb.routing_mode_sys, col, row) {
                                    let (_, msg) = self.streamer.set_input_capture_user(true);
                                    self.routing_device_cache = None;
                                    self.set_status(&msg);
                                } else if rect_contains(eq_hb.routing_mode_app, col, row) {
                                    let (_, msg) = self.streamer.set_input_capture_user(false);
                                    self.routing_device_cache = None;
                                    self.set_status(&msg);
                                } else if rect_contains(eq_hb.routing_status_btn, col, row)
                                    || rect_contains(eq_hb.routing_pause_btn, col, row)
                                {
                                    let paused = self.streamer.toggle_pause();
                                    self.set_status(if paused {
                                        "Audio playback paused."
                                    } else {
                                        "Audio playback resumed."
                                    });
                                } else if rect_contains(eq_hb.routing_auto_btn, col, row) {
                                    if self.streamer.user_pinned_output {
                                        let (dev, _) = self.streamer.rescan_output_devices(true);
                                        self.routing_device_cache = None;
                                        self.sync_active_transducer_gear();
                                        self.set_status(&format!("Auto-Pick Best ON -> {}", dev));
                                    } else {
                                        self.streamer.user_pinned_output = true;
                                        self.set_status("Auto-Pick Best OFF (Current speaker pinned).");
                                    }
                                } else if rect_contains(eq_hb.routing_refresh_btn, col, row) {
                                    let (dev, _) = self.streamer.rescan_output_devices(false);
                                    self.routing_device_cache = None;
                                    self.sync_active_transducer_gear();
                                    self.set_status(&format!("Refreshed audio devices (Active: {}).", dev));
                                } else if rect_contains(eq_hb.routing_resync_btn, col, row) {
                                    self.streamer.force_resync();
                                    self.set_status("Audio engine re-synced cleanly.");
                                } else if rect_contains(eq_hb.routing_hearing_lower_btn, col, row) {
                                    let msg = self.lower_volume_to_safe_limit();
                                    self.set_status(&msg);
                                } else if rect_contains(eq_hb.routing_hearing_limit_btn, col, row)
                                    || rect_contains(eq_hb.routing_hearing_adjust_btn, col, row)
                                {
                                    self.hearing_modal.open();
                                    self.set_status("Opened Hearing Safety & Gear Calibration.");
                                } else {
                                    // 4 plain-English delay presets
                                    let target_modes = [
                                        SyncMode::Extreme,
                                        SyncMode::Ultra,
                                        SyncMode::Balanced,
                                        SyncMode::Stable,
                                    ];
                                    for (idx, btn) in eq_hb.routing_sync_btns.iter().enumerate() {
                                        if rect_contains(*btn, col, row) {
                                            let target = target_modes[idx];
                                            self.streamer.set_sync_mode(target);
                                            self.set_status(&format!("Audio Delay Preset: {}", target.label()));
                                            return;
                                        }
                                    }
                                    // Individually clickable speaker / headphone rows
                                    for (dev_name, dev_rect) in &eq_hb.routing_device_rows {
                                        if rect_contains(*dev_rect, col, row) {
                                            let chosen = self.streamer.select_output_device_by_name(dev_name);
                                            self.routing_device_cache = None;
                                            self.sync_active_transducer_gear();
                                            self.set_status(&format!("Sound output switched to: {}", chosen));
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
                                            if let Some(gear) = self.gear_library.gears.iter().find(|g| g.id == *id).cloned() {
                                                self.open_edit_gear_wizard(&gear);
                                            }
                                            return;
                                        }
                                        if rect_contains(*del_r, col, row) {
                                            self.delete_gear_from_library(id);
                                            return;
                                        }
                                        if rect_contains(*sel_r, col, row) {
                                            if let Some(gear) = self.gear_library.gears.iter().find(|g| g.id == *id).cloned() {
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
                                        let active_id = self.gear_library.active_gear_id.as_deref().unwrap_or("");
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
                                self.selected_mastering_preset_idx =
                                    (self.selected_mastering_preset_idx + 2)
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

    fn handle_streaming_hub_mouse(&mut self, mouse: MouseEvent) {
        let col = mouse.column;
        let row = mouse.row;
                let shb = self.streaming_hub.hitboxes.clone();
                match mouse.kind {
                    MouseEventKind::ScrollUp => {
                        if rect_contains(shb.vol_bar, col, row)
                            || rect_contains(shb.btn_vol_down, col, row)
                            || rect_contains(shb.btn_vol_up, col, row)
                        {
                            if let Some(ref p) = self.streaming_hub.player {
                                let v = p.adjust_volume_pct(5);
                                self.set_status(&format!("Stream Volume: {}%", v));
                            }
                        } else {
                            self.streaming_hub.scroll_queue(-3);
                        }
                    }
                    MouseEventKind::ScrollDown => {
                        if rect_contains(shb.vol_bar, col, row)
                            || rect_contains(shb.btn_vol_down, col, row)
                            || rect_contains(shb.btn_vol_up, col, row)
                        {
                            if let Some(ref p) = self.streaming_hub.player {
                                let v = p.adjust_volume_pct(-5);
                                self.set_status(&format!("Stream Volume: {}%", v));
                            }
                        } else {
                            self.streaming_hub.scroll_queue(3);
                        }
                    }
                    MouseEventKind::Down(MouseButton::Left) => {
                        if rect_contains(shb.btn_paste_mode, col, row) {
                            self.streaming_hub.is_editing_search = false;
                            let mode = self.streaming_hub.account_modal.toggle_paste_mode();
                            self.set_status(&format!(
                                "Playlist paste mode: {} ({})",
                                mode.short_label(),
                                mode.description()
                            ));
                        } else if rect_contains(shb.btn_import_playlist, col, row) {
                            self.streaming_hub.is_editing_search = false;
                            self.streaming_hub.saved_playlists_modal.close();
                            self.streaming_hub.account_modal.open_for_import();
                        } else if rect_contains(shb.btn_saved_playlists, col, row) {
                            self.streaming_hub.is_editing_search = false;
                            self.streaming_hub.account_modal.is_open = false;
                            self.streaming_hub.saved_playlists_modal.youtube_browser =
                                self.streaming_hub.account_modal.selected_browser();
                            self.streaming_hub.saved_playlists_modal.deduplicate =
                                self.streaming_hub.account_modal.deduplicate;
                            self.streaming_hub.saved_playlists_modal.sort_mode =
                                self.streaming_hub.account_modal.sort_mode;
                            self.streaming_hub.saved_playlists_modal.open();
                        } else if rect_contains(shb.btn_queue_sort, col, row) {
                            self.streaming_hub.is_editing_search = false;
                            self.streaming_hub.toggle_sort_modal();
                        } else if rect_contains(shb.search_bar, col, row) {
                            self.streaming_hub.is_editing_search = true;
                        } else if rect_contains(shb.viz_area, col, row) {
                            self.streaming_hub.is_editing_search = false;
                            self.streaming_hub.cycle_viz_mode();
                            self.set_status(&format!(
                                "Visualizer switched to {}",
                                self.streaming_hub.viz_mode.label()
                            ));
                        } else if rect_contains(shb.btn_prev, col, row) {
                            self.streaming_hub.is_editing_search = false;
                            self.streaming_hub.play_previous();
                        } else if rect_contains(shb.btn_play_pause, col, row) {
                            self.streaming_hub.is_editing_search = false;
                            self.streaming_hub.handle_key(KeyCode::Char(' '));
                        } else if rect_contains(shb.btn_next, col, row) {
                            self.streaming_hub.is_editing_search = false;
                            self.streaming_hub.play_next();
                        } else if rect_contains(shb.btn_shuffle, col, row) {
                            self.streaming_hub.is_editing_search = false;
                            self.streaming_hub.handle_key(KeyCode::Char('z'));
                        } else if rect_contains(shb.btn_loop, col, row) {
                            self.streaming_hub.is_editing_search = false;
                            self.streaming_hub.handle_key(KeyCode::Char('r'));
                        } else if rect_contains(shb.btn_vol_down, col, row) {
                            self.streaming_hub.is_editing_search = false;
                            if let Some(ref p) = self.streaming_hub.player {
                                let v = p.adjust_volume_pct(-5);
                                self.set_status(&format!("Stream Volume: {}%", v));
                            }
                        } else if rect_contains(shb.btn_vol_up, col, row) {
                            self.streaming_hub.is_editing_search = false;
                            if let Some(ref p) = self.streaming_hub.player {
                                let v = p.adjust_volume_pct(5);
                                self.set_status(&format!("Stream Volume: {}%", v));
                            }
                        } else if rect_contains(shb.vol_bar, col, row) && shb.vol_bar.width > 1 {
                            self.streaming_hub.is_editing_search = false;
                            let rel = col.saturating_sub(shb.vol_bar.x) as f32
                                / shb.vol_bar.width.saturating_sub(1).max(1) as f32;
                            let pct = (rel.clamp(0.0, 1.0) * 100.0).round() as usize;
                            if let Some(ref p) = self.streaming_hub.player {
                                p.set_volume_pct(pct.min(100));
                                self.set_status(&format!("Stream Volume: {}%", pct.min(100)));
                            }
                        } else if rect_contains(shb.progress_bar, col, row) && shb.progress_bar.width > 1 {
                            self.streaming_hub.is_editing_search = false;
                            let rel = col.saturating_sub(shb.progress_bar.x) as f32
                                / shb.progress_bar.width.saturating_sub(1).max(1) as f32;
                            if let Some(ref p) = self.streaming_hub.player {
                                let (cur, total) = p.position();
                                if total > 0.0 {
                                    let target = rel.clamp(0.0, 1.0) * total;
                                    p.seek_by(target - cur);
                                }
                            }
                        } else if rect_contains(shb.btn_preset_prev, col, row) {
                            self.streaming_hub.is_editing_search = false;
                            self.cycle_mastering_preset(false);
                            self.sync_dsp_telemetry();
                        } else if rect_contains(shb.btn_preset_next, col, row) {
                            self.streaming_hub.is_editing_search = false;
                            self.cycle_mastering_preset(true);
                            self.sync_dsp_telemetry();
                        } else if rect_contains(shb.btn_tune_eq, col, row) {
                            self.streaming_hub.is_editing_search = false;
                            self.active_mode = WorkstationMode::SystemEq;
                            self.active_tab = 1; // Sound Enhancer
                            self.set_status("Opened Sound Enhancer.");
                        } else if rect_contains(shb.btn_toggle_bypass, col, row) {
                            self.streaming_hub.is_editing_search = false;
                            let toggled = if let Ok(mut pipe) = self.streamer.pipeline.lock() {
                                pipe.bypass = !pipe.bypass;
                                Some(pipe.bypass)
                            } else {
                                None
                            };
                            if let Some(bypassed) = toggled {
                                self.streamer.publish_pipeline_params();
                                self.sync_dsp_telemetry();
                                self.set_status(if bypassed {
                                    "Sound Engine: Bypassed (Original Sound)"
                                } else {
                                    "Sound Engine: Active"
                                });
                            }
                        } else if let Some(idx) = self.streaming_hub.queue_row_at(col, row) {
                            self.streaming_hub.is_editing_search = false;
                            self.streaming_hub.selected_idx = idx;
                            self.streaming_hub.queue_list_state.select(Some(idx));
                            if self.is_double_click(col, row) {
                                self.streaming_hub.handle_key(KeyCode::Enter);
                            }
                        }
                    }
                    MouseEventKind::Down(MouseButton::Right) => {
                        if let Some(idx) = self.streaming_hub.queue_row_at(col, row) {
                            self.streaming_hub.selected_idx = idx;
                            self.streaming_hub.queue_list_state.select(Some(idx));
                            self.context_menu = Some(ContextMenuState::open(
                                ContextTarget::StreamingTrack(idx),
                                col,
                                row,
                            ));
                        } else {
                            self.context_menu = Some(ContextMenuState::open(
                                ContextTarget::StreamingCanvas,
                                col,
                                row,
                            ));
                        }
                    }
                    _ => {}
                }
    }
}
