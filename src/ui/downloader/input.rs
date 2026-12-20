//! Keyboard and clipboard paste input handling for Downloader tabs and modals.

use crossterm::event::KeyCode;

use crate::harvest::title_cleaner::clean_title;

use super::state::DownloaderState;
use super::types::{DownloaderTab, JobPhase, SwarmDepthPreset};

impl DownloaderState {
    pub fn handle_key(&mut self, code: KeyCode) {
        if self.show_advanced_search_modal {
            match code {
                KeyCode::Esc => {
                    self.show_advanced_search_modal = false;
                    self.status_message = "Closed Search & Download.".to_string();
                }
                KeyCode::Tab | KeyCode::Down => {
                    self.adv_search_focused_field = (self.adv_search_focused_field + 1) % 6;
                }
                KeyCode::BackTab | KeyCode::Up => {
                    self.adv_search_focused_field = (self.adv_search_focused_field + 5) % 6;
                }
                KeyCode::Left | KeyCode::Char('h') if self.adv_search_focused_field == 4 => {
                    self.adv_search_target_engine = self.adv_search_target_engine.prev();
                }
                KeyCode::Right | KeyCode::Char('l') if self.adv_search_focused_field == 4 => {
                    self.adv_search_target_engine = self.adv_search_target_engine.next();
                }
                KeyCode::Left | KeyCode::Char('h') if self.adv_search_focused_field == 5 => {
                    self.selected_quality = self.selected_quality.prev();
                }
                KeyCode::Right | KeyCode::Char('l') if self.adv_search_focused_field == 5 => {
                    self.selected_quality = self.selected_quality.next();
                }
                KeyCode::Char(' ') if self.adv_search_focused_field == 5 => {
                    self.download_lyrics = !self.download_lyrics;
                }
                KeyCode::Char(' ') if self.adv_search_focused_field == 4 => {
                    self.adv_search_target_engine = self.adv_search_target_engine.next();
                }
                KeyCode::Backspace => {
                    match self.adv_search_focused_field {
                        0 => { self.input_text.pop(); }
                        1 => { self.adv_search_artist.pop(); }
                        2 => { self.adv_search_track.pop(); }
                        3 => { self.adv_search_album.pop(); }
                        _ => {}
                    }
                }
                KeyCode::Char(c) if self.adv_search_focused_field < 4 => {
                    match self.adv_search_focused_field {
                        0 => self.input_text.push(c),
                        1 => self.adv_search_artist.push(c),
                        2 => self.adv_search_track.push(c),
                        3 => self.adv_search_album.push(c),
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

        if self.show_seed_expansion_modal {
            if self.seed_expansion_editing_time {
                match code {
                    KeyCode::Char(c) if c.is_ascii_digit() => {
                        if self.seed_expansion_time_input.len() < 3 {
                            self.seed_expansion_time_input.push(c);
                        }
                    }
                    KeyCode::Backspace => {
                        self.seed_expansion_time_input.pop();
                    }
                    KeyCode::Enter | KeyCode::Char('t') | KeyCode::Char('T') => {
                        if let Ok(val) = self.seed_expansion_time_input.trim().parse::<u64>() {
                            self.seed_expansion_duration_secs = val.clamp(5, 300);
                        }
                        self.seed_expansion_editing_time = false;
                    }
                    KeyCode::Esc => {
                        self.seed_expansion_editing_time = false;
                    }
                    _ => {}
                }
                return;
            }

            match code {
                KeyCode::Left | KeyCode::Down | KeyCode::Char('[') => {
                    self.seed_expansion_duration_secs = self.seed_expansion_duration_secs.saturating_sub(5).max(10);
                    self.seed_expansion_time_input = self.seed_expansion_duration_secs.to_string();
                }
                KeyCode::Right | KeyCode::Up | KeyCode::Char(']') => {
                    self.seed_expansion_duration_secs = (self.seed_expansion_duration_secs + 5).min(300);
                    self.seed_expansion_time_input = self.seed_expansion_duration_secs.to_string();
                }
                KeyCode::Char('t') | KeyCode::Char('T') => {
                    self.seed_expansion_editing_time = true;
                    self.seed_expansion_time_input = self.seed_expansion_duration_secs.to_string();
                }
                KeyCode::Char('p') | KeyCode::Char('P') => {
                    self.target_seeds += 10;
                    self.search_duration_secs = self.seed_expansion_duration_secs;
                    self.show_seed_expansion_modal = false;
                    let target = self.target_seeds;
                    let duration = self.search_duration_secs;
                    if let Some(id) = self.seed_expansion_job_id {
                        let raw_query = if !self.seed_expansion_query.is_empty() {
                            self.seed_expansion_query.clone()
                        } else if let Some(j) = self.jobs.iter().find(|j| j.id == id) {
                            clean_title(&j.display_name).title
                        } else {
                            String::new()
                        };
                        let query = if self.seed_expansion_found_count == 0 || target >= 30 {
                            let cleaned = clean_title(&raw_query);
                            if let Some(ref art) = cleaned.artist {
                                format!("{} {}", art, cleaned.title).trim().to_string()
                            } else {
                                cleaned.title
                            }
                        } else {
                            raw_query
                        };
                        self.status_message = format!("Expanding Soulseek search target to {} seeds ({}s) for '{}'...", target, duration, query);
                        self.rehunt_soulseek(id, query);
                    } else {
                        self.status_message = format!("Expanded seed target to {} ({}s).", target, duration);
                    }
                }
                KeyCode::Char('u') | KeyCode::Char('U') | KeyCode::Enter => {
                    if !self.seed_expansion_candidates.is_empty() {
                        self.stop_deep_swarm_search();
                        self.show_swarm_dropdown = false;
                        self.show_seed_expansion_modal = false;
                        self.lossless_candidates = std::mem::take(&mut self.seed_expansion_candidates);
                        self.all_peer_files = std::mem::take(&mut self.seed_expansion_all_files);
                        self.selected_lossless_idx = 0;
                        self.lossless_list_state.select(Some(0));
                        self.pending_job_id = self.seed_expansion_job_id;
                        if let Some(pid) = self.pending_job_id {
                            if let Some(j) = self.jobs.iter().find(|j| j.id == pid) {
                                let cleaned = clean_title(&j.display_name);
                                self.target_search_artist = cleaned.artist.unwrap_or_default();
                                self.target_search_title = cleaned.title;
                            }
                        }
                        self.show_lossless_selector = true;
                        self.status_message = format!(
                            "Opened lossless selector with {} discovered seed(s).",
                            self.lossless_candidates.len()
                        );
                    }
                }
                KeyCode::Char('a') | KeyCode::Char('A') | KeyCode::Esc => {
                    self.show_seed_expansion_modal = false;
                    if let Some(id) = self.seed_expansion_job_id {
                        if let Some(j) = self.jobs.iter_mut().find(|j| j.id == id) {
                            j.phase = JobPhase::Failed("Soulseek search aborted by user.".to_string());
                        }
                    }
                    self.seed_expansion_candidates.clear();
                    self.seed_expansion_all_files.clear();
                    self.seed_expansion_job_id = None;
                    self.status_message = "[SEARCH CANCELLED: Seed expansion aborted by user.]".to_string();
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
                        if let Some(j) = self.jobs.iter_mut().find(|j| j.id == id) {
                            j.phase = JobPhase::Failed("No lossless seeds found. Web fallback disabled.".into());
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

        if self.show_lossless_selector {
            if self.show_swarm_dropdown {
                let presets = SwarmDepthPreset::all();
                let cur_idx = presets
                    .iter()
                    .position(|p| p.count() == self.deep_search_swarm_count)
                    .unwrap_or(2);
                match code {
                    KeyCode::Esc => {
                        self.show_swarm_dropdown = false;
                    }
                    KeyCode::Up | KeyCode::Char('k') => {
                        let prev = if cur_idx == 0 { presets.len() - 1 } else { cur_idx - 1 };
                        self.deep_search_swarm_count = presets[prev].count();
                    }
                    KeyCode::Down | KeyCode::Char('j') => {
                        let next = (cur_idx + 1) % presets.len();
                        self.deep_search_swarm_count = presets[next].count();
                    }
                    KeyCode::Enter | KeyCode::Char(' ') => {
                        self.show_swarm_dropdown = false;
                        self.status_message = format!(
                            "Swarm depth set to {} — click [ + Search More ] to scan deeper.",
                            SwarmDepthPreset::from_count(self.deep_search_swarm_count).short_label()
                        );
                    }
                    _ => {}
                }
                return;
            }
            if self.show_manual_entry_modal {
                match code {
                    KeyCode::Esc => {
                        self.show_manual_entry_modal = false;
                        self.status_message = "Closed Manual Entry modal.".to_string();
                    }
                    KeyCode::Tab | KeyCode::Down => {
                        self.manual_entry_focused_field = (self.manual_entry_focused_field + 1) % 3;
                    }
                    KeyCode::BackTab | KeyCode::Up => {
                        self.manual_entry_focused_field = (self.manual_entry_focused_field + 2) % 3;
                    }
                    KeyCode::Backspace => {
                        match self.manual_entry_focused_field {
                            0 => {
                                self.manual_entry_artist.pop();
                            }
                            1 => {
                                self.manual_entry_album.pop();
                            }
                            2 => {
                                self.manual_entry_track.pop();
                            }
                            _ => {}
                        }
                    }
                    KeyCode::Char(c) => {
                        match self.manual_entry_focused_field {
                            0 => self.manual_entry_artist.push(c),
                            1 => self.manual_entry_album.push(c),
                            2 => self.manual_entry_track.push(c),
                            _ => {}
                        }
                    }
                    KeyCode::F(1) => {
                        // Filter current in-memory candidates with entered tokens
                        let mut tokens = Vec::new();
                        if !self.manual_entry_artist.trim().is_empty() {
                            tokens.push(self.manual_entry_artist.trim().to_string());
                        }
                        if !self.manual_entry_album.trim().is_empty() {
                            tokens.push(self.manual_entry_album.trim().to_string());
                        }
                        if !self.manual_entry_track.trim().is_empty() {
                            tokens.push(self.manual_entry_track.trim().to_string());
                        }
                        self.lossless_filter_text = tokens.join(" ");
                        self.is_filtering_lossless = !self.lossless_filter_text.is_empty();
                        self.selected_lossless_idx = 0;
                        self.lossless_list_state.select(Some(0));
                        self.show_manual_entry_modal = false;
                        self.status_message = format!("Filtered current results by '{}'", self.lossless_filter_text);
                    }
                    KeyCode::Enter => {
                        // Re-hunt Soulseek swarm with constructed query
                        let mut tokens = Vec::new();
                        if !self.manual_entry_artist.trim().is_empty() {
                            tokens.push(self.manual_entry_artist.trim().to_string());
                        }
                        if !self.manual_entry_album.trim().is_empty() {
                            tokens.push(self.manual_entry_album.trim().to_string());
                        }
                        if !self.manual_entry_track.trim().is_empty() {
                            tokens.push(self.manual_entry_track.trim().to_string());
                        }
                        let query = tokens.join(" ");
                        if !query.is_empty() {
                            self.stop_deep_swarm_search();
                            self.show_swarm_dropdown = false;
                            self.show_manual_entry_modal = false;
                            self.show_lossless_selector = false;
                            if let Some(id) = self.pending_job_id {
                                self.rehunt_soulseek(id, query);
                            }
                        }
                    }
                    _ => {}
                }
                return;
            }

            if self.is_filtering_lossless {
                match code {
                    KeyCode::Esc => {
                        if !self.lossless_filter_text.is_empty() {
                            self.lossless_filter_text.clear();
                            self.selected_lossless_idx = 0;
                            self.lossless_list_state.select(Some(0));
                        } else {
                            self.is_filtering_lossless = false;
                        }
                    }
                    KeyCode::Backspace => {
                        self.lossless_filter_text.pop();
                        self.selected_lossless_idx = 0;
                        self.lossless_list_state.select(Some(0));
                    }
                    KeyCode::Char(c) => {
                        self.lossless_filter_text.push(c);
                        self.selected_lossless_idx = 0;
                        self.lossless_list_state.select(Some(0));
                    }
                    KeyCode::Up => {
                        if self.selected_lossless_idx > 0 {
                            self.selected_lossless_idx -= 1;
                            self.lossless_list_state.select(Some(self.selected_lossless_idx));
                        }
                    }
                    KeyCode::Down => {
                        let count = self.filtered_lossless_indices().len();
                        if self.selected_lossless_idx + 1 < count {
                            self.selected_lossless_idx += 1;
                            self.lossless_list_state.select(Some(self.selected_lossless_idx));
                        }
                    }
                    KeyCode::PageUp => {
                        self.selected_lossless_idx = self.selected_lossless_idx.saturating_sub(15);
                        self.lossless_list_state.select(Some(self.selected_lossless_idx));
                    }
                    KeyCode::PageDown => {
                        let count = self.filtered_lossless_indices().len();
                        if count > 0 {
                            self.selected_lossless_idx = (self.selected_lossless_idx + 15).min(count - 1);
                            self.lossless_list_state.select(Some(self.selected_lossless_idx));
                        }
                    }
                    KeyCode::Home => {
                        self.selected_lossless_idx = 0;
                        self.lossless_list_state.select(Some(0));
                    }
                    KeyCode::End => {
                        let count = self.filtered_lossless_indices().len();
                        if count > 0 {
                            self.selected_lossless_idx = count.saturating_sub(1);
                            self.lossless_list_state.select(Some(self.selected_lossless_idx));
                        }
                    }
                    KeyCode::Tab => {
                        self.download_entire_album = !self.download_entire_album;
                        self.selected_lossless_idx = 0;
                        self.lossless_list_state.select(Some(0));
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
                    self.bypass_fake_warning = false;
                    if self.selected_lossless_idx > 0 {
                        self.selected_lossless_idx -= 1;
                        self.lossless_list_state.select(Some(self.selected_lossless_idx));
                    }
                }
                KeyCode::Down | KeyCode::Char('j') => {
                    self.bypass_fake_warning = false;
                    if self.selected_lossless_idx + 1 < count {
                        self.selected_lossless_idx += 1;
                        self.lossless_list_state.select(Some(self.selected_lossless_idx));
                    }
                }
                KeyCode::PageUp => {
                    self.bypass_fake_warning = false;
                    self.selected_lossless_idx = self.selected_lossless_idx.saturating_sub(15);
                    self.lossless_list_state.select(Some(self.selected_lossless_idx));
                }
                KeyCode::PageDown => {
                    self.bypass_fake_warning = false;
                    if count > 0 {
                        self.selected_lossless_idx = (self.selected_lossless_idx + 15).min(count - 1);
                        self.lossless_list_state.select(Some(self.selected_lossless_idx));
                    }
                }
                KeyCode::Home => {
                    self.bypass_fake_warning = false;
                    self.selected_lossless_idx = 0;
                    self.lossless_list_state.select(Some(0));
                }
                KeyCode::End => {
                    self.bypass_fake_warning = false;
                    if count > 0 {
                        self.selected_lossless_idx = count.saturating_sub(1);
                        self.lossless_list_state.select(Some(self.selected_lossless_idx));
                    }
                }
                KeyCode::Char('/') => {
                    self.is_filtering_lossless = true;
                }
                KeyCode::F(2) | KeyCode::Char('e') | KeyCode::Char('E') => {
                    self.show_manual_entry_modal = true;
                    self.manual_entry_focused_field = 0;
                }
                KeyCode::Tab | KeyCode::Char(' ') => {
                    self.download_entire_album = !self.download_entire_album;
                    self.selected_lossless_idx = 0;
                    self.lossless_list_state.select(Some(0));
                    self.bypass_fake_warning = false;
                }
                KeyCode::Char('s') | KeyCode::Char('S') => {
                    self.album_sort_mode = self.album_sort_mode.next();
                    self.selected_lossless_idx = 0;
                    self.lossless_list_state.select(Some(0));
                    self.bypass_fake_warning = false;
                    self.status_message = format!("Switched sort mode to: {}", self.album_sort_mode.label());
                }
                KeyCode::Char('v') | KeyCode::Char('V') => {
                    self.probe_selected_candidate_authenticity();
                }
                KeyCode::Char('t') | KeyCode::Char('T') => {
                    self.trigger_direct_cdn_ingest();
                }
                KeyCode::Char('m') | KeyCode::Char('M') => {
                    if self.deep_search_running {
                        self.stop_deep_swarm_search();
                    } else {
                        self.start_deep_swarm_search();
                    }
                }
                KeyCode::Char('d') | KeyCode::Char('D') => {
                    self.show_swarm_dropdown = !self.show_swarm_dropdown;
                }
                KeyCode::Enter => {
                    self.stop_deep_swarm_search();
                    self.confirm_lossless_selection();
                }
                KeyCode::Esc => {
                    self.bypass_fake_warning = false;
                    if !self.lossless_filter_text.is_empty() {
                        self.lossless_filter_text.clear();
                        self.selected_lossless_idx = 0;
                        self.lossless_list_state.select(Some(0));
                    } else {
                        self.stop_deep_swarm_search();
                        self.show_swarm_dropdown = false;
                        self.show_lossless_selector = false;
                        self.status_message = "Cancelled lossless version selection.".to_string();
                    }
                }
                _ => {}
            }
            return;
        }

        // When not actively editing URL text, numbers 1, 2, 3 switch workspace sub-tabs, 'S' opens Search & Download, and 'F5'/'W' reconnects Soulseek
        if !self.is_editing_url {
            match code {
                KeyCode::F(5) | KeyCode::Char('w') | KeyCode::Char('W') => {
                    self.trigger_soulseek_reconnect();
                    return;
                }
                KeyCode::Char('s') | KeyCode::Char('S') if self.active_tab == DownloaderTab::Queue => {
                    self.open_search_modal();
                    return;
                }
                KeyCode::Char('1') | KeyCode::F(1) => {
                    self.active_tab = DownloaderTab::Queue;
                    self.status_message = "View: Downloads".to_string();
                    return;
                }
                KeyCode::Char('2') | KeyCode::F(2) => {
                    self.active_tab = DownloaderTab::Eq;
                    self.status_message = "View: 10-Band EQ".to_string();
                    return;
                }
                KeyCode::Char('3') | KeyCode::F(3) => {
                    self.active_tab = DownloaderTab::Visuals;
                    self.load_selected_track_into_player();
                    return;
                }
                _ => {}
            }
        }

        match self.active_tab {
            DownloaderTab::Queue => self.handle_queue_key(code),
            DownloaderTab::Eq => self.handle_eq_key(code),
            DownloaderTab::Visuals => self.handle_visuals_key(code),
        }
    }

    /// Paste a URL or search text into the unified Search & Download modal or active modal.
    pub fn paste(&mut self, text: &str) {
        let clean = text.trim();
        if clean.is_empty() {
            return;
        }
        if self.show_advanced_search_modal {
            match self.adv_search_focused_field {
                0 => self.input_text.push_str(clean),
                1 => self.adv_search_artist.push_str(clean),
                2 => self.adv_search_track.push_str(clean),
                3 => self.adv_search_album.push_str(clean),
                _ => {
                    self.adv_search_focused_field = 0;
                    self.input_text.push_str(clean);
                }
            }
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
                if let Some(job) = self.jobs.get(self.selected_job_idx) {
                    match &job.phase {
                        JobPhase::AwaitingSelection(_, _) => {
                            self.open_picker_for_job(self.selected_job_idx);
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
                self.status_message = format!("Save Lyrics: {}", if self.download_lyrics { "ON" } else { "OFF" });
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
            _ => {}
        }
    }

    fn handle_eq_key(&mut self, code: KeyCode) {
        match code {
            KeyCode::Left => {
                self.selected_band = self.selected_band.saturating_sub(1);
            }
            KeyCode::Right => {
                self.selected_band = (self.selected_band + 1).min(9);
            }
            KeyCode::Up => {
                let current = self.band_gains[self.selected_band];
                self.band_gains[self.selected_band] = (current + 0.5).min(12.0);
            }
            KeyCode::Down => {
                let current = self.band_gains[self.selected_band];
                self.band_gains[self.selected_band] = (current - 0.5).max(-12.0);
            }
            KeyCode::Char('0') => {
                self.band_gains[self.selected_band] = 0.0;
            }
            KeyCode::Char('r') | KeyCode::Char('R') => {
                self.band_gains = [0.0; 10];
                self.status_message = "10-Band EQ reset to flat response (0.0 dB).".to_string();
            }
            KeyCode::Char('h') | KeyCode::Char('H') => {
                self.hpf_30hz = !self.hpf_30hz;
                self.status_message = format!("30Hz High-Pass Filter: {}", if self.hpf_30hz { "ENABLED" } else { "DISABLED" });
            }
            KeyCode::Char('a') | KeyCode::Char('A') => {
                self.air_boost = !self.air_boost;
                self.status_message = format!("Air Boost (+3dB @ 16kHz): {}", if self.air_boost { "ENABLED" } else { "DISABLED" });
            }
            KeyCode::Char('b') | KeyCode::Char('B') => {
                self.eq_bypass = !self.eq_bypass;
                self.status_message = format!("10-Band EQ Bypass: {}", if self.eq_bypass { "BYPASSED (Flat)" } else { "ACTIVE" });
            }
            KeyCode::Char('e') | KeyCode::Char('E') | KeyCode::Char('s') | KeyCode::Char('S') => {
                self.trigger_enhancement();
            }
            KeyCode::Tab => {
                self.active_tab = DownloaderTab::Visuals;
            }
            KeyCode::BackTab => {
                self.active_tab = DownloaderTab::Queue;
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
                self.status_message = format!("Audio Player: Seek -5s [{:.0}s / {:.0}s]", cur, total);
            }
            KeyCode::Right => {
                self.player.seek_by(5.0);
                let (cur, total) = self.player.position();
                self.status_message = format!("Audio Player: Seek +5s [{:.0}s / {:.0}s]", cur, total);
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
            KeyCode::Char('1') | KeyCode::F(1) => {
                self.active_tab = DownloaderTab::Queue;
                self.status_message = "Tab: Downloads & Queue".to_string();
            }
            KeyCode::Char('2') | KeyCode::F(2) => {
                self.active_tab = DownloaderTab::Eq;
                self.status_message = "Tab: 10-Band EQ Rails (Auditioning Live)".to_string();
            }
            KeyCode::Char('s') | KeyCode::Char('S') | KeyCode::Char('e') | KeyCode::Char('E') => {
                self.trigger_enhancement();
            }
            KeyCode::Tab => {
                self.active_tab = DownloaderTab::Queue;
            }
            KeyCode::BackTab => {
                self.active_tab = DownloaderTab::Eq;
            }
            _ => {}
        }
    }

}
