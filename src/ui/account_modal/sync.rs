use super::*;

impl AccountSyncModal {
    /// Opens a playlist URL for live preview and starts scraping in the background WITHOUT auto-saving.
    pub fn add_and_scrape_url(&mut self, raw_url: &str) {
        let clean = raw_url.trim();
        if clean.is_empty() {
            self.status_message =
                "Paste a Spotify, Apple Music, or YouTube playlist link first.".to_string();
            return;
        }

        let service = StreamingService::detect(clean);
        if service == StreamingService::Unknown {
            self.status_message =
                "Unsupported link. Paste a Spotify, Apple Music, or YouTube playlist URL."
                    .to_string();
            return;
        }

        let col_idx = if let Some(pos) = self
            .discovered_collections
            .iter()
            .position(|c| c.url.trim().eq_ignore_ascii_case(clean))
        {
            pos
        } else {
            let prefix = match service {
                StreamingService::Spotify => "preview_sp",
                StreamingService::AppleMusic => "preview_apple",
                StreamingService::YouTubeMusic => "preview_yt",
                StreamingService::LocalM3u => "preview_m3u",
                StreamingService::Unknown => "preview_other",
            };
            let hash = clean.bytes().fold(0xcbf29ce484222325u64, |acc, b| {
                (acc ^ b as u64).wrapping_mul(0x100000001b3)
            });
            let col = DiscoveredCollection {
                id: format!("{}_{:x}", prefix, hash),
                title: format!("{} Playlist Preview", service.label()),
                service,
                track_count: 0,
                url: clean.to_string(),
                is_selected: true,
            };
            self.discovered_collections.insert(0, col);
            0
        };

        let col_id = self.discovered_collections[col_idx].id.clone();
        self.tracks_cache.remove(&col_id);
        self.active_fetches.remove(&col_id);
        self.selected_collection_idx = col_idx;
        self.collection_list_state.select(Some(col_idx));
        self.focused_field = 6;
        self.status_message = format!(
            "Scraping {} playlist... Click [ Save ] anytime to keep it in Saved Playlists.",
            service.label()
        );
        self.load_tracks_for_selected_collection();
    }

    /// Scrapes ALL saved playlists reliably in the background and caches their tracklists for preview.
    pub fn sync_all_saved_playlists(&mut self) {
        if self.discovered_collections.is_empty() {
            self.discovered_collections = LibrarySyncEngine::load_saved_playlists();
        }
        if self.discovered_collections.is_empty() {
            self.status_message =
                "No saved playlists yet. Paste any Spotify, Apple Music, or YouTube link above!"
                    .to_string();
            return;
        }
        self.is_syncing = true;
        self.sync_progress_pct = 5;
        let cols = self.discovered_collections.clone();
        for c in &cols {
            self.active_fetches.insert(c.id.clone());
        }
        let browser = self.youtube_browser.clone();
        self.status_message = format!(
            "Scraping all {} saved playlists in background...",
            cols.len()
        );
        let (tx, rx) = std::sync::mpsc::channel();
        self.sync_rx = Some(rx);
        std::thread::spawn(move || {
            LibrarySyncEngine::sync_all_saved_playlists_async(cols, browser, tx);
        });
    }

    /// Re-scrapes the currently highlighted saved playlist fresh from the web.
    pub fn resync_selected_playlist(&mut self) {
        if let Some(col) = self
            .discovered_collections
            .get(self.selected_collection_idx)
        {
            let col_id = col.id.clone();
            let col_title = col.title.clone();
            self.tracks_cache.remove(&col_id);
            self.active_fetches.remove(&col_id);
            self.load_tracks_for_selected_collection();
            self.status_message = format!("Re-scraping '{}'...", col_title);
        }
    }

    /// Spawns non-blocking background scrapers for any checked playlists not yet in `tracks_cache`,
    /// returning the collection IDs still loading so callers never freeze the TUI thread.
    pub fn enqueue_missing_checked_fetches(&mut self) -> Vec<String> {
        if let Some(col) = self
            .discovered_collections
            .get(self.selected_collection_idx)
        {
            if !self.current_tracks.is_empty() {
                self.tracks_cache
                    .insert(col.id.clone(), self.current_tracks.clone());
            }
        }
        let mut waiting = Vec::new();
        let to_fetch: Vec<DiscoveredCollection> = self
            .discovered_collections
            .iter()
            .filter(|c| c.is_selected && !self.tracks_cache.contains_key(&c.id))
            .cloned()
            .collect();

        for col in to_fetch {
            waiting.push(col.id.clone());
            if !self.active_fetches.contains(&col.id) {
                self.active_fetches.insert(col.id.clone());
                if let Some(tx) = &self.track_loader_tx {
                    let tx_clone = tx.clone();
                    let browser = self.youtube_browser.clone();
                    let col_id = col.id.clone();
                    std::thread::spawn(move || {
                        let items =
                            LibrarySyncEngine::fetch_track_items_for_collection(&col, &browser);
                        let _ = tx_clone.send((col_id, items));
                    });
                }
            }
        }
        waiting
    }

    pub fn save_config(&self) {
        let spotify_sources: Vec<String> = self
            .spotify_input
            .split(&[',', ';', '\n'][..])
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .collect();

        let first_spotify = spotify_sources
            .first()
            .cloned()
            .unwrap_or_else(|| self.spotify_input.trim().to_string());

        let existing = LinkedAccountsConfig::load();
        let cfg = LinkedAccountsConfig {
            spotify_profile: first_spotify,
            spotify_sources,
            apple_profile: self.apple_input.clone(),
            youtube_profile: self.youtube_input.clone(),
            youtube_browser: self.youtube_browser.clone(),
            deduplicate: self.deduplicate,
            sort_mode: self.sort_mode,
            sort_by_artist: None,
            divider_platform_priority: existing.divider_platform_priority,
            divider_sub_sort: existing.divider_sub_sort,
            platform_color_mode: existing.platform_color_mode,
            playlist_paste_mode: self.playlist_paste_mode,
        };
        cfg.save();
    }

    /// Automatically scans and connects to local music applications and browser sessions asynchronously.
    pub fn auto_detect(&mut self) {
        self.is_scanning = true;
        self.is_syncing = true;
        self.sync_progress_pct = 5;
        self.status_message =
            "Auto-detecting installed sources (Apple Music, Zen/Firefox, Spotify)...".to_string();
        self.apple_status = "Scanning Apple Music...".to_string();
        self.yt_status = "Connecting to YouTube session...".to_string();
        self.spotify_status = "Detecting Spotify credentials...".to_string();
        self.discovered_collections.clear();
        self.tracks_cache.clear();
        self.current_tracks.clear();

        let (tx, rx) = std::sync::mpsc::channel();
        self.sync_rx = Some(rx);

        std::thread::spawn(move || {
            LibrarySyncEngine::auto_detect_all_sources_async(tx);
        });
    }

    /// Non-blocking polling method for background discovery events and track prefetching.
    pub fn poll_background_sync(&mut self) {
        // 1. Drain auto-detect stream progress events
        let mut got_new_collection = false;
        if let Some(rx) = &self.sync_rx {
            while let Ok(event) = rx.try_recv() {
                match event {
                    LibrarySyncProgress::ServiceStarted(service, msg) => match service {
                        StreamingService::AppleMusic => self.apple_status = msg,
                        StreamingService::YouTubeMusic => self.yt_status = msg,
                        StreamingService::Spotify => self.spotify_status = msg,
                        _ => {}
                    },
                    LibrarySyncProgress::ServiceProgress(service, cur, total, name) => {
                        match service {
                            StreamingService::YouTubeMusic => {
                                self.yt_status = format!(
                                    "Syncing [{}/{}]: {}",
                                    cur,
                                    total,
                                    truncate_str(&name, 18)
                                );
                                self.sync_progress_pct = (30 + ((cur * 35) / total.max(1))) as u16;
                            }
                            StreamingService::Spotify => {
                                self.spotify_status = format!(
                                    "Syncing [{}/{}]: {}",
                                    cur,
                                    total,
                                    truncate_str(&name, 18)
                                );
                                self.sync_progress_pct = (65 + ((cur * 35) / total.max(1))) as u16;
                            }
                            _ => {}
                        }
                    }
                    LibrarySyncProgress::ServiceCompleted(service, count) => match service {
                        StreamingService::AppleMusic => {
                            self.apple_status = format!("Synced ({} items)", count);
                            self.sync_progress_pct = self.sync_progress_pct.max(30);
                        }
                        StreamingService::YouTubeMusic => {
                            self.yt_status = format!("Synced ({} items)", count);
                            self.sync_progress_pct = self.sync_progress_pct.max(65);
                        }
                        StreamingService::Spotify => {
                            self.spotify_status = format!("Synced ({} items)", count);
                            self.sync_progress_pct = self.sync_progress_pct.max(95);
                        }
                        _ => {}
                    },
                    LibrarySyncProgress::CollectionDiscovered(col) => {
                        if !self.discovered_collections.iter().any(|c| c.id == col.id) {
                            self.discovered_collections.push(col);
                            got_new_collection = true;
                        }
                    }
                    LibrarySyncProgress::CollectionMetadataUpdated {
                        collection_id,
                        title,
                        track_count,
                    } => {
                        if let Some(col) = self
                            .discovered_collections
                            .iter_mut()
                            .find(|c| c.id == collection_id)
                        {
                            if !title.trim().is_empty() {
                                col.title = title;
                            }
                            col.track_count = track_count;
                        }
                        self.link_bank_modal.store.reload();
                    }
                    LibrarySyncProgress::TracksLoaded {
                        collection_id,
                        tracks,
                    } => {
                        self.active_fetches.remove(&collection_id);
                        self.pending_wait_ids.remove(&collection_id);
                        if !tracks.is_empty() {
                            self.tracks_cache
                                .insert(collection_id.clone(), tracks.clone());
                            if let Some(col) = self
                                .discovered_collections
                                .iter_mut()
                                .find(|c| c.id == collection_id)
                            {
                                col.track_count = tracks.len();
                            }
                        }
                        if let Some(col) = self
                            .discovered_collections
                            .get(self.selected_collection_idx)
                        {
                            if col.id == collection_id {
                                let mut sorted = tracks;
                                LibrarySyncEngine::sort_track_items(&mut sorted, self.sort_mode);
                                self.current_tracks = sorted;
                                self.is_loading_tracks = false;
                                self.selected_track_idx = 0;
                                self.track_list_state
                                    .select(if self.current_tracks.is_empty() {
                                        None
                                    } else {
                                        Some(0)
                                    });
                            }
                        }
                    }
                    LibrarySyncProgress::Done(msg) => {
                        self.is_scanning = false;
                        self.is_syncing = false;
                        self.is_loading_tracks = false;
                        self.active_fetches.clear();
                        self.pending_wait_ids.clear();
                        self.sync_progress_pct = 100;
                        self.status_message = msg;
                    }
                    LibrarySyncProgress::Error(err) => {
                        self.status_message = format!("Sync warning: {}", err);
                    }
                }
            }
        }

        if got_new_collection
            && self.collection_list_state.selected().is_none()
            && !self.discovered_collections.is_empty()
        {
            self.collection_list_state.select(Some(0));
            self.selected_collection_idx = 0;
            self.load_tracks_for_selected_collection();
        }

        // 2. Drain track loader events
        if let Some(rx) = &self.track_loader_rx {
            while let Ok((col_id, items)) = rx.try_recv() {
                self.active_fetches.remove(&col_id);
                self.pending_wait_ids.remove(&col_id);
                if !items.is_empty() {
                    self.tracks_cache.insert(col_id.clone(), items.clone());
                    if let Some(col) = self
                        .discovered_collections
                        .iter_mut()
                        .find(|c| c.id == col_id)
                    {
                        col.track_count = items.len();
                        let resolved_name = items[0].library_name.trim();
                        if !resolved_name.is_empty()
                            && resolved_name != "Spotify Collection"
                            && resolved_name != "Spotify Target Playlist"
                            && resolved_name != "Shared Collection"
                        {
                            col.title = resolved_name.to_string();
                        }
                    }
                    self.link_bank_modal.store.reload();
                }
                if let Some(col) = self
                    .discovered_collections
                    .get(self.selected_collection_idx)
                {
                    if col.id == col_id {
                        let mut sorted = items;
                        LibrarySyncEngine::sort_track_items(&mut sorted, self.sort_mode);
                        self.current_tracks = sorted;
                        self.is_loading_tracks = false;
                        self.selected_track_idx = 0;
                        self.track_list_state
                            .select(if self.current_tracks.is_empty() {
                                None
                            } else {
                                Some(0)
                            });
                    }
                }
            }
        }
    }

    /// Polls background scraping and automatically completes any deferred Play/Add multi-playlist action
    /// once all waited playlists finish loading.
    pub fn poll_background_sync_action(&mut self) -> Option<AccountModalAction> {
        self.poll_background_sync();
        let pending_kind = self.pending_auto_action?;
        if !self.pending_wait_ids.is_empty() {
            return None;
        }
        self.pending_auto_action = None;
        let tracks = self.collect_selected_playlists_tracks();
        if tracks.is_empty() {
            self.status_message =
                "No playable tracks could be scraped from the selected playlists.".to_string();
            return None;
        }
        self.is_open = false;
        match pending_kind {
            PendingPlaylistAction::PlayNow => Some(AccountModalAction::PlayTracksNow(
                tracks,
                self.deduplicate,
                self.sort_mode,
            )),
            PendingPlaylistAction::AddToQueue => Some(AccountModalAction::ImportTracks(
                tracks,
                self.deduplicate,
                self.sort_mode,
            )),
        }
    }

    /// Scans entered account URLs.
    pub fn scan_accounts(&mut self) {
        self.is_scanning = true;
        self.status_message =
            "Scanning linked accounts across Spotify, Apple Music & YouTube...".to_string();
        self.discovered_collections.clear();
        self.tracks_cache.clear();
        self.current_tracks.clear();

        // 1. Spotify (support multiple comma-, semicolon-, or newline-separated URLs or configured sources)
        let mut spotify_urls: Vec<String> = self
            .spotify_input
            .split(&[',', ';', '\n'][..])
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .collect();

        let cfg = LinkedAccountsConfig::load();
        for src in &cfg.spotify_sources {
            let trimmed = src.trim().to_string();
            if !trimmed.is_empty() && !spotify_urls.contains(&trimmed) {
                spotify_urls.push(trimmed);
            }
        }
        if !cfg.spotify_profile.trim().is_empty()
            && !spotify_urls.contains(&cfg.spotify_profile.trim().to_string())
        {
            spotify_urls.push(cfg.spotify_profile.trim().to_string());
        }

        let mut seen_spotify = HashSet::new();

        // 1. Scan active Link Bank entries
        for entry in self.link_bank_modal.store.active_entries() {
            let trimmed = entry.url.trim();
            if trimmed.is_empty() {
                continue;
            }
            match entry.service {
                StreamingService::Spotify => {
                    if seen_spotify.insert(trimmed.to_string()) {
                        if let Ok(mut cols) = LibrarySyncEngine::scan_spotify(trimmed) {
                            for col in &mut cols {
                                if !entry.curator.trim().is_empty()
                                    && entry.curator != "Shared Collection"
                                {
                                    col.title = format!("[{}] {}", entry.curator.trim(), col.title);
                                }
                            }
                            self.discovered_collections.append(&mut cols);
                        }
                    }
                }
                StreamingService::YouTubeMusic => {
                    let col = DiscoveredCollection {
                        id: format!("linkbank_yt_{}", entry.id),
                        title: if !entry.curator.trim().is_empty()
                            && entry.curator != "Shared Collection"
                        {
                            format!("[{}] {}", entry.curator.trim(), entry.title)
                        } else {
                            entry.title.clone()
                        },
                        service: StreamingService::YouTubeMusic,
                        track_count: 50,
                        url: trimmed.to_string(),
                        is_selected: true,
                    };
                    self.discovered_collections.push(col);
                }
                StreamingService::AppleMusic => {
                    let col = DiscoveredCollection {
                        id: format!("linkbank_apple_{}", entry.id),
                        title: if !entry.curator.trim().is_empty()
                            && entry.curator != "Shared Collection"
                        {
                            format!("[{}] {}", entry.curator.trim(), entry.title)
                        } else {
                            entry.title.clone()
                        },
                        service: StreamingService::AppleMusic,
                        track_count: 50,
                        url: trimmed.to_string(),
                        is_selected: true,
                    };
                    self.discovered_collections.push(col);
                }
                _ => {}
            }
        }

        for sp_url in &spotify_urls {
            if seen_spotify.insert(sp_url.clone()) {
                if let Ok(mut cols) = LibrarySyncEngine::scan_spotify(sp_url) {
                    self.discovered_collections.append(&mut cols);
                }
            }
        }

        // 2. Apple Music (only scan custom input URL here; broad local library search runs via [A] Auto-Detect)
        if !self.apple_input.trim().is_empty() {
            if let Ok(mut cols) = LibrarySyncEngine::scan_apple_music(&self.apple_input) {
                self.discovered_collections.append(&mut cols);
            }
        }

        // 3. YouTube Music (only scan custom input URL here; broad feed search runs via [A] Auto-Detect)
        if !self.youtube_input.trim().is_empty() {
            if let Ok(mut cols) =
                LibrarySyncEngine::scan_youtube_music(&self.youtube_browser, &self.youtube_input)
            {
                self.discovered_collections.append(&mut cols);
            }
        }

        self.is_scanning = false;
        self.selected_collection_idx = 0;
        if !self.discovered_collections.is_empty() {
            self.collection_list_state.select(Some(0));
            self.load_tracks_for_selected_collection();
            self.status_message = format!(
                "Found {} library collections. Press [Tab] to drill down into songs.",
                self.discovered_collections.len()
            );
        } else {
            self.status_message =
                "No library collections discovered. Verify URLs or browser selection.".to_string();
        }
    }

    /// Loads individual tracks for the currently focused collection into the right pane asynchronously.
    pub fn load_tracks_for_selected_collection(&mut self) {
        if let Some(col) = self
            .discovered_collections
            .get(self.selected_collection_idx)
        {
            let col_id = col.id.clone();
            if let Some(cached) = self.tracks_cache.get(&col_id) {
                let mut sorted = cached.clone();
                LibrarySyncEngine::sort_track_items(&mut sorted, self.sort_mode);
                self.current_tracks = sorted;
                self.is_loading_tracks = false;
                self.selected_track_idx = 0;
                self.track_list_state
                    .select(if self.current_tracks.is_empty() {
                        None
                    } else {
                        Some(0)
                    });
            } else {
                self.is_loading_tracks = true;
                self.current_tracks.clear();
                self.track_list_state.select(None);

                if !self.active_fetches.contains(&col_id) {
                    self.active_fetches.insert(col_id.clone());
                    let col_clone = col.clone();
                    let browser_clone = self.youtube_browser.clone();
                    if let Some(tx) = &self.track_loader_tx {
                        let tx = tx.clone();
                        std::thread::spawn(move || {
                            let items = LibrarySyncEngine::fetch_track_items_for_collection(
                                &col_clone,
                                &browser_clone,
                            );
                            let _ = tx.send((col_id, items));
                        });
                    }
                }
            }
        } else {
            self.current_tracks.clear();
            self.track_list_state.select(None);
            self.is_loading_tracks = false;
        }
    }
}
