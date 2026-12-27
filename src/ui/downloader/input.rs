//! Keyboard and clipboard paste input handling for Downloader tabs and modals.

use crossterm::event::KeyCode;

use crate::harvest::title_cleaner::clean_title;

use super::state::DownloaderState;
use super::types::{DownloaderTab, JobPhase, SwarmDepthPreset};

impl DownloaderState {
    pub fn handle_key(&mut self, code: KeyCode) {
        if self.export_modal.is_open {
            self.handle_export_modal_key(code);
            return;
        }
        if self.library.is_filtering {
            self.handle_library_filter_key(code);
            return;
        }
        if self.adv_search.is_open {
            match code {
                KeyCode::Esc => {
                    self.adv_search.is_open = false;
                    self.status_message = "Closed Search & Download.".to_string();
                }
                KeyCode::Tab | KeyCode::Down => {
                    self.adv_search.focused_field = (self.adv_search.focused_field + 1) % 6;
                }
                KeyCode::BackTab | KeyCode::Up => {
                    self.adv_search.focused_field = (self.adv_search.focused_field + 5) % 6;
                }
                KeyCode::Left | KeyCode::Char('h') if self.adv_search.focused_field == 4 => {
                    self.adv_search.target_engine = self.adv_search.target_engine.prev();
                }
                KeyCode::Right | KeyCode::Char('l') if self.adv_search.focused_field == 4 => {
                    self.adv_search.target_engine = self.adv_search.target_engine.next();
                }
                KeyCode::Left | KeyCode::Char('h') if self.adv_search.focused_field == 5 => {
                    self.selected_quality = self.selected_quality.prev();
                }
                KeyCode::Right | KeyCode::Char('l') if self.adv_search.focused_field == 5 => {
                    self.selected_quality = self.selected_quality.next();
                }
                KeyCode::Char(' ') if self.adv_search.focused_field == 5 => {
                    self.download_lyrics = !self.download_lyrics;
                }
                KeyCode::Char(' ') if self.adv_search.focused_field == 4 => {
                    self.adv_search.target_engine = self.adv_search.target_engine.next();
                }
                KeyCode::Backspace => match self.adv_search.focused_field {
                    0 => {
                        self.input_text.pop();
                    }
                    1 => {
                        self.adv_search.artist.pop();
                    }
                    2 => {
                        self.adv_search.track.pop();
                    }
                    3 => {
                        self.adv_search.album.pop();
                    }
                    _ => {}
                },
                KeyCode::Char(c) if self.adv_search.focused_field < 4 => {
                    match self.adv_search.focused_field {
                        0 => self.input_text.push(c),
                        1 => self.adv_search.artist.push(c),
                        2 => self.adv_search.track.push(c),
                        3 => self.adv_search.album.push(c),
                        _ => {}
                    }
                }
                KeyCode::Enter => {
                    self.submit_unified_search_modal();
                }
                _ => {}
            }
            return;
        }

        if self.seed_expansion.is_open {
            if self.seed_expansion.editing_time {
                match code {
                    KeyCode::Char(c) if c.is_ascii_digit() => {
                        if self.seed_expansion.time_input.len() < 3 {
                            self.seed_expansion.time_input.push(c);
                        }
                    }
                    KeyCode::Backspace => {
                        self.seed_expansion.time_input.pop();
                    }
                    KeyCode::Enter | KeyCode::Char('t') | KeyCode::Char('T') => {
                        if let Ok(val) = self.seed_expansion.time_input.trim().parse::<u64>() {
                            self.seed_expansion.duration_secs = val.clamp(5, 300);
                        }
                        self.seed_expansion.editing_time = false;
                    }
                    KeyCode::Esc => {
                        self.seed_expansion.editing_time = false;
                    }
                    _ => {}
                }
                return;
            }

            match code {
                KeyCode::Left | KeyCode::Down | KeyCode::Char('[') => {
                    self.seed_expansion.duration_secs =
                        self.seed_expansion.duration_secs.saturating_sub(5).max(10);
                    self.seed_expansion.time_input = self.seed_expansion.duration_secs.to_string();
                }
                KeyCode::Right | KeyCode::Up | KeyCode::Char(']') => {
                    self.seed_expansion.duration_secs =
                        (self.seed_expansion.duration_secs + 5).min(300);
                    self.seed_expansion.time_input = self.seed_expansion.duration_secs.to_string();
                }
                KeyCode::Char('t') | KeyCode::Char('T') => {
                    self.seed_expansion.editing_time = true;
                    self.seed_expansion.time_input = self.seed_expansion.duration_secs.to_string();
                }
                KeyCode::Char('p') | KeyCode::Char('P') => {
                    self.seed_expansion.target_seeds += 10;
                    self.seed_expansion.search_duration_secs = self.seed_expansion.duration_secs;
                    self.seed_expansion.is_open = false;
                    let target = self.seed_expansion.target_seeds;
                    let duration = self.seed_expansion.search_duration_secs;
                    if let Some(id) = self.seed_expansion.job_id {
                        let raw_query = if !self.seed_expansion.query.is_empty() {
                            self.seed_expansion.query.clone()
                        } else if let Some(j) = self.queue.jobs.iter().find(|j| j.id == id) {
                            clean_title(&j.display_name).title
                        } else {
                            String::new()
                        };
                        let query = if self.seed_expansion.found_count == 0 || target >= 30 {
                            let cleaned = clean_title(&raw_query);
                            if let Some(ref art) = cleaned.artist {
                                format!("{} {}", art, cleaned.title).trim().to_string()
                            } else {
                                cleaned.title
                            }
                        } else {
                            raw_query
                        };
                        self.status_message = format!(
                            "Expanding Soulseek search target to {} seeds ({}s) for '{}'...",
                            target, duration, query
                        );
                        self.rehunt_soulseek(id, query);
                    } else {
                        self.status_message =
                            format!("Expanded seed target to {} ({}s).", target, duration);
                    }
                }
                KeyCode::Char('u') | KeyCode::Char('U') | KeyCode::Enter => {
                    if !self.seed_expansion.candidates.is_empty() {
                        self.stop_deep_swarm_search();
                        self.picker.show_swarm_dropdown = false;
                        self.seed_expansion.is_open = false;
                        self.picker.candidates =
                            std::mem::take(&mut self.seed_expansion.candidates);
                        self.picker.all_peer_files =
                            std::mem::take(&mut self.seed_expansion.all_files);
                        self.picker.selected_idx = 0;
                        self.picker.list_state.select(Some(0));
                        self.picker.pending_job_id = self.seed_expansion.job_id;
                        if let Some(pid) = self.picker.pending_job_id {
                            if let Some(j) = self.queue.jobs.iter().find(|j| j.id == pid) {
                                let cleaned = clean_title(&j.display_name);
                                self.picker.target_artist = cleaned.artist.unwrap_or_default();
                                self.picker.target_title = cleaned.title;
                            }
                        }
                        self.picker.is_open = true;
                        self.status_message = format!(
                            "Opened lossless selector with {} discovered seed(s).",
                            self.picker.candidates.len()
                        );
                    }
                }
                KeyCode::Char('a') | KeyCode::Char('A') | KeyCode::Esc => {
                    self.seed_expansion.is_open = false;
                    if let Some(id) = self.seed_expansion.job_id {
                        if let Some(j) = self.queue.jobs.iter_mut().find(|j| j.id == id) {
                            j.phase =
                                JobPhase::Failed("Soulseek search aborted by user.".to_string());
                        }
                    }
                    self.seed_expansion.candidates.clear();
                    self.seed_expansion.all_files.clear();
                    self.seed_expansion.job_id = None;
                    self.status_message =
                        "[SEARCH CANCELLED: Seed expansion aborted by user.]".to_string();
                }
                _ => {}
            }
            return;
        }

        if self.show_query_override_modal {
            match code {
                KeyCode::Enter => {
                    let query = self.query_override_input.trim().to_string();
                    if !query.is_empty() {
                        if let Some(id) = self.query_override_job_id {
                            self.rehunt_soulseek(id, query);
                        }
                    }
                    self.show_query_override_modal = false;
                }
                KeyCode::Esc => {
                    self.show_query_override_modal = false;
                    if let Some(id) = self.query_override_job_id {
                        if let Some(j) = self.queue.jobs.iter_mut().find(|j| j.id == id) {
                            j.phase = JobPhase::Failed(
                                "No lossless seeds found. Web fallback disabled.".into(),
                            );
                        }
                    }
                    self.status_message = "Cancelled Soulseek search query override.".to_string();
                }
                KeyCode::Backspace => {
                    self.query_override_input.pop();
                }
                KeyCode::Char(c) => {
                    self.query_override_input.push(c);
                }
                _ => {}
            }
            return;
        }

        if self.picker.is_open {
            if self.picker.show_swarm_dropdown {
                let presets = SwarmDepthPreset::all();
                let cur_idx = presets
                    .iter()
                    .position(|p| p.count() == self.picker.deep_search_swarm_count)
                    .unwrap_or(2);
                match code {
                    KeyCode::Esc => {
                        self.picker.show_swarm_dropdown = false;
                    }
                    KeyCode::Up | KeyCode::Char('k') => {
                        let prev = if cur_idx == 0 {
                            presets.len() - 1
                        } else {
                            cur_idx - 1
                        };
                        self.picker.deep_search_swarm_count = presets[prev].count();
                    }
                    KeyCode::Down | KeyCode::Char('j') => {
                        let next = (cur_idx + 1) % presets.len();
                        self.picker.deep_search_swarm_count = presets[next].count();
                    }
                    KeyCode::Enter | KeyCode::Char(' ') => {
                        self.picker.show_swarm_dropdown = false;
                        self.status_message = format!(
                            "Swarm depth set to {} — click [ + Search More ] to scan deeper.",
                            SwarmDepthPreset::from_count(self.picker.deep_search_swarm_count)
                                .short_label()
                        );
                    }
                    _ => {}
                }
                return;
            }
            if self.picker.show_manual_entry_modal {
                match code {
                    KeyCode::Esc => {
                        self.picker.show_manual_entry_modal = false;
                        self.status_message = "Closed Manual Entry modal.".to_string();
                    }
                    KeyCode::Tab | KeyCode::Down => {
                        self.picker.manual_entry_focused_field =
                            (self.picker.manual_entry_focused_field + 1) % 3;
                    }
                    KeyCode::BackTab | KeyCode::Up => {
                        self.picker.manual_entry_focused_field =
                            (self.picker.manual_entry_focused_field + 2) % 3;
                    }
                    KeyCode::Backspace => match self.picker.manual_entry_focused_field {
                        0 => {
                            self.picker.manual_entry_artist.pop();
                        }
                        1 => {
                            self.picker.manual_entry_album.pop();
                        }
                        2 => {
                            self.picker.manual_entry_track.pop();
                        }
                        _ => {}
                    },
                    KeyCode::Char(c) => match self.picker.manual_entry_focused_field {
                        0 => self.picker.manual_entry_artist.push(c),
                        1 => self.picker.manual_entry_album.push(c),
                        2 => self.picker.manual_entry_track.push(c),
                        _ => {}
                    },
                    KeyCode::F(1) => {
                        // Filter current in-memory candidates with entered tokens
                        let mut tokens = Vec::new();
                        if !self.picker.manual_entry_artist.trim().is_empty() {
                            tokens.push(self.picker.manual_entry_artist.trim().to_string());
                        }
                        if !self.picker.manual_entry_album.trim().is_empty() {
                            tokens.push(self.picker.manual_entry_album.trim().to_string());
                        }
                        if !self.picker.manual_entry_track.trim().is_empty() {
                            tokens.push(self.picker.manual_entry_track.trim().to_string());
                        }
                        self.picker.filter_text = tokens.join(" ");
                        self.picker.is_filtering = !self.picker.filter_text.is_empty();
                        self.picker.selected_idx = 0;
                        self.picker.list_state.select(Some(0));
                        self.picker.show_manual_entry_modal = false;
                        self.status_message =
                            format!("Filtered current results by '{}'", self.picker.filter_text);
                    }
                    KeyCode::Enter => {
                        // Re-hunt Soulseek swarm with constructed query
                        let mut tokens = Vec::new();
                        if !self.picker.manual_entry_artist.trim().is_empty() {
                            tokens.push(self.picker.manual_entry_artist.trim().to_string());
                        }
                        if !self.picker.manual_entry_album.trim().is_empty() {
                            tokens.push(self.picker.manual_entry_album.trim().to_string());
                        }
                        if !self.picker.manual_entry_track.trim().is_empty() {
                            tokens.push(self.picker.manual_entry_track.trim().to_string());
                        }
                        let query = tokens.join(" ");
                        if !query.is_empty() {
                            self.stop_deep_swarm_search();
                            self.picker.show_swarm_dropdown = false;
                            self.picker.show_manual_entry_modal = false;
                            self.picker.is_open = false;
                            if let Some(id) = self.picker.pending_job_id {
                                self.rehunt_soulseek(id, query);
                            }
                        }
                    }
                    _ => {}
                }
                return;
            }

            if self.picker.is_filtering {
                match code {
                    KeyCode::Esc => {
                        if !self.picker.filter_text.is_empty() {
                            self.picker.filter_text.clear();
                            self.picker.selected_idx = 0;
                            self.picker.list_state.select(Some(0));
                        } else {
                            self.picker.is_filtering = false;
                        }
                    }
                    KeyCode::Backspace => {
                        self.picker.filter_text.pop();
                        self.picker.selected_idx = 0;
                        self.picker.list_state.select(Some(0));
                    }
                    KeyCode::Char(c) => {
                        self.picker.filter_text.push(c);
                        self.picker.selected_idx = 0;
                        self.picker.list_state.select(Some(0));
                    }
                    KeyCode::Up => {
                        if self.picker.selected_idx > 0 {
                            self.picker.selected_idx -= 1;
                            self.picker
                                .list_state
                                .select(Some(self.picker.selected_idx));
                        }
                    }
                    KeyCode::Down => {
                        let count = self.filtered_lossless_indices().len();
                        if self.picker.selected_idx + 1 < count {
                            self.picker.selected_idx += 1;
                            self.picker
                                .list_state
                                .select(Some(self.picker.selected_idx));
                        }
                    }
                    KeyCode::PageUp => {
                        self.picker.selected_idx = self.picker.selected_idx.saturating_sub(15);
                        self.picker
                            .list_state
                            .select(Some(self.picker.selected_idx));
                    }
                    KeyCode::PageDown => {
                        let count = self.filtered_lossless_indices().len();
                        if count > 0 {
                            self.picker.selected_idx =
                                (self.picker.selected_idx + 15).min(count - 1);
                            self.picker
                                .list_state
                                .select(Some(self.picker.selected_idx));
                        }
                    }
                    KeyCode::Home => {
                        self.picker.selected_idx = 0;
                        self.picker.list_state.select(Some(0));
                    }
                    KeyCode::End => {
                        let count = self.filtered_lossless_indices().len();
                        if count > 0 {
                            self.picker.selected_idx = count.saturating_sub(1);
                            self.picker
                                .list_state
                                .select(Some(self.picker.selected_idx));
                        }
                    }
                    KeyCode::Tab => {
                        self.picker.download_entire_album = !self.picker.download_entire_album;
                        self.picker.selected_idx = 0;
                        self.picker.list_state.select(Some(0));
                    }
                    KeyCode::Enter => {
                        self.confirm_lossless_selection();
                    }
                    _ => {}
                }
                return;
            }

            let count = self.filtered_lossless_indices().len();
            match code {
                KeyCode::Up | KeyCode::Char('k') => {
                    self.picker.bypass_fake_warning = false;
                    if self.picker.selected_idx > 0 {
                        self.picker.selected_idx -= 1;
                        self.picker
                            .list_state
                            .select(Some(self.picker.selected_idx));
                    }
                }
                KeyCode::Down | KeyCode::Char('j') => {
                    self.picker.bypass_fake_warning = false;
                    if self.picker.selected_idx + 1 < count {
                        self.picker.selected_idx += 1;
                        self.picker
                            .list_state
                            .select(Some(self.picker.selected_idx));
                    }
                }
                KeyCode::PageUp => {
                    self.picker.bypass_fake_warning = false;
                    self.picker.selected_idx = self.picker.selected_idx.saturating_sub(15);
                    self.picker
                        .list_state
                        .select(Some(self.picker.selected_idx));
                }
                KeyCode::PageDown => {
                    self.picker.bypass_fake_warning = false;
                    if count > 0 {
                        self.picker.selected_idx = (self.picker.selected_idx + 15).min(count - 1);
                        self.picker
                            .list_state
                            .select(Some(self.picker.selected_idx));
                    }
                }
                KeyCode::Home => {
                    self.picker.bypass_fake_warning = false;
                    self.picker.selected_idx = 0;
                    self.picker.list_state.select(Some(0));
                }
                KeyCode::End => {
                    self.picker.bypass_fake_warning = false;
                    if count > 0 {
                        self.picker.selected_idx = count.saturating_sub(1);
                        self.picker
                            .list_state
                            .select(Some(self.picker.selected_idx));
                    }
                }
                KeyCode::Char('/') => {
                    self.picker.is_filtering = true;
                }
                KeyCode::F(2) | KeyCode::Char('e') | KeyCode::Char('E') => {
                    self.picker.show_manual_entry_modal = true;
                    self.picker.manual_entry_focused_field = 0;
                }
                KeyCode::Tab | KeyCode::Char(' ') => {
                    self.picker.download_entire_album = !self.picker.download_entire_album;
                    self.picker.selected_idx = 0;
                    self.picker.list_state.select(Some(0));
                    self.picker.bypass_fake_warning = false;
                }
                KeyCode::Char('s') | KeyCode::Char('S') => {
                    self.picker.album_sort_mode = self.picker.album_sort_mode.next();
                    self.picker.selected_idx = 0;
                    self.picker.list_state.select(Some(0));
                    self.picker.bypass_fake_warning = false;
                    self.status_message = format!(
                        "Switched sort mode to: {}",
                        self.picker.album_sort_mode.label()
                    );
                }
                KeyCode::Char('v') | KeyCode::Char('V') => {
                    self.probe_selected_candidate_authenticity();
                }
                KeyCode::Char('t') | KeyCode::Char('T') => {
                    self.trigger_direct_cdn_ingest();
                }
                KeyCode::Char('m') | KeyCode::Char('M') => {
                    if self.picker.deep_search_running {
                        self.stop_deep_swarm_search();
                    } else {
                        self.start_deep_swarm_search();
                    }
                }
                KeyCode::Char('d') | KeyCode::Char('D') => {
                    self.picker.show_swarm_dropdown = !self.picker.show_swarm_dropdown;
                }
                KeyCode::Enter => {
                    self.stop_deep_swarm_search();
                    self.confirm_lossless_selection();
                }
                KeyCode::Esc => {
                    self.picker.bypass_fake_warning = false;
                    if !self.picker.filter_text.is_empty() {
                        self.picker.filter_text.clear();
                        self.picker.selected_idx = 0;
                        self.picker.list_state.select(Some(0));
                    } else {
                        self.stop_deep_swarm_search();
                        self.picker.show_swarm_dropdown = false;
                        self.picker.is_open = false;
                        self.status_message = "Cancelled lossless version selection.".to_string();
                    }
                }
                _ => {}
            }
            return;
        }

        // When not actively editing URL text, numbers 1-5 switch workspace sub-tabs, 'S' opens Search & Download, and 'F5'/'W' reconnects Soulseek
        if !self.is_editing_url {
            match code {
                KeyCode::F(5) | KeyCode::Char('w') | KeyCode::Char('W') => {
                    self.trigger_soulseek_reconnect();
                    return;
                }
                KeyCode::Char('s') | KeyCode::Char('S')
                    if self.active_tab == DownloaderTab::Queue =>
                {
                    self.open_search_modal();
                    return;
                }
                KeyCode::Char('1') | KeyCode::F(1) => {
                    self.active_tab = DownloaderTab::Queue;
                    self.status_message = "View: Queue".to_string();
                    return;
                }
                KeyCode::Char('2') | KeyCode::F(2) => {
                    self.active_tab = DownloaderTab::Library;
                    if self.library.root_dir.is_none() {
                        self.library.scan_directory(&Self::downloads_directory());
                    }
                    self.status_message = "View: Downloaded Library".to_string();
                    return;
                }
                KeyCode::Char('3') | KeyCode::F(3) => {
                    self.active_tab = DownloaderTab::Eq;
                    self.status_message =
                        "View: EQ Lab (Press [Space] to audition, [X] to export)".to_string();
                    return;
                }
                KeyCode::Char('4') | KeyCode::F(4) => {
                    self.active_tab = DownloaderTab::Editor;
                    self.status_message = "View: Audio Editor".to_string();
                    return;
                }
                KeyCode::Char('5') => {
                    self.active_tab = DownloaderTab::Visuals;
                    if !self.player.has_loaded_audio() {
                        self.load_selected_track_into_player();
                    }
                    return;
                }
                _ => {}
            }
        }

        match self.active_tab {
            DownloaderTab::Queue => self.handle_queue_key(code),
            DownloaderTab::Library => self.handle_library_key(code),
            DownloaderTab::Eq => self.handle_eq_key(code),
            DownloaderTab::Editor => self.handle_editor_key(code),
            DownloaderTab::Visuals => self.handle_visuals_key(code),
        }
    }

    /// Paste a URL or search text into the unified Search & Download modal or active modal.
    pub fn paste(&mut self, text: &str) {
        let clean = text.trim();
        if clean.is_empty() {
            return;
        }
        if self.adv_search.is_open {
            match self.adv_search.focused_field {
                0 => self.input_text.push_str(clean),
                1 => self.adv_search.artist.push_str(clean),
                2 => self.adv_search.track.push_str(clean),
                3 => self.adv_search.album.push_str(clean),
                _ => {
                    self.adv_search.focused_field = 0;
                    self.input_text.push_str(clean);
                }
            }
            return;
        }
        if self.export_modal.is_open {
            if self.export_modal.focused_field == 0 && !self.export_modal.is_exporting {
                self.export_modal.filename.push_str(clean);
            }
            return;
        }
        if self.library.is_filtering {
            self.library.filter_text.push_str(clean);
            self.library.clamp_selection();
            return;
        }
        if self.show_query_override_modal {
            self.query_override_input.push_str(clean);
            return;
        }
        // Automatically open the unified Search & Download modal pre-filled with the pasted link
        self.open_search_modal_with_text(clean);
    }

    fn handle_queue_key(&mut self, code: KeyCode) {
        if self.is_editing_url {
            match code {
                KeyCode::Esc => {
                    self.is_editing_url = false;
                }
                KeyCode::Enter => {
                    self.is_editing_url = false;
                    self.submit_current();
                }
                KeyCode::Backspace => {
                    self.input_text.pop();
                }
                KeyCode::Char(c) => {
                    self.input_text.push(c);
                }
                _ => {}
            }
            return;
        }

        // Clean queue navigation (all search & conversion controls live in the Search & Download modal)
        match code {
            KeyCode::Char('d') | KeyCode::Char('D') | KeyCode::Delete | KeyCode::Backspace => {
                self.delete_selected_job();
            }
            KeyCode::Enter => {
                if let Some(job) = self.queue.jobs.get(self.queue.selected_idx) {
                    match &job.phase {
                        JobPhase::AwaitingSelection(_, _) => {
                            self.open_picker_for_job(self.queue.selected_idx);
                        }
                        JobPhase::Completed => {
                            self.active_tab = DownloaderTab::Visuals;
                            self.load_selected_track_into_player();
                        }
                        _ => {
                            self.open_search_modal();
                        }
                    }
                } else {
                    self.open_search_modal();
                }
            }
            KeyCode::Char('l') | KeyCode::Char('L') => {
                self.download_lyrics = !self.download_lyrics;
                self.status_message = format!(
                    "Save Lyrics: {}",
                    if self.download_lyrics { "ON" } else { "OFF" }
                );
            }
            KeyCode::Up | KeyCode::Char('k') => {
                self.scroll_queue(-1);
            }
            KeyCode::Down | KeyCode::Char('j') => {
                self.scroll_queue(1);
            }
            KeyCode::Char('e') | KeyCode::Char('E') => {
                self.trigger_enhancement();
            }
            KeyCode::Tab => {
                self.active_tab = self.active_tab.next();
            }
            KeyCode::BackTab => {
                self.active_tab = self.active_tab.prev();
            }
            _ => {}
        }
    }

    fn handle_eq_key(&mut self, code: KeyCode) {
        match code {
            KeyCode::Left => {
                self.eq.selected_band = self.eq.selected_band.saturating_sub(1);
            }
            KeyCode::Right => {
                self.eq.selected_band = (self.eq.selected_band + 1).min(9);
            }
            KeyCode::Up => {
                let current = self.eq.band_gains[self.eq.selected_band];
                self.eq.band_gains[self.eq.selected_band] = (current + 0.5).min(12.0);
            }
            KeyCode::Down => {
                let current = self.eq.band_gains[self.eq.selected_band];
                self.eq.band_gains[self.eq.selected_band] = (current - 0.5).max(-12.0);
            }
            KeyCode::Char('0') => {
                self.eq.band_gains[self.eq.selected_band] = 0.0;
            }
            KeyCode::Char('r') | KeyCode::Char('R') => {
                self.eq.band_gains = [0.0; 10];
                self.status_message = "10-Band EQ reset to flat response (0.0 dB).".to_string();
            }
            KeyCode::Char('h') | KeyCode::Char('H') => {
                self.eq.hpf_30hz = !self.eq.hpf_30hz;
                self.status_message = format!(
                    "30Hz High-Pass Filter: {}",
                    if self.eq.hpf_30hz {
                        "ENABLED"
                    } else {
                        "DISABLED"
                    }
                );
            }
            KeyCode::Char('a') | KeyCode::Char('A') => {
                self.eq.air_boost = !self.eq.air_boost;
                self.status_message = format!(
                    "Air Boost (+3dB @ 16kHz): {}",
                    if self.eq.air_boost {
                        "ENABLED"
                    } else {
                        "DISABLED"
                    }
                );
            }
            KeyCode::Char('b') | KeyCode::Char('B') => {
                self.eq.bypass = !self.eq.bypass;
                self.status_message = format!(
                    "10-Band EQ Bypass: {}",
                    if self.eq.bypass {
                        "BYPASSED (Flat)"
                    } else {
                        "ACTIVE"
                    }
                );
            }
            KeyCode::Char('e') | KeyCode::Char('E') | KeyCode::Char('s') | KeyCode::Char('S') => {
                self.trigger_enhancement();
            }
            KeyCode::Char('x') | KeyCode::Char('X') => {
                self.open_export_modal_for_context();
            }
            KeyCode::Char(' ') => {
                let playing = self.player.toggle();
                self.status_message = if playing {
                    "EQ Lab: [PLAYING] Live EQ Audition".to_string()
                } else {
                    "EQ Lab: [PAUSED]".to_string()
                };
            }
            KeyCode::Tab => {
                self.active_tab = self.active_tab.next();
            }
            KeyCode::BackTab => {
                self.active_tab = self.active_tab.prev();
            }
            _ => {}
        }
    }

    fn handle_library_filter_key(&mut self, code: KeyCode) {
        match code {
            KeyCode::Esc => {
                self.library.is_filtering = false;
                self.library.filter_text.clear();
                self.library.clamp_selection();
            }
            KeyCode::Enter => {
                self.library.is_filtering = false;
                self.library.clamp_selection();
            }
            KeyCode::Backspace => {
                self.library.filter_text.pop();
                self.library.clamp_selection();
            }
            KeyCode::Char(c) => {
                self.library.filter_text.push(c);
                self.library.clamp_selection();
            }
            _ => {}
        }
    }

    fn handle_library_key(&mut self, code: KeyCode) {
        match code {
            KeyCode::Up | KeyCode::Char('k') => self.library.scroll(-1),
            KeyCode::Down | KeyCode::Char('j') => self.library.scroll(1),
            KeyCode::Char('/') => {
                self.library.is_filtering = true;
                self.status_message =
                    "Library Filter: type to search, Enter to apply, Esc to clear.".to_string();
            }
            KeyCode::Esc => {
                self.library.cancel_pending_delete();
                if !self.library.filter_text.is_empty() {
                    self.library.filter_text.clear();
                    self.library.clamp_selection();
                }
            }
            KeyCode::Char('r') | KeyCode::Char('R') => {
                self.library.scan_directory(&Self::downloads_directory());
                self.status_message = format!(
                    "Library refreshed: {} albums, {} songs.",
                    self.library.albums.len(),
                    self.library.total_track_count()
                );
            }
            KeyCode::Enter => {
                if let Some(row) = self.library.selected_row_item() {
                    match row {
                        super::library::LibraryRow::AlbumHeader(ai) => {
                            self.library.toggle_expand_album(ai);
                        }
                        _ => {
                            if let Some(path) = self.library.selected_track_path() {
                                self.load_path_into_player(&path, true);
                            }
                        }
                    }
                }
            }
            KeyCode::Char(' ') => {
                let playing = self.player.toggle();
                self.status_message = if playing {
                    "Library: [PLAYING]".to_string()
                } else {
                    "Library: [PAUSED]".to_string()
                };
            }
            KeyCode::Char('p') | KeyCode::Char('P') => {
                if let Some(row) = self.library.selected_row_item() {
                    let path_opt = match row {
                        super::library::LibraryRow::AlbumHeader(ai) => self
                            .library
                            .albums
                            .get(ai)
                            .and_then(|a| a.tracks.first())
                            .map(|t| t.path.clone()),
                        _ => self.library.selected_track_path(),
                    };
                    if let Some(p) = path_opt {
                        self.load_path_into_player(&p, true);
                    }
                }
            }
            KeyCode::Char('e') | KeyCode::Char('E') => {
                if let Some(p) = self.library.selected_track_path() {
                    self.send_path_to_eq_lab(&p);
                } else if let Some(ai) = self.library.selected_album_idx() {
                    if let Some(first) = self
                        .library
                        .albums
                        .get(ai)
                        .and_then(|a| a.tracks.first())
                        .map(|t| t.path.clone())
                    {
                        self.send_path_to_eq_lab(&first);
                    }
                }
            }
            KeyCode::Char('c') | KeyCode::Char('C') => {
                if let Some(p) = self.library.selected_track_path() {
                    self.send_path_to_editor(&p);
                }
            }
            KeyCode::Char('+') | KeyCode::Char('=') => {
                if let Some(p) = self.library.selected_track_path() {
                    self.add_path_to_merge_queue(&p);
                }
            }
            KeyCode::Char('x') | KeyCode::Char('X') => {
                self.open_export_modal_for_context();
            }
            KeyCode::Delete | KeyCode::Backspace | KeyCode::Char('d') | KeyCode::Char('D') => {
                if let Some(p) = self.library.selected_track_path() {
                    match self.library.request_or_confirm_delete(&p) {
                        Ok(Some(msg)) => self.status_message = msg,
                        Ok(None) => {
                            let name = p.file_name().and_then(|s| s.to_str()).unwrap_or("track");
                            self.status_message =
                                format!("Press [Del] again to permanently delete '{}'.", name);
                        }
                        Err(e) => self.status_message = e,
                    }
                }
            }
            KeyCode::Tab => self.active_tab = self.active_tab.next(),
            KeyCode::BackTab => self.active_tab = self.active_tab.prev(),
            _ => {}
        }
    }

    fn handle_editor_key(&mut self, code: KeyCode) {
        match code {
            KeyCode::Char(' ') => {
                if !self.player.has_loaded_audio() && self.editor.has_buffer() {
                    self.sync_editor_to_player(true);
                } else {
                    let playing = self.player.toggle();
                    self.status_message = if playing {
                        "Editor: [PLAYING]".to_string()
                    } else {
                        "Editor: [PAUSED]".to_string()
                    };
                }
            }
            KeyCode::Left => {
                self.player.seek_by(-5.0);
            }
            KeyCode::Right => {
                self.player.seek_by(5.0);
            }
            KeyCode::Char('a') | KeyCode::Char('A') => {
                if self.editor.has_buffer() {
                    let (cur_s, _) = self.player.position();
                    let frame = (cur_s * self.editor.sample_rate).round() as usize;
                    self.editor.set_in_at_frame(frame);
                    if self.editor.loop_preview {
                        if let Some((s, e)) = self.editor.selected_range() {
                            self.player.set_loop_region(true, s, e);
                        }
                    }
                    self.status_message = format!("Set In-Point [A] at {:.2}s.", cur_s);
                }
            }
            KeyCode::Char('b') | KeyCode::Char('B') => {
                if self.editor.has_buffer() {
                    let (cur_s, _) = self.player.position();
                    let frame = (cur_s * self.editor.sample_rate).round() as usize;
                    self.editor.set_out_at_frame(frame);
                    if self.editor.loop_preview {
                        if let Some((s, e)) = self.editor.selected_range() {
                            self.player.set_loop_region(true, s, e);
                        }
                    }
                    self.status_message = format!("Set Out-Point [B] at {:.2}s.", cur_s);
                }
            }
            KeyCode::Char('t') | KeyCode::Char('T') => match self.editor.apply_trim() {
                Ok(msg) => {
                    self.sync_editor_to_player(false);
                    self.status_message = msg;
                }
                Err(e) => self.status_message = e,
            },
            KeyCode::Char('d') | KeyCode::Char('D') => match self.editor.apply_cut() {
                Ok(msg) => {
                    self.sync_editor_to_player(false);
                    self.status_message = msg;
                }
                Err(e) => self.status_message = e,
            },
            KeyCode::Char('l') | KeyCode::Char('L') => {
                if self.editor.has_buffer() {
                    self.editor.loop_preview = !self.editor.loop_preview;
                    if let Some((s, e)) = self.editor.selected_range() {
                        self.player.set_loop_region(self.editor.loop_preview, s, e);
                    }
                    self.status_message = format!(
                        "A-B Loop Preview: {}",
                        if self.editor.loop_preview {
                            "ON"
                        } else {
                            "OFF"
                        }
                    );
                }
            }
            KeyCode::Char('p') | KeyCode::Char('P') => {
                let n = self.editor.cycle_loop_repeats();
                self.status_message = format!("Loop bake repeat count set to {}x.", n);
            }
            KeyCode::Char('o') | KeyCode::Char('O') => match self.editor.apply_loop_bake() {
                Ok(msg) => {
                    self.sync_editor_to_player(false);
                    self.status_message = msg;
                }
                Err(e) => self.status_message = e,
            },
            KeyCode::Char('f') | KeyCode::Char('F') => match self.editor.apply_fades() {
                Ok(msg) => {
                    self.sync_editor_to_player(false);
                    self.status_message = msg;
                }
                Err(e) => self.status_message = e,
            },
            KeyCode::Char('n') | KeyCode::Char('N') => match self.editor.apply_normalize() {
                Ok(msg) => {
                    self.sync_editor_to_player(false);
                    self.status_message = msg;
                }
                Err(e) => self.status_message = e,
            },
            KeyCode::Char('u') | KeyCode::Char('U') => {
                if self.editor.undo() {
                    self.sync_editor_to_player(false);
                    self.status_message = "Editor: Undid last edit.".to_string();
                } else {
                    self.status_message = "Editor: Nothing to undo.".to_string();
                }
            }
            KeyCode::Char('y') | KeyCode::Char('Y') => {
                if self.editor.redo() {
                    self.sync_editor_to_player(false);
                    self.status_message = "Editor: Redid edit.".to_string();
                } else {
                    self.status_message = "Editor: Nothing to redo.".to_string();
                }
            }
            KeyCode::Char('+') | KeyCode::Char('=') => self.editor.zoom_in(),
            KeyCode::Char('-') | KeyCode::Char('_') => self.editor.zoom_out(),
            KeyCode::Char('<') | KeyCode::Char(',') => self.editor.pan(-0.25),
            KeyCode::Char('>') | KeyCode::Char('.') => self.editor.pan(0.25),
            KeyCode::Char('v') => {
                let style = self.editor.next_timeline_style();
                self.status_message = format!(
                    "Timeline style ({}/{}): {}",
                    style.index() + 1,
                    super::editor::TimelineVisualStyle::count(),
                    style.label()
                );
            }
            KeyCode::Char('V') => {
                let style = self.editor.prev_timeline_style();
                self.status_message = format!(
                    "Timeline style ({}/{}): {}",
                    style.index() + 1,
                    super::editor::TimelineVisualStyle::count(),
                    style.label()
                );
            }
            KeyCode::Char('g') | KeyCode::Char('G') => {
                self.editor.cycle_merge_transition();
                self.status_message =
                    format!("Merge transition: {}", self.editor.merge_transition.label());
            }
            KeyCode::Char('m') | KeyCode::Char('M') => self.bake_merge_queue(),
            KeyCode::Up | KeyCode::Char('k') => {
                if !self.editor.merge_queue.is_empty() {
                    self.editor.merge_selected_idx =
                        self.editor.merge_selected_idx.saturating_sub(1);
                }
            }
            KeyCode::Down | KeyCode::Char('j') => {
                if !self.editor.merge_queue.is_empty() {
                    self.editor.merge_selected_idx =
                        (self.editor.merge_selected_idx + 1).min(self.editor.merge_queue.len() - 1);
                }
            }
            KeyCode::Delete | KeyCode::Backspace => {
                if let Some(removed) = self.editor.remove_selected_merge_entry() {
                    self.status_message = format!("Removed '{}' from Merge Queue.", removed.title);
                }
            }
            KeyCode::Char('x') | KeyCode::Char('X') => {
                self.open_export_modal_for_context();
            }
            KeyCode::Tab => self.active_tab = self.active_tab.next(),
            KeyCode::BackTab => self.active_tab = self.active_tab.prev(),
            _ => {}
        }
    }

    fn handle_export_modal_key(&mut self, code: KeyCode) {
        if self.export_modal.is_exporting {
            if matches!(code, KeyCode::Esc) {
                self.export_modal.close();
            }
            return;
        }
        let is_batch = matches!(
            self.export_modal.source,
            Some(super::editor::ExportSource::AlbumBatch(_))
        );
        match code {
            KeyCode::Esc => {
                self.export_modal.close();
                self.status_message = "Export cancelled.".to_string();
            }
            KeyCode::Tab | KeyCode::Down => {
                let mut next = (self.export_modal.focused_field + 1) % 8;
                if is_batch && next == 0 {
                    next = 1;
                }
                self.export_modal.focused_field = next;
            }
            KeyCode::BackTab | KeyCode::Up => {
                let mut prev = (self.export_modal.focused_field + 7) % 8;
                if is_batch && prev == 0 {
                    prev = 7;
                }
                self.export_modal.focused_field = prev;
            }
            KeyCode::Left => match self.export_modal.focused_field {
                1 => self.export_modal.save_to_exports_dir = !self.export_modal.save_to_exports_dir,
                2 => self.export_modal.format = self.export_modal.format.prev(),
                _ => {}
            },
            KeyCode::Right => match self.export_modal.focused_field {
                1 => self.export_modal.save_to_exports_dir = !self.export_modal.save_to_exports_dir,
                2 => self.export_modal.format = self.export_modal.format.next(),
                _ => {}
            },
            KeyCode::Char(' ') => match self.export_modal.focused_field {
                0 => self.export_modal.filename.push(' '),
                1 => self.export_modal.save_to_exports_dir = !self.export_modal.save_to_exports_dir,
                2 => self.export_modal.format = self.export_modal.format.next(),
                3 => self.export_modal.apply_eq = !self.export_modal.apply_eq,
                4 => self.export_modal.apply_restoration = !self.export_modal.apply_restoration,
                5 => self.export_modal.apply_limiter = !self.export_modal.apply_limiter,
                6 => self.export_modal.preserve_tags = !self.export_modal.preserve_tags,
                7 => self.start_export(),
                _ => {}
            },
            KeyCode::Backspace if self.export_modal.focused_field == 0 => {
                self.export_modal.filename.pop();
            }
            KeyCode::Char(c) if self.export_modal.focused_field == 0 => {
                self.export_modal.filename.push(c);
            }
            KeyCode::Enter => {
                self.start_export();
            }
            _ => {}
        }
    }

    fn handle_visuals_key(&mut self, code: KeyCode) {
        match code {
            KeyCode::Char(' ') => {
                let playing = self.player.toggle();
                if playing {
                    self.status_message = "Audio Player: [PLAYING]".to_string();
                } else {
                    self.status_message = "Audio Player: [PAUSED]".to_string();
                }
            }
            KeyCode::Left => {
                self.player.seek_by(-5.0);
                let (cur, total) = self.player.position();
                self.status_message =
                    format!("Audio Player: Seek -5s [{:.0}s / {:.0}s]", cur, total);
            }
            KeyCode::Right => {
                self.player.seek_by(5.0);
                let (cur, total) = self.player.position();
                self.status_message =
                    format!("Audio Player: Seek +5s [{:.0}s / {:.0}s]", cur, total);
            }
            KeyCode::Char('r') | KeyCode::Char('R') => {
                self.player.restart();
                self.status_message = "Audio Player: Restarted from beginning (0:00).".to_string();
            }
            KeyCode::Up | KeyCode::Char('+') | KeyCode::Char('=') => {
                let new_vol = self.player.adjust_volume_pct(5);
                self.status_message = format!("Audio Player: Volume {}%", new_vol);
            }
            KeyCode::Down | KeyCode::Char('-') | KeyCode::Char('_') => {
                let new_vol = self.player.adjust_volume_pct(-5);
                self.status_message = format!("Audio Player: Volume {}%", new_vol);
            }
            KeyCode::Char('m') | KeyCode::Char('M') => {
                let curr = self.player.volume_pct();
                let new_vol = if curr > 0 {
                    self.player.set_volume_pct(0);
                    0
                } else {
                    self.player.set_volume_pct(100);
                    100
                };
                if new_vol == 0 {
                    self.status_message = "Audio Player: Volume [MUTED] (0%)".to_string();
                } else {
                    self.status_message = "Audio Player: Volume [UNMUTED] (100%)".to_string();
                }
            }
            KeyCode::Char('x') | KeyCode::Char('X') => {
                self.open_export_modal_for_context();
            }
            KeyCode::Char('s') | KeyCode::Char('S') | KeyCode::Char('e') | KeyCode::Char('E') => {
                self.trigger_enhancement();
            }
            KeyCode::Tab => {
                self.active_tab = self.active_tab.next();
            }
            KeyCode::BackTab => {
                self.active_tab = self.active_tab.prev();
            }
            _ => {}
        }
    }
}
