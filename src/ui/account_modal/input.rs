use super::*;

impl AccountSyncModal {
    /// Toggles Preview vs Auto-Play paste behavior and persists to accounts.json.
    pub fn toggle_paste_mode(&mut self) -> PlaylistPasteMode {
        self.playlist_paste_mode = self.playlist_paste_mode.toggle();
        self.save_config();
        self.status_message = format!(
            "Paste mode: {} ({})",
            self.playlist_paste_mode.short_label(),
            self.playlist_paste_mode.description()
        );
        self.playlist_paste_mode
    }

    /// Submits whatever URL is currently typed/pasted in the universal Paste Link input box.
    pub fn submit_paste_url(&mut self) {
        let url = self.paste_url_input.trim().to_string();
        if url.is_empty() {
            self.status_message =
                "Paste a Spotify, Apple Music, or YouTube playlist link first.".to_string();
            return;
        }
        self.paste_url_input.clear();
        self.add_and_scrape_url(&url);
    }

    pub fn paste(&mut self, text: &str) {
        let clean = text.trim();
        if clean.is_empty() {
            return;
        }
        match self.focused_field {
            0 => {
                if !self.spotify_input.trim().is_empty() && !self.spotify_input.contains(clean) {
                    self.spotify_input = format!("{}, {}", self.spotify_input.trim(), clean);
                } else {
                    self.spotify_input = clean.to_string();
                }
                self.status_message = format!("Pasted Spotify URL: {}", clean);
            }
            1 => {
                self.apple_input = clean.to_string();
                self.status_message = format!("Pasted Apple Music URL: {}", clean);
            }
            2 => {
                self.youtube_input = clean.to_string();
                self.status_message = format!("Pasted YouTube URL: {}", clean);
            }
            8 => {
                self.paste_url_input = clean.to_string();
                self.add_and_scrape_url(clean);
                self.paste_url_input.clear();
                return;
            }
            _ => {
                if StreamingService::detect(clean) != StreamingService::Unknown {
                    self.add_and_scrape_url(clean);
                    return;
                }
            }
        }
        self.save_config();
        self.link_bank_modal.store.add_link(clean, None, None);
        let _ = self.link_bank_modal.store.save();
        if clean.starts_with("http://")
            || clean.starts_with("https://")
            || clean.starts_with("spotify:")
        {
            self.scan_accounts();
        }
    }

    pub fn handle_key(&mut self, code: KeyCode) -> Option<AccountModalAction> {
        if self.link_bank_modal.is_open {
            let was_open = self.link_bank_modal.is_open;
            self.link_bank_modal.handle_key(code);
            if was_open && !self.link_bank_modal.is_open {
                self.scan_accounts();
            }
            return None;
        }

        // Universal Paste Link input mode (focused_field == 8): allow typing any URL characters freely!
        if self.focused_field == 8 {
            match code {
                KeyCode::Esc => {
                    self.is_open = false;
                    return Some(AccountModalAction::Close);
                }
                KeyCode::Enter => {
                    self.submit_paste_url();
                    return None;
                }
                KeyCode::Tab => {
                    self.focused_field = 6;
                    return None;
                }
                KeyCode::BackTab => {
                    self.focused_field = 7;
                    return None;
                }
                KeyCode::Down => {
                    if !self.discovered_collections.is_empty() {
                        self.focused_field = 6;
                    }
                    return None;
                }
                KeyCode::Backspace => {
                    self.paste_url_input.pop();
                    return None;
                }
                KeyCode::Char(c) => {
                    self.paste_url_input.push(c);
                    return None;
                }
                _ => return None,
            }
        }

        match code {
            KeyCode::Char('b') | KeyCode::Char('B') => {
                self.link_bank_modal.open();
                return None;
            }
            KeyCode::Char('1') => {
                self.focused_field = 6;
            }
            KeyCode::Char('2') => {
                if !self.current_tracks.is_empty() {
                    self.focused_field = 7;
                }
            }
            KeyCode::Esc => {
                self.pending_auto_action = None;
                self.pending_wait_ids.clear();
                self.is_open = false;
                return Some(AccountModalAction::Close);
            }
            KeyCode::Enter => {
                if self.focused_field <= 2 {
                    self.scan_accounts();
                } else if self.focused_field == 3 {
                    self.youtube_browser = match self.youtube_browser.as_str() {
                        "zen" => "chrome".to_string(),
                        "chrome" => "safari".to_string(),
                        "safari" => "edge".to_string(),
                        "edge" => "brave".to_string(),
                        "brave" => "firefox".to_string(),
                        "firefox" => "opera".to_string(),
                        _ => "zen".to_string(),
                    };
                    self.save_config();
                } else if self.focused_field == 4 {
                    self.deduplicate = !self.deduplicate;
                    self.save_config();
                } else if self.focused_field == 5 {
                    self.sort_mode = self.sort_mode.next();
                    LibrarySyncEngine::sort_track_items(&mut self.current_tracks, self.sort_mode);
                    self.status_message = format!("Track sort mode: {}", self.sort_mode.label());
                    self.save_config();
                } else if self.focused_field == 6 {
                    if !self.current_tracks.is_empty() {
                        self.focused_field = 7;
                    } else if !self.discovered_collections.is_empty() {
                        self.load_tracks_for_selected_collection();
                    }
                } else if self.focused_field == 7 && !self.current_tracks.is_empty() {
                    return self.trigger_add_to_queue();
                }
            }
            KeyCode::Tab => {
                self.focused_field = (self.focused_field + 1) % 8;
            }
            KeyCode::BackTab => {
                self.focused_field = if self.focused_field == 0 {
                    7
                } else {
                    self.focused_field - 1
                };
            }
            KeyCode::Right => {
                if self.focused_field == 6 && !self.current_tracks.is_empty() {
                    self.focused_field = 7; // Drill down into Tracks pane
                }
            }
            KeyCode::Left => {
                if self.focused_field == 7 {
                    self.focused_field = 6; // Return to Playlists pane
                }
            }
            KeyCode::Char('a') | KeyCode::Char('A') => {
                if self.focused_field == 7 && !self.current_tracks.is_empty() {
                    // Toggle Select All / Deselect All for tracks in this playlist
                    let all_sel = self.current_tracks.iter().all(|t| t.is_selected);
                    for t in &mut self.current_tracks {
                        t.is_selected = !all_sel;
                    }
                    if let Some(col) = self
                        .discovered_collections
                        .get(self.selected_collection_idx)
                    {
                        self.tracks_cache
                            .insert(col.id.clone(), self.current_tracks.clone());
                    }
                    self.status_message = if !all_sel {
                        "Selected all tracks in this collection.".to_string()
                    } else {
                        "Deselected all tracks in this collection.".to_string()
                    };
                } else if self.focused_field <= 6 {
                    self.auto_detect();
                }
            }
            KeyCode::Char('s') | KeyCode::Char('S') if self.focused_field >= 3 => {
                self.save_selected_playlist();
            }
            KeyCode::Char('r') | KeyCode::Char('R') if self.focused_field >= 3 => {
                if !self.discovered_collections.is_empty() {
                    if let Some(col) = self
                        .discovered_collections
                        .get(self.selected_collection_idx)
                    {
                        let col_id = col.id.clone();
                        let col_title = col.title.clone();
                        self.tracks_cache.remove(&col_id);
                        self.active_fetches.remove(&col_id);
                        self.load_tracks_for_selected_collection();
                        self.status_message =
                            format!("Reloading fresh tracks for '{}'...", col_title);
                    }
                }
            }
            KeyCode::Char('i') | KeyCode::Char('I') if self.focused_field >= 3 => {
                if let Some(action) = self.trigger_add_to_queue() {
                    return Some(action);
                }
            }
            KeyCode::Char('o') | KeyCode::Char('O') if self.focused_field >= 3 => {
                self.sort_mode = self.sort_mode.next();
                LibrarySyncEngine::sort_track_items(&mut self.current_tracks, self.sort_mode);
                self.status_message = format!("Track sort mode: {}", self.sort_mode.label());
                self.save_config();
            }
            KeyCode::Char(' ') => {
                if self.focused_field == 4 {
                    self.deduplicate = !self.deduplicate;
                    self.save_config();
                } else if self.focused_field == 5 {
                    self.sort_mode = self.sort_mode.next();
                    LibrarySyncEngine::sort_track_items(&mut self.current_tracks, self.sort_mode);
                    self.status_message = format!("Track sort mode: {}", self.sort_mode.label());
                    self.save_config();
                } else if self.focused_field == 6 && !self.discovered_collections.is_empty() {
                    self.toggle_collection_checked(self.selected_collection_idx);
                } else if self.focused_field == 7 && !self.current_tracks.is_empty() {
                    if let Some(t) = self.current_tracks.get_mut(self.selected_track_idx) {
                        t.is_selected = !t.is_selected;
                    }
                    if let Some(col) = self
                        .discovered_collections
                        .get(self.selected_collection_idx)
                    {
                        if !self.current_tracks.is_empty() {
                            self.tracks_cache
                                .insert(col.id.clone(), self.current_tracks.clone());
                        }
                    }
                } else if self.focused_field == 3 {
                    // Cycle browser: zen -> chrome -> safari -> edge -> brave -> firefox -> opera -> zen
                    self.youtube_browser = match self.youtube_browser.as_str() {
                        "zen" => "chrome".to_string(),
                        "chrome" => "safari".to_string(),
                        "safari" => "edge".to_string(),
                        "edge" => "brave".to_string(),
                        "brave" => "firefox".to_string(),
                        "firefox" => "opera".to_string(),
                        _ => "zen".to_string(),
                    };
                    self.save_config();
                }
            }
            KeyCode::Up => {
                if self.focused_field == 6 && self.selected_collection_idx > 0 {
                    // Save active tracks before changing collection (never poison cache with empty Vec!)
                    if !self.current_tracks.is_empty() {
                        if let Some(col) = self
                            .discovered_collections
                            .get(self.selected_collection_idx)
                        {
                            self.tracks_cache
                                .insert(col.id.clone(), self.current_tracks.clone());
                        }
                    }
                    self.selected_collection_idx -= 1;
                    self.collection_list_state
                        .select(Some(self.selected_collection_idx));
                    self.load_tracks_for_selected_collection();
                } else if self.focused_field == 7 && self.selected_track_idx > 0 {
                    self.selected_track_idx -= 1;
                    self.track_list_state.select(Some(self.selected_track_idx));
                }
            }
            KeyCode::Down => {
                if self.focused_field == 6
                    && self.selected_collection_idx + 1 < self.discovered_collections.len()
                {
                    // Save active tracks before changing collection (never poison cache with empty Vec!)
                    if !self.current_tracks.is_empty() {
                        if let Some(col) = self
                            .discovered_collections
                            .get(self.selected_collection_idx)
                        {
                            self.tracks_cache
                                .insert(col.id.clone(), self.current_tracks.clone());
                        }
                    }
                    self.selected_collection_idx += 1;
                    self.collection_list_state
                        .select(Some(self.selected_collection_idx));
                    self.load_tracks_for_selected_collection();
                } else if self.focused_field == 7
                    && self.selected_track_idx + 1 < self.current_tracks.len()
                {
                    self.selected_track_idx += 1;
                    self.track_list_state.select(Some(self.selected_track_idx));
                }
            }
            KeyCode::Backspace => match self.focused_field {
                0 => {
                    self.spotify_input.pop();
                }
                1 => {
                    self.apple_input.pop();
                }
                2 => {
                    self.youtube_input.pop();
                }
                _ => {}
            },
            KeyCode::Char(c) => match self.focused_field {
                0 => {
                    self.spotify_input.push(c);
                }
                1 => {
                    self.apple_input.push(c);
                }
                2 => {
                    self.youtube_input.push(c);
                }
                _ => {}
            },
            _ => {}
        }
        None
    }
}
