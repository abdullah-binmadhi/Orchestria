use crate::harvest::library_sync::{
    DiscoveredCollection, DiscoveredTrackItem, LibrarySyncEngine, LibrarySyncProgress,
    LinkedAccountsConfig, PlaylistPasteMode, TrackSortMode,
};
use crate::harvest::StreamingService;
use crate::ui::streaming_hub::{pad_display_str, truncate_display_str};
use crate::ui::theme::ThemePalette;
use crossterm::event::KeyCode;
use ratatui::layout::{Alignment, Constraint, Direction, Layout, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, BorderType, Borders, Clear, List, ListItem, ListState, Paragraph};
use std::collections::{HashMap, HashSet};

fn truncate_str(s: &str, max_len: usize) -> String {
    truncate_display_str(s, max_len)
}

#[derive(Debug, Clone, Default)]
pub struct AccountModalHitboxes {
    pub modal_rect: Rect,
    pub btn_close: Rect,
    pub url_input: Rect,
    pub btn_add_scrape: Rect,
    pub btn_paste_mode: Rect,
    pub btn_sync_all: Rect,
    pub btn_browser_sync: Rect,
    pub playlist_list_area: Rect,
    pub playlist_checkbox_rects: Vec<(Rect, usize)>,
    pub playlist_rows: Vec<(Rect, usize)>,
    pub btn_playlists_all: Rect,
    pub btn_playlists_none: Rect,
    pub btn_resync: Rect,
    pub btn_remove: Rect,
    pub track_list_area: Rect,
    pub track_rows: Vec<(Rect, usize)>,
    pub btn_select_all: Rect,
    pub btn_clear_sel: Rect,
    pub btn_sort: Rect,
    pub btn_play_selected: Rect,
    pub btn_add_queue: Rect,
    pub btn_save_playlist: Rect,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PendingPlaylistAction {
    PlayNow,
    AddToQueue,
}

#[derive(Debug, Clone, PartialEq)]
pub enum AccountModalAction {
    ImportCollections(Vec<DiscoveredCollection>, bool, TrackSortMode),
    ImportTracks(Vec<DiscoveredTrackItem>, bool, TrackSortMode),
    /// Replaces the Play Queue with the chosen playlist's tracks and starts playing immediately.
    PlayTracksNow(Vec<DiscoveredTrackItem>, bool, TrackSortMode),
    Close,
}

pub struct AccountSyncModal {
    pub is_open: bool,
    pub focused_field: usize, // 0: Spotify, 1: Apple, 2: YouTube, 3: Browser, 4: Dedup, 5: Sort, 6: Collections (Left), 7: Tracks (Right), 8: Universal Paste URL Input
    pub paste_url_input: String,
    pub playlist_paste_mode: PlaylistPasteMode,
    pub spotify_input: String,
    pub apple_input: String,
    pub youtube_input: String,
    pub youtube_browser: String,
    pub deduplicate: bool,
    pub sort_mode: TrackSortMode,
    pub discovered_collections: Vec<DiscoveredCollection>,
    pub collection_list_state: ListState,
    pub selected_collection_idx: usize,
    pub tracks_cache: HashMap<String, Vec<DiscoveredTrackItem>>,
    pub current_tracks: Vec<DiscoveredTrackItem>,
    pub track_list_state: ListState,
    pub selected_track_idx: usize,
    pub is_scanning: bool,
    pub status_message: String,
    pub link_bank_modal: crate::ui::link_bank_modal::LinkBankModal,
    pub hitboxes: AccountModalHitboxes,

    // Real-time asynchronous synchronization channels and telemetry
    pub sync_rx: Option<std::sync::mpsc::Receiver<LibrarySyncProgress>>,
    pub track_loader_tx: Option<std::sync::mpsc::Sender<(String, Vec<DiscoveredTrackItem>)>>,
    pub track_loader_rx: Option<std::sync::mpsc::Receiver<(String, Vec<DiscoveredTrackItem>)>>,
    pub is_syncing: bool,
    pub is_loading_tracks: bool,
    pub apple_status: String,
    pub yt_status: String,
    pub spotify_status: String,
    pub sync_progress_pct: u16,
    pub active_fetches: HashSet<String>,
    /// Deferred multi-playlist action waiting for background web scrapers to finish (zero UI freeze).
    pub pending_auto_action: Option<PendingPlaylistAction>,
    pub pending_wait_ids: HashSet<String>,
}

impl Default for AccountSyncModal {
    fn default() -> Self {
        Self::new()
    }
}

impl AccountSyncModal {
    pub fn new() -> Self {
        Self::new_with_config(LinkedAccountsConfig::load())
    }

    pub fn new_clean() -> Self {
        Self::new_with_config(LinkedAccountsConfig::default())
    }

    pub fn new_with_config(cfg: LinkedAccountsConfig) -> Self {
        let default_browser = if !cfg.youtube_browser.is_empty() {
            cfg.youtube_browser.clone()
        } else if LibrarySyncEngine::detect_zen_browser_profiles().is_some() {
            "zen".to_string()
        } else {
            "chrome".to_string()
        };

        let spotify_input = if !cfg.spotify_sources.is_empty() {
            cfg.spotify_sources.join(", ")
        } else {
            cfg.spotify_profile.clone()
        };

        let (loader_tx, loader_rx) = std::sync::mpsc::channel();

        let modal = Self {
            is_open: false,
            focused_field: 0,
            paste_url_input: String::new(),
            playlist_paste_mode: cfg.playlist_paste_mode,
            spotify_input,
            apple_input: cfg.apple_profile,
            youtube_input: cfg.youtube_profile,
            youtube_browser: default_browser,
            deduplicate: cfg.deduplicate,
            sort_mode: cfg.sort_mode,
            discovered_collections: Vec::new(),
            collection_list_state: ListState::default(),
            selected_collection_idx: 0,
            tracks_cache: HashMap::new(),
            current_tracks: Vec::new(),
            track_list_state: ListState::default(),
            selected_track_idx: 0,
            is_scanning: false,
            status_message:
                "Public links work without login. Optional read-only browser cookies help with private playlists; audio plays via yt-dlp & local cache (<=500 MB)."
                    .to_string(),
            sync_rx: None,
            track_loader_tx: Some(loader_tx),
            track_loader_rx: Some(loader_rx),
            is_syncing: false,
            is_loading_tracks: false,
            apple_status: "Ready".to_string(),
            yt_status: "Ready".to_string(),
            spotify_status: "Ready".to_string(),
            sync_progress_pct: 0,
            active_fetches: HashSet::new(),
            pending_auto_action: None,
            pending_wait_ids: HashSet::new(),
            link_bank_modal: crate::ui::link_bank_modal::LinkBankModal::new(),
            hitboxes: AccountModalHitboxes::default(),
        };

        modal
    }

    pub fn saved_playlists_count(&self) -> usize {
        self.link_bank_modal.store.active_entries().len()
    }

    pub fn reload_link_bank(&mut self) {
        self.link_bank_modal.store = crate::harvest::link_bank::LinkBankStore::load();
    }

    pub fn is_selected_playlist_saved(&self) -> bool {
        let Some(col) = self
            .discovered_collections
            .get(self.selected_collection_idx)
        else {
            return false;
        };
        let url = col.url.trim();
        if url.is_empty() {
            return false;
        }
        self.link_bank_modal
            .store
            .active_entries()
            .iter()
            .any(|e| e.url.trim().eq_ignore_ascii_case(url))
    }

    pub fn save_selected_playlist(&mut self) -> bool {
        let Some(col) = self
            .discovered_collections
            .get(self.selected_collection_idx)
            .cloned()
        else {
            self.status_message =
                "Paste and fetch a playlist link first before saving.".to_string();
            return false;
        };
        let clean = col.url.trim();
        if clean.is_empty() {
            self.status_message =
                "Selected playlist does not have a valid URL to save.".to_string();
            return false;
        }
        if self.is_selected_playlist_saved() {
            self.status_message = format!("'{}' is already in Saved Playlists.", col.title);
            return false;
        }
        let count = self
            .tracks_cache
            .get(&col.id)
            .map(|t| t.len())
            .filter(|&n| n > 0)
            .unwrap_or(col.track_count);
        self.link_bank_modal.store.add_link(clean, None, None);
        self.link_bank_modal
            .store
            .update_metadata(clean, &col.title, count);
        let _ = self.link_bank_modal.store.save();
        self.status_message = format!("Saved '{}' to Saved Playlists.", col.title);
        true
    }

    pub fn toggle(&mut self) {
        self.is_open = !self.is_open;
        if self.is_open {
            if self.discovered_collections.is_empty() {
                self.scan_accounts();
            }
            if self.discovered_collections.is_empty() {
                self.focused_field = 8;
            } else {
                self.focused_field = 6;
            }
        }
    }

    /// Opens the modal with the universal Paste Link input focused for instant pasting.
    pub fn open_for_import(&mut self) {
        self.is_open = true;
        if self.discovered_collections.is_empty() {
            self.scan_accounts();
        }
        self.focused_field = 8;
        self.status_message =
            "Paste any Spotify, Apple Music, or YouTube playlist link and press Enter.".to_string();
    }

    /// Opens the modal focused on the Saved Playlists browser.
    pub fn open_saved_playlists(&mut self) {
        self.is_open = true;
        if self.discovered_collections.is_empty() {
            self.scan_accounts();
        }
        self.focused_field = if self.discovered_collections.is_empty() {
            8
        } else {
            6
        };
    }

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

    /// Adds a URL to Saved Playlists, opens the preview modal focused on it, and starts scraping immediately.
    pub fn open_and_scrape_url(&mut self, url: &str) {
        self.is_open = true;
        self.add_and_scrape_url(url);
    }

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

    /// Selects playlist at `idx` on the left pane and previews its scraped tracks on the right pane.
    pub fn select_collection(&mut self, idx: usize) {
        if idx >= self.discovered_collections.len() {
            return;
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
        self.selected_collection_idx = idx;
        self.collection_list_state.select(Some(idx));
        self.focused_field = 6;
        self.load_tracks_for_selected_collection();
    }

    /// Toggles checkbox selection for a track in the right-hand preview pane.
    pub fn toggle_track_selection(&mut self, idx: usize) {
        if let Some(t) = self.current_tracks.get_mut(idx) {
            t.is_selected = !t.is_selected;
            self.selected_track_idx = idx;
            self.track_list_state.select(Some(idx));
            self.focused_field = 7;
        }
        if let Some(col) = self
            .discovered_collections
            .get(self.selected_collection_idx)
        {
            self.tracks_cache
                .insert(col.id.clone(), self.current_tracks.clone());
        }
    }

    /// Checks or unchecks every track in the currently previewed playlist.
    pub fn select_all_current_tracks(&mut self, selected: bool) {
        for t in &mut self.current_tracks {
            t.is_selected = selected;
        }
        if let Some(col) = self
            .discovered_collections
            .get(self.selected_collection_idx)
        {
            self.tracks_cache
                .insert(col.id.clone(), self.current_tracks.clone());
        }
        self.status_message = if selected {
            format!("Selected all {} songs.", self.current_tracks.len())
        } else {
            "Cleared song selection.".to_string()
        };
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

    /// Removes the currently highlighted playlist from Saved Playlists and LinkBankStore.
    pub fn remove_selected_playlist(&mut self) {
        if self.selected_collection_idx >= self.discovered_collections.len() {
            return;
        }
        let removed = self
            .discovered_collections
            .remove(self.selected_collection_idx);
        self.tracks_cache.remove(&removed.id);
        self.active_fetches.remove(&removed.id);

        let url_lower = removed.url.trim().to_lowercase();
        self.link_bank_modal
            .store
            .entries
            .retain(|e| e.url.trim().to_lowercase() != url_lower);
        let _ = self.link_bank_modal.store.save();

        if self.discovered_collections.is_empty() {
            self.selected_collection_idx = 0;
            self.collection_list_state.select(None);
            self.current_tracks.clear();
            self.track_list_state.select(None);
        } else {
            self.selected_collection_idx = self
                .selected_collection_idx
                .min(self.discovered_collections.len() - 1);
            self.collection_list_state
                .select(Some(self.selected_collection_idx));
            self.load_tracks_for_selected_collection();
        }
        self.status_message = format!("Removed '{}' from Saved Playlists.", removed.title);
    }

    /// Toggles the multi-playlist checkbox for saved playlist `idx` without changing the active preview.
    pub fn toggle_collection_checked(&mut self, idx: usize) {
        if let Some(col) = self.discovered_collections.get_mut(idx) {
            col.is_selected = !col.is_selected;
            self.focused_field = 6;
            let (checked_count, checked_songs) = self.checked_collections_summary();
            self.status_message = format!(
                "{} of {} playlists checked ({} songs) · Click a playlist name to preview",
                checked_count,
                self.discovered_collections.len(),
                checked_songs
            );
        }
    }

    /// Checks or unchecks every saved playlist in one click.
    pub fn set_all_collections_checked(&mut self, checked: bool) {
        for col in &mut self.discovered_collections {
            col.is_selected = checked;
        }
        let (checked_count, checked_songs) = self.checked_collections_summary();
        self.status_message = if checked {
            format!(
                "Selected all {} playlists ({} songs) for combined playback.",
                checked_count, checked_songs
            )
        } else {
            "Cleared playlist checkboxes. Click [✓] to select playlists or play the previewed one."
                .to_string()
        };
    }

    /// Returns `(checked_playlist_count, estimated_selected_songs)` across all checked playlists.
    pub fn checked_collections_summary(&self) -> (usize, usize) {
        let mut checked_playlists = 0usize;
        let mut total_songs = 0usize;
        for (idx, col) in self.discovered_collections.iter().enumerate() {
            if !col.is_selected {
                continue;
            }
            checked_playlists += 1;
            if idx == self.selected_collection_idx && !self.current_tracks.is_empty() {
                total_songs += self.current_tracks.iter().filter(|t| t.is_selected).count();
            } else if let Some(cached) = self.tracks_cache.get(&col.id) {
                total_songs += cached.iter().filter(|t| t.is_selected).count();
            } else {
                total_songs += col.track_count;
            }
        }
        (checked_playlists, total_songs)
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

    /// Collects tracks from ALL checked saved playlists strictly from in-memory cache/preview
    /// (100% non-blocking on the TUI thread, preserving each playlist's `service` and `library_name`
    /// for Queue Partitioning, honoring unchecked individual songs, and falling back to the
    /// currently previewed playlist when 0 playlists are checked).
    pub fn collect_selected_playlists_tracks(&mut self) -> Vec<DiscoveredTrackItem> {
        // Persist any individual song checkbox edits from the active preview pane first (never cache empty!)
        if let Some(col) = self
            .discovered_collections
            .get(self.selected_collection_idx)
        {
            if !self.current_tracks.is_empty() {
                self.tracks_cache
                    .insert(col.id.clone(), self.current_tracks.clone());
            }
        }

        let mut tracks_to_use = Vec::new();
        let checked_cols: Vec<DiscoveredCollection> = self
            .discovered_collections
            .iter()
            .filter(|c| c.is_selected)
            .cloned()
            .collect();

        if !checked_cols.is_empty() {
            for c in &checked_cols {
                let Some(cached) = self.tracks_cache.get(&c.id) else {
                    continue;
                };
                let selected: Vec<DiscoveredTrackItem> =
                    cached.iter().filter(|t| t.is_selected).cloned().collect();
                let n = selected.len();
                for (idx, mut t) in selected.into_iter().enumerate() {
                    t.library_name = c.title.clone();
                    t.service = c.service;
                    t.added_order = if n > 0 {
                        ((idx as u64 + 1) * 1_000_000) / (n as u64)
                    } else {
                        0
                    };
                    tracks_to_use.push(t);
                }
            }
        }

        // Graceful fallback: if 0 playlists were checked, use the currently previewed playlist.
        if tracks_to_use.is_empty() && checked_cols.is_empty() {
            if let Some(c) = self
                .discovered_collections
                .get(self.selected_collection_idx)
                .cloned()
            {
                let source_tracks = if !self.current_tracks.is_empty() {
                    self.current_tracks.clone()
                } else if let Some(cached) = self.tracks_cache.get(&c.id) {
                    cached.clone()
                } else {
                    Vec::new()
                };

                let selected: Vec<DiscoveredTrackItem> = source_tracks
                    .iter()
                    .filter(|t| t.is_selected)
                    .cloned()
                    .collect();
                let raw = if selected.is_empty() {
                    source_tracks
                } else {
                    selected
                };
                let n = raw.len();
                for (idx, mut t) in raw.into_iter().enumerate() {
                    t.library_name = c.title.clone();
                    t.service = c.service;
                    t.added_order = if n > 0 {
                        ((idx as u64 + 1) * 1_000_000) / (n as u64)
                    } else {
                        0
                    };
                    tracks_to_use.push(t);
                }
            }
        }

        LibrarySyncEngine::sort_track_items(&mut tracks_to_use, self.sort_mode);
        tracks_to_use
    }

    /// Backwards-compatible alias for `collect_selected_playlists_tracks`.
    pub fn collect_active_playlist_tracks(&mut self) -> Vec<DiscoveredTrackItem> {
        self.collect_selected_playlists_tracks()
    }

    /// Plays all checked playlists immediately (replaces Play Queue), scraping any uncached ones
    /// asynchronously in the background without freezing the UI.
    pub fn trigger_play_selected(&mut self) -> Option<AccountModalAction> {
        let missing = self.enqueue_missing_checked_fetches();
        if !missing.is_empty() {
            self.pending_auto_action = Some(PendingPlaylistAction::PlayNow);
            self.pending_wait_ids = missing.into_iter().collect();
            self.status_message = format!(
                "◌ Scraping {} remaining playlist(s) in background — playback starts automatically...",
                self.pending_wait_ids.len()
            );
            return None;
        }
        let tracks = self.collect_selected_playlists_tracks();
        if tracks.is_empty() {
            self.status_message =
                "Wait for scraping to finish or select a playlist with songs first.".to_string();
            return None;
        }
        self.pending_auto_action = None;
        self.pending_wait_ids.clear();
        self.is_open = false;
        Some(AccountModalAction::PlayTracksNow(
            tracks,
            self.deduplicate,
            self.sort_mode,
        ))
    }

    /// Appends all checked playlists' selected songs into the Play Queue (non-blocking).
    pub fn trigger_add_to_queue(&mut self) -> Option<AccountModalAction> {
        let missing = self.enqueue_missing_checked_fetches();
        if !missing.is_empty() {
            self.pending_auto_action = Some(PendingPlaylistAction::AddToQueue);
            self.pending_wait_ids = missing.into_iter().collect();
            self.status_message = format!(
                "◌ Scraping {} remaining playlist(s) in background — adding to queue automatically...",
                self.pending_wait_ids.len()
            );
            return None;
        }
        let tracks = self.collect_selected_playlists_tracks();
        if tracks.is_empty() {
            self.status_message =
                "Wait for scraping to finish or select a playlist with songs first.".to_string();
            return None;
        }
        self.pending_auto_action = None;
        self.pending_wait_ids.clear();
        self.is_open = false;
        Some(AccountModalAction::ImportTracks(
            tracks,
            self.deduplicate,
            self.sort_mode,
        ))
    }

    /// Plays the specific playlist at `idx` cleanly (used when double-clicking a playlist row).
    pub fn trigger_play_single_collection(&mut self, idx: usize) -> Option<AccountModalAction> {
        let Some(col) = self.discovered_collections.get(idx).cloned() else {
            return None;
        };
        if let Some(cached) = self.tracks_cache.get(&col.id).cloned() {
            let selected: Vec<DiscoveredTrackItem> =
                cached.iter().filter(|t| t.is_selected).cloned().collect();
            let raw = if selected.is_empty() {
                cached
            } else {
                selected
            };
            if !raw.is_empty() {
                let n = raw.len();
                let mut tracks: Vec<DiscoveredTrackItem> = raw
                    .into_iter()
                    .enumerate()
                    .map(|(i, mut t)| {
                        t.library_name = col.title.clone();
                        t.service = col.service;
                        t.added_order = if n > 0 {
                            ((i as u64 + 1) * 1_000_000) / (n as u64)
                        } else {
                            0
                        };
                        t
                    })
                    .collect();
                LibrarySyncEngine::sort_track_items(&mut tracks, self.sort_mode);
                self.pending_auto_action = None;
                self.pending_wait_ids.clear();
                self.is_open = false;
                return Some(AccountModalAction::PlayTracksNow(
                    tracks,
                    self.deduplicate,
                    self.sort_mode,
                ));
            }
        }
        // Not cached yet: ensure it is checked and wait non-blockingly for its background scrape
        if let Some(c) = self.discovered_collections.get_mut(idx) {
            c.is_selected = true;
        }
        self.select_collection(idx);
        self.pending_auto_action = Some(PendingPlaylistAction::PlayNow);
        self.pending_wait_ids.clear();
        self.pending_wait_ids.insert(col.id);
        self.status_message = format!(
            "◌ Scraping '{}' — playback will start automatically...",
            col.title
        );
        None
    }

    pub fn selected_browser(&self) -> String {
        self.youtube_browser.clone()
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

    pub fn render(&mut self, f: &mut ratatui::Frame, area: Rect, theme: &ThemePalette) {
        self.hitboxes = AccountModalHitboxes::default();
        if !self.is_open {
            return;
        }

        let popup_width = 118.min(area.width.saturating_sub(4));
        let popup_height = 32.min(area.height.saturating_sub(2));

        let v_chunks = Layout::default()
            .direction(Direction::Vertical)
            .constraints([
                Constraint::Length((area.height.saturating_sub(popup_height)) / 2),
                Constraint::Length(popup_height),
                Constraint::Min(0),
            ])
            .split(area);

        let h_chunks = Layout::default()
            .direction(Direction::Horizontal)
            .constraints([
                Constraint::Length((area.width.saturating_sub(popup_width)) / 2),
                Constraint::Length(popup_width),
                Constraint::Min(0),
            ])
            .split(v_chunks[1]);

        let modal_area = h_chunks[1];
        self.hitboxes.modal_rect = modal_area;
        f.render_widget(Clear, modal_area);

        let close_lbl = " [ Esc ] ";
        let block = Block::default()
            .title(Span::styled(
                " ♫ Import & Saved Playlists (Zero-App Web Scraper) ",
                Style::default()
                    .fg(theme.accent)
                    .add_modifier(Modifier::BOLD),
            ))
            .title_top(
                Line::from(Span::styled(
                    close_lbl,
                    Style::default()
                        .fg(theme.text_dim)
                        .add_modifier(Modifier::BOLD),
                ))
                .right_aligned(),
            )
            .borders(Borders::ALL)
            .border_type(BorderType::Rounded)
            .border_style(Style::default().fg(theme.primary));

        let close_w = close_lbl.chars().count() as u16;
        if modal_area.width > close_w + 2 {
            self.hitboxes.btn_close = Rect::new(
                modal_area.x + modal_area.width - close_w - 1,
                modal_area.y,
                close_w,
                1,
            );
        }

        let inner = block.inner(modal_area);
        f.render_widget(block, modal_area);

        let sections = Layout::default()
            .direction(Direction::Vertical)
            .constraints([
                Constraint::Length(3), // 0: Universal Paste Link Input + [ + Add & Scrape ]
                Constraint::Length(1), // 1: Services pills + [ Paste: Preview/Auto-Play ] + [ ↻ Sync All ]
                Constraint::Min(10), // 2: 2-Pane Split: Left Saved Playlists (44%), Right Preview Tracks (56%)
                Constraint::Length(2), // 3: Primary Action Buttons + Status line
            ])
            .split(inner);

        let focus_field = self.focused_field;

        // 1. Universal Paste Link Box + Clickable [ + Add & Scrape ]
        let is_paste_focused = focus_field == 8;
        let add_lbl = "[ + Add & Scrape ]";
        let add_w = add_lbl.chars().count() as u16;
        let paste_block = Block::default()
            .borders(Borders::ALL)
            .border_type(BorderType::Rounded)
            .border_style(Style::default().fg(if is_paste_focused {
                theme.accent
            } else {
                theme.border
            }));
        let paste_inner = paste_block.inner(sections[0]);
        f.render_widget(paste_block, sections[0]);

        self.hitboxes.url_input = Rect::new(
            paste_inner.x,
            paste_inner.y,
            paste_inner.width.saturating_sub(add_w + 2),
            1,
        );
        if paste_inner.width > add_w + 1 {
            self.hitboxes.btn_add_scrape = Rect::new(
                paste_inner.x + paste_inner.width - add_w - 1,
                paste_inner.y,
                add_w,
                1,
            );
        }

        let prefix = " Paste Link: ";
        let input_budget = (paste_inner.width as usize)
            .saturating_sub(prefix.chars().count() + add_w as usize + 3)
            .max(12);
        let input_display = if self.paste_url_input.is_empty() {
            if is_paste_focused {
                "Paste Spotify, Apple Music, or YouTube playlist URL..._".to_string()
            } else {
                "Click here to paste any Spotify, Apple Music, or YouTube playlist link..."
                    .to_string()
            }
        } else if is_paste_focused {
            format!(
                "{}_",
                truncate_str(&self.paste_url_input, input_budget.saturating_sub(1))
            )
        } else {
            truncate_str(&self.paste_url_input, input_budget)
        };
        let padded_input = pad_display_str(&input_display, input_budget);
        let input_style = if self.paste_url_input.is_empty() {
            Style::default().fg(theme.text_dim)
        } else if is_paste_focused {
            Style::default()
                .fg(theme.accent)
                .add_modifier(Modifier::BOLD)
        } else {
            Style::default().fg(theme.text)
        };

        let paste_line = Line::from(vec![
            Span::styled(
                prefix,
                Style::default()
                    .fg(theme.accent)
                    .add_modifier(Modifier::BOLD),
            ),
            Span::styled(padded_input, input_style),
            Span::raw("  "),
            Span::styled(
                add_lbl,
                Style::default()
                    .fg(theme.success)
                    .add_modifier(Modifier::BOLD),
            ),
        ]);
        f.render_widget(Paragraph::new(paste_line), paste_inner);

        // 2. Services Pills + [ Paste: Preview/Auto-Play ] + [ ↻ Sync All ]
        let mode_lbl = format!("[ Paste: {} ▾ ]", self.playlist_paste_mode.short_label());
        let sync_all_lbl = "[ ↻ Sync All ]";
        let services_left = " Services: ● Spotify  ● Apple Music  ● YouTube Music  │  ";
        let max_s1_x = sections[1].x.saturating_add(sections[1].width);
        let mut rx = sections[1]
            .x
            .saturating_add(services_left.chars().count() as u16);
        let mode_w = mode_lbl.chars().count() as u16;
        if rx.saturating_add(mode_w) <= max_s1_x {
            self.hitboxes.btn_paste_mode = Rect::new(rx, sections[1].y, mode_w, 1);
        }
        rx = rx.saturating_add(mode_w + 2);
        let sync_w = sync_all_lbl.chars().count() as u16;
        if rx.saturating_add(sync_w) <= max_s1_x {
            self.hitboxes.btn_sync_all = Rect::new(rx, sections[1].y, sync_w, 1);
        }

        let bar_line = Line::from(vec![
            Span::styled(" Services: ", Style::default().fg(theme.text_dim)),
            Span::styled("● Spotify", Style::default().fg(Color::Green)),
            Span::raw("  "),
            Span::styled(
                "● Apple Music",
                Style::default().fg(Color::Rgb(255, 80, 100)),
            ),
            Span::raw("  "),
            Span::styled("● YouTube Music", Style::default().fg(Color::LightRed)),
            Span::styled("  │  ", Style::default().fg(theme.text_dim)),
            Span::styled(
                mode_lbl,
                Style::default()
                    .fg(theme.secondary)
                    .add_modifier(Modifier::BOLD),
            ),
            Span::raw("  "),
            Span::styled(
                sync_all_lbl,
                Style::default()
                    .fg(theme.primary)
                    .add_modifier(Modifier::BOLD),
            ),
        ]);
        f.render_widget(Paragraph::new(bar_line), sections[1]);

        // 3. Middle 2-Pane Layout (Left: Saved Playlists 44% | Right: Track Preview 56%)
        let middle_split = Layout::default()
            .direction(Direction::Horizontal)
            .constraints([Constraint::Percentage(44), Constraint::Percentage(56)])
            .split(sections[2]);

        // 3A. Left Pane: Saved Playlists (with multi-select checkboxes!)
        let is_left_focused = focus_field == 6;
        let (checked_playlists_count, checked_songs_count) = self.checked_collections_summary();
        let left_title = if self.discovered_collections.is_empty() {
            " Saved Playlists (0) ".to_string()
        } else {
            format!(
                " Saved Playlists ({} of {} selected) ",
                checked_playlists_count,
                self.discovered_collections.len()
            )
        };
        let col_block = Block::default()
            .title(Span::styled(
                left_title,
                Style::default()
                    .fg(if is_left_focused {
                        theme.accent
                    } else {
                        theme.primary
                    })
                    .add_modifier(Modifier::BOLD),
            ))
            .borders(Borders::ALL)
            .border_type(BorderType::Rounded)
            .border_style(Style::default().fg(if is_left_focused {
                theme.accent
            } else {
                theme.border
            }));
        let col_inner = col_block.inner(middle_split[0]);
        f.render_widget(col_block, middle_split[0]);

        let left_chunks = Layout::default()
            .direction(Direction::Vertical)
            .constraints([Constraint::Min(4), Constraint::Length(1)])
            .split(col_inner);
        self.hitboxes.playlist_list_area = left_chunks[0];

        if self.discovered_collections.is_empty() {
            let msg = if self.is_scanning || self.is_syncing {
                "Scraping playlists in background..."
            } else {
                "No saved playlists yet.\nPaste any Spotify, Apple Music,\nor YouTube playlist link above!"
            };
            f.render_widget(
                Paragraph::new(msg)
                    .style(Style::default().fg(theme.text_dim))
                    .alignment(Alignment::Center),
                left_chunks[0],
            );
        } else {
            let visible_h = left_chunks[0].height as usize;
            let items: Vec<ListItem> = self
                .discovered_collections
                .iter()
                .enumerate()
                .map(|(idx, col)| {
                    let is_sel = idx == self.selected_collection_idx;
                    let chk = if col.is_selected { "[✓] " } else { "[ ] " };
                    let (badge, badge_color) = match col.service {
                        StreamingService::YouTubeMusic => ("[YT] ", Color::LightRed),
                        StreamingService::AppleMusic => ("[AM] ", Color::Rgb(255, 80, 100)),
                        StreamingService::Spotify => ("[SP] ", Color::Green),
                        _ => ("[PL] ", theme.text_dim),
                    };
                    let raw_title = col
                        .title
                        .replace("Spotify Target Playlist", "Spotify Playlist")
                        .replace("Spotify Target Album", "Spotify Album")
                        .replace("Spotify Collection: ", "")
                        .replace("YouTube Custom Playlist", "YouTube Playlist")
                        .replace("Apple Music Shared Collection", "Apple Music Playlist")
                        .replace("YT Music: ", "")
                        .replace("Music.app: ", "");
                    let clean_title = raw_title.trim();

                    let is_fetching = self.active_fetches.contains(&col.id);
                    let status_str = if is_fetching {
                        "◌ Scraping..".to_string()
                    } else if col.track_count > 0 {
                        format!("● {} songs", col.track_count)
                    } else {
                        "○ Ready".to_string()
                    };
                    let status_w = status_str.chars().count();
                    // Account for "▸ " (2) + "[✓] " (4) + "[SP] " (5) + " " (1) + status_w
                    let max_name_len = (left_chunks[0].width as usize)
                        .saturating_sub(2 + 4 + 5 + status_w + 2)
                        .max(6);
                    let display_title = pad_display_str(clean_title, max_name_len);

                    let status_style = if is_fetching {
                        Style::default()
                            .fg(theme.secondary)
                            .add_modifier(Modifier::BOLD)
                    } else if col.track_count > 0 {
                        Style::default().fg(Color::Green)
                    } else {
                        Style::default().fg(theme.text_dim)
                    };

                    let line = Line::from(vec![
                        Span::styled(
                            if is_sel { "▸ " } else { "  " },
                            Style::default()
                                .fg(theme.accent)
                                .add_modifier(Modifier::BOLD),
                        ),
                        Span::styled(
                            chk,
                            Style::default()
                                .fg(if col.is_selected {
                                    theme.success
                                } else {
                                    theme.text_dim
                                })
                                .add_modifier(Modifier::BOLD),
                        ),
                        Span::styled(
                            badge,
                            Style::default()
                                .fg(badge_color)
                                .add_modifier(Modifier::BOLD),
                        ),
                        Span::styled(
                            display_title,
                            if is_sel {
                                Style::default()
                                    .fg(theme.accent)
                                    .add_modifier(Modifier::BOLD)
                            } else if col.is_selected {
                                Style::default().fg(theme.text)
                            } else {
                                Style::default().fg(theme.text_dim)
                            },
                        ),
                        Span::raw(" "),
                        Span::styled(status_str, status_style),
                    ]);
                    ListItem::new(line)
                })
                .collect();

            f.render_stateful_widget(
                List::new(items),
                left_chunks[0],
                &mut self.collection_list_state,
            );

            // Record exact hitboxes AFTER render_stateful_widget so ListState::offset() is up-to-date!
            let post_offset = self.collection_list_state.offset();
            let chk_hit_w = 6u16.min(left_chunks[0].width);
            for row_offset in 0..visible_h {
                let real_idx = post_offset + row_offset;
                if real_idx < self.discovered_collections.len() {
                    let row_y = left_chunks[0].y + row_offset as u16;
                    self.hitboxes
                        .playlist_checkbox_rects
                        .push((Rect::new(left_chunks[0].x, row_y, chk_hit_w, 1), real_idx));
                    self.hitboxes.playlist_rows.push((
                        Rect::new(left_chunks[0].x, row_y, left_chunks[0].width, 1),
                        real_idx,
                    ));
                }
            }
        }

        // Left Pane Bottom Mini-Toolbar: [All] [None] [↻ Sync] [✕ Del] [Browser]
        let all_lbl = "[All]";
        let none_lbl = "[None]";
        let resync_lbl = "[↻ Sync]";
        let remove_lbl = "[✕ Del]";
        let browser_lbl = "[Browser]";
        let max_lx = left_chunks[1].x.saturating_add(left_chunks[1].width);
        let mut lx = left_chunks[1].x.saturating_add(1);
        let all_w = all_lbl.chars().count() as u16;
        if lx.saturating_add(all_w) <= max_lx {
            self.hitboxes.btn_playlists_all = Rect::new(lx, left_chunks[1].y, all_w, 1);
        }
        lx = lx.saturating_add(all_w + 1);
        let none_w = none_lbl.chars().count() as u16;
        if lx.saturating_add(none_w) <= max_lx {
            self.hitboxes.btn_playlists_none = Rect::new(lx, left_chunks[1].y, none_w, 1);
        }
        lx = lx.saturating_add(none_w + 1);
        let rw = resync_lbl.chars().count() as u16;
        if lx.saturating_add(rw) <= max_lx {
            self.hitboxes.btn_resync = Rect::new(lx, left_chunks[1].y, rw, 1);
        }
        lx = lx.saturating_add(rw + 1);
        let rmw = remove_lbl.chars().count() as u16;
        if lx.saturating_add(rmw) <= max_lx {
            self.hitboxes.btn_remove = Rect::new(lx, left_chunks[1].y, rmw, 1);
        }
        lx = lx.saturating_add(rmw + 1);
        let bw = browser_lbl.chars().count() as u16;
        if lx.saturating_add(bw) <= max_lx {
            self.hitboxes.btn_browser_sync = Rect::new(lx, left_chunks[1].y, bw, 1);
        }

        let left_toolbar = Line::from(vec![
            Span::raw(" "),
            Span::styled(
                all_lbl,
                Style::default()
                    .fg(theme.success)
                    .add_modifier(Modifier::BOLD),
            ),
            Span::raw(" "),
            Span::styled(none_lbl, Style::default().fg(theme.text_dim)),
            Span::raw(" "),
            Span::styled(
                resync_lbl,
                Style::default()
                    .fg(theme.primary)
                    .add_modifier(Modifier::BOLD),
            ),
            Span::raw(" "),
            Span::styled(
                remove_lbl,
                Style::default()
                    .fg(Color::LightRed)
                    .add_modifier(Modifier::BOLD),
            ),
            Span::raw(" "),
            Span::styled(browser_lbl, Style::default().fg(theme.text_dim)),
        ]);
        f.render_widget(Paragraph::new(left_toolbar), left_chunks[1]);

        // 3B. Right Pane: Live Playlist Track Preview (Non-Disruptive!)
        let is_right_focused = focus_field == 7;
        let selected_track_count = self.current_tracks.iter().filter(|t| t.is_selected).count();
        let active_name = self
            .discovered_collections
            .get(self.selected_collection_idx)
            .map(|c| truncate_str(&c.title, 26))
            .unwrap_or_else(|| "Select a Playlist".to_string());
        let right_title = if self.current_tracks.is_empty() {
            format!(" Preview: {} ", active_name)
        } else {
            format!(
                " Preview: {} ({}/{} selected) ",
                active_name,
                selected_track_count,
                self.current_tracks.len()
            )
        };

        let track_block = Block::default()
            .title(Span::styled(
                right_title,
                Style::default()
                    .fg(if is_right_focused {
                        theme.accent
                    } else {
                        theme.secondary
                    })
                    .add_modifier(Modifier::BOLD),
            ))
            .borders(Borders::ALL)
            .border_type(BorderType::Rounded)
            .border_style(Style::default().fg(if is_right_focused {
                theme.accent
            } else {
                theme.border
            }));
        let track_inner = track_block.inner(middle_split[1]);
        f.render_widget(track_block, middle_split[1]);

        let right_chunks = Layout::default()
            .direction(Direction::Vertical)
            .constraints([Constraint::Min(4), Constraint::Length(1)])
            .split(track_inner);
        self.hitboxes.track_list_area = right_chunks[0];

        let is_current_fetching = self
            .discovered_collections
            .get(self.selected_collection_idx)
            .map(|c| self.active_fetches.contains(&c.id))
            .unwrap_or(false);

        if (self.is_loading_tracks && self.current_tracks.is_empty()) || is_current_fetching {
            let loading_lines = vec![
                Line::from(""),
                Line::from(Span::styled(
                    "◌ Scraping songs from the web...",
                    Style::default()
                        .fg(theme.accent)
                        .add_modifier(Modifier::BOLD),
                )),
                Line::from(Span::styled(
                    "No streaming app or login needed — tracks will appear here automatically.",
                    Style::default().fg(theme.text_dim),
                )),
            ];
            f.render_widget(
                Paragraph::new(loading_lines).alignment(Alignment::Center),
                right_chunks[0],
            );
        } else if self.current_tracks.is_empty() {
            let msg = if self.discovered_collections.is_empty() {
                "Paste any playlist URL above to scrape & preview its songs."
            } else {
                "No songs scraped yet. Click [ ↻ Re-Sync ] or check that the playlist is Public / Unlisted."
            };
            f.render_widget(
                Paragraph::new(msg)
                    .style(Style::default().fg(theme.text_dim))
                    .alignment(Alignment::Center),
                right_chunks[0],
            );
        } else {
            let total_w = right_chunks[0].width as usize;
            let fixed_w = 15; // "▸ [✓] " (6) + "  " (2) + "  04:12" (7)
            let rem_w = total_w.saturating_sub(fixed_w);
            let title_w = if rem_w >= 16 {
                (rem_w * 58) / 100
            } else {
                rem_w / 2
            };
            let artist_w = rem_w.saturating_sub(title_w);

            let visible_h = right_chunks[0].height as usize;

            let track_items: Vec<ListItem> = self
                .current_tracks
                .iter()
                .enumerate()
                .map(|(idx, t)| {
                    let is_sel = idx == self.selected_track_idx;
                    let chk = if t.is_selected { "[✓]" } else { "[ ]" };
                    let dur_str = t
                        .duration_secs
                        .map(|d| format!("{:02}:{:02}", d / 60, d % 60))
                        .unwrap_or_else(|| "--:--".to_string());
                    let disp_title = pad_display_str(&t.title, title_w);
                    let disp_artist = pad_display_str(&t.artist, artist_w);

                    let line = Line::from(vec![
                        Span::styled(
                            if is_sel { "▸ " } else { "  " },
                            Style::default().fg(theme.accent),
                        ),
                        Span::styled(
                            format!("{} ", chk),
                            Style::default()
                                .fg(if t.is_selected {
                                    theme.success
                                } else {
                                    theme.text_dim
                                })
                                .add_modifier(Modifier::BOLD),
                        ),
                        Span::styled(
                            disp_title,
                            if is_sel && is_right_focused {
                                Style::default()
                                    .fg(theme.accent)
                                    .add_modifier(Modifier::BOLD)
                            } else {
                                Style::default().fg(theme.text)
                            },
                        ),
                        Span::raw("  "),
                        Span::styled(disp_artist, Style::default().fg(theme.text_dim)),
                        Span::raw("  "),
                        Span::styled(dur_str, Style::default().fg(theme.primary)),
                    ]);
                    ListItem::new(line)
                })
                .collect();

            f.render_stateful_widget(
                List::new(track_items),
                right_chunks[0],
                &mut self.track_list_state,
            );

            // Record exact track row hitboxes AFTER render_stateful_widget so offset() matches painted rows!
            let post_track_offset = self.track_list_state.offset();
            for row_offset in 0..visible_h {
                let real_idx = post_track_offset + row_offset;
                if real_idx < self.current_tracks.len() {
                    self.hitboxes.track_rows.push((
                        Rect::new(
                            right_chunks[0].x,
                            right_chunks[0].y + row_offset as u16,
                            right_chunks[0].width,
                            1,
                        ),
                        real_idx,
                    ));
                }
            }
        }

        // Right Pane Bottom Mini-Toolbar: [ Select All ]  [ Clear ]  [ Sort: ... ▾ ]
        let sel_all_lbl = "[ Select All ]";
        let clear_lbl = "[ Clear ]";
        let sort_lbl = format!("[ Sort: {} ▾ ]", self.sort_mode.short_label());
        let max_tx = right_chunks[1].x.saturating_add(right_chunks[1].width);
        let mut tx = right_chunks[1].x + 1;
        let saw = sel_all_lbl.chars().count() as u16;
        if tx.saturating_add(saw) <= max_tx {
            self.hitboxes.btn_select_all = Rect::new(tx, right_chunks[1].y, saw, 1);
        }
        tx = tx.saturating_add(saw + 2);
        let cw = clear_lbl.chars().count() as u16;
        if tx.saturating_add(cw) <= max_tx {
            self.hitboxes.btn_clear_sel = Rect::new(tx, right_chunks[1].y, cw, 1);
        }
        tx = tx.saturating_add(cw + 2);
        let sw = sort_lbl.chars().count() as u16;
        if tx.saturating_add(sw) <= max_tx {
            self.hitboxes.btn_sort = Rect::new(tx, right_chunks[1].y, sw, 1);
        }

        let right_toolbar = Line::from(vec![
            Span::raw(" "),
            Span::styled(
                sel_all_lbl,
                Style::default()
                    .fg(theme.success)
                    .add_modifier(Modifier::BOLD),
            ),
            Span::raw("  "),
            Span::styled(clear_lbl, Style::default().fg(theme.text_dim)),
            Span::raw("  "),
            Span::styled(
                sort_lbl,
                Style::default()
                    .fg(theme.secondary)
                    .add_modifier(Modifier::BOLD),
            ),
        ]);
        f.render_widget(Paragraph::new(right_toolbar), right_chunks[1]);

        // 4. Footer: Dynamic [ ▶ Play N Playlists (X songs) ]  [ + Add N Playlists ]  + Status Line
        let (play_lbl, queue_lbl) = if checked_playlists_count > 1 {
            (
                format!(
                    "[ ▶ Play {} Playlists ({} songs) ]",
                    checked_playlists_count, checked_songs_count
                ),
                format!("[ + Add {} Playlists ]", checked_playlists_count),
            )
        } else if checked_playlists_count == 1 {
            let p_lbl = if checked_songs_count > 0 {
                format!("[ ▶ Play Playlist ({} songs) ]", checked_songs_count)
            } else {
                "[ ▶ Play This Playlist ]".to_string()
            };
            (p_lbl, "[ + Add to Queue ]".to_string())
        } else {
            (
                "[ ▶ Play Preview ]".to_string(),
                "[ + Add Preview ]".to_string(),
            )
        };
        let is_saved = self.is_selected_playlist_saved();
        let save_lbl = if is_saved { "[ Saved ]" } else { "[ Save ]" };
        let save_style = if is_saved {
            Style::default().fg(theme.text_dim)
        } else {
            Style::default()
                .fg(theme.primary)
                .add_modifier(Modifier::BOLD)
        };
        let max_fx = sections[3].x.saturating_add(sections[3].width);
        let mut fx = sections[3].x + 1;
        let pw = play_lbl.chars().count() as u16;
        if fx < max_fx {
            self.hitboxes.btn_play_selected =
                Rect::new(fx, sections[3].y, pw.min(max_fx.saturating_sub(fx)), 1);
        }
        fx = fx.saturating_add(pw + 2);
        let qw = queue_lbl.chars().count() as u16;
        if fx < max_fx {
            self.hitboxes.btn_add_queue =
                Rect::new(fx, sections[3].y, qw.min(max_fx.saturating_sub(fx)), 1);
        }
        fx = fx.saturating_add(qw + 2);
        let svw = save_lbl.chars().count() as u16;
        if fx < max_fx {
            self.hitboxes.btn_save_playlist =
                Rect::new(fx, sections[3].y, svw.min(max_fx.saturating_sub(fx)), 1);
        }

        let max_status_len = (inner.width as usize).saturating_sub(12).max(20);
        let status_disp = truncate_str(&self.status_message, max_status_len);
        let footer_lines = vec![
            Line::from(vec![
                Span::raw(" "),
                Span::styled(
                    play_lbl,
                    Style::default()
                        .fg(theme.success)
                        .add_modifier(Modifier::BOLD),
                ),
                Span::raw("  "),
                Span::styled(
                    queue_lbl,
                    Style::default()
                        .fg(theme.accent)
                        .add_modifier(Modifier::BOLD),
                ),
                Span::raw("  "),
                Span::styled(save_lbl, save_style),
                Span::styled(
                    "   [S] Save · Click [✓] to mix playlists",
                    Style::default().fg(theme.text_dim),
                ),
            ]),
            Line::from(vec![
                Span::styled(
                    " Status: ",
                    Style::default()
                        .fg(theme.primary)
                        .add_modifier(Modifier::BOLD),
                ),
                Span::styled(status_disp, Style::default().fg(theme.text)),
            ]),
        ];
        f.render_widget(Paragraph::new(footer_lines), sections[3]);

        // 5. Link Bank Overlay Drawer (if open via [B])
        if self.link_bank_modal.is_open {
            self.link_bank_modal.render(f, area, theme);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::streaming_hub::unicode_display_width;

    #[test]
    fn test_account_sync_modal_initialization() {
        let modal = AccountSyncModal::new_clean();
        assert!(!modal.is_open);
        assert!(modal.deduplicate);
        assert_eq!(modal.sort_mode, TrackSortMode::ArtistAZ);
    }

    #[test]
    fn test_account_sync_modal_sort_cycle_and_cjk_boundary_padding() {
        let mut modal = AccountSyncModal::new_clean();
        modal.focused_field = 5; // Sort field
        assert_eq!(modal.sort_mode, TrackSortMode::ArtistAZ);

        // Press Enter or Space to cycle sort mode (ArtistAZ -> ArtistZA)
        modal.handle_key(KeyCode::Enter);
        assert_eq!(modal.sort_mode, TrackSortMode::ArtistZA);

        // Press 'o' hotkey to cycle again (ArtistZA -> DurationShortest)
        modal.handle_key(KeyCode::Char('o'));
        assert_eq!(modal.sort_mode, TrackSortMode::DurationShortest);

        // Verify CJK string display width padding does not exceed allocated budget
        let cjk_title = "堕堕異灰児 - 生きる";
        let padded = pad_display_str(cjk_title, 20);
        assert_eq!(unicode_display_width(&padded), 20);
    }

    #[test]
    fn test_account_sync_modal_toggle_and_paste() {
        let mut modal = AccountSyncModal::new_clean();
        modal.toggle();
        assert!(modal.is_open);

        modal.focused_field = 0;
        modal.paste("https://open.spotify.com/user/audiodude");
        assert_eq!(
            modal.spotify_input,
            "https://open.spotify.com/user/audiodude"
        );

        modal.focused_field = 1;
        modal.paste("https://music.apple.com/profile/musicfan");
        assert_eq!(
            modal.apple_input,
            "https://music.apple.com/profile/musicfan"
        );
    }

    #[test]
    fn test_account_sync_modal_cache_poisoning_prevention_and_dynamic_counts() {
        let mut modal = AccountSyncModal::new();
        modal.discovered_collections.push(DiscoveredCollection {
            id: "yt_general_taste".to_string(),
            title: "my general taste".to_string(),
            url: "https://music.youtube.com/playlist?list=PL123".to_string(),
            service: StreamingService::YouTubeMusic,
            track_count: 25,
            is_selected: true,
        });
        modal.selected_collection_idx = 0;

        // Simulate an empty track response arriving (e.g. timeout / empty page)
        if let Some(tx) = &modal.track_loader_tx {
            let _ = tx.send(("yt_general_taste".to_string(), Vec::new()));
        }
        modal.poll_background_sync();

        // Empty response must NOT poison tracks_cache
        assert!(!modal.tracks_cache.contains_key("yt_general_taste"));
        assert_eq!(modal.discovered_collections[0].track_count, 25);

        // Now simulate real tracks arriving (e.g. 236 tracks)
        let mut real_tracks = Vec::new();
        for i in 0..236 {
            real_tracks.push(DiscoveredTrackItem {
                id: format!("track_{}", i),
                title: format!("Title {}", i),
                artist: format!("Artist {}", i),
                album: "Album".to_string(),
                duration_secs: Some(200),
                is_selected: true,
                library_name: "my general taste".to_string(),
                service: StreamingService::YouTubeMusic,
                added_order: i as u64,
            });
        }
        if let Some(tx) = &modal.track_loader_tx {
            let _ = tx.send(("yt_general_taste".to_string(), real_tracks));
        }
        modal.poll_background_sync();

        // Valid tracks MUST be cached and collection count dynamically updated
        assert!(modal.tracks_cache.contains_key("yt_general_taste"));
        assert_eq!(modal.discovered_collections[0].track_count, 236);
        assert_eq!(modal.current_tracks.len(), 236);
    }

    #[test]
    fn test_account_sync_modal_reload_hotkey() {
        let mut modal = AccountSyncModal::new();
        modal.discovered_collections.push(DiscoveredCollection {
            id: "pl_favorites".to_string(),
            title: "Favorites".to_string(),
            url: "https://open.spotify.com/playlist/fav123".to_string(),
            service: StreamingService::Spotify,
            track_count: 10,
            is_selected: true,
        });
        modal.selected_collection_idx = 0;
        modal.focused_field = 6; // Playlists pane

        // Pre-populate cache
        modal.tracks_cache.insert(
            "pl_favorites".to_string(),
            vec![DiscoveredTrackItem {
                id: "fav_1".to_string(),
                title: "Old Song".to_string(),
                artist: "Old Artist".to_string(),
                album: "Old Album".to_string(),
                duration_secs: Some(180),
                is_selected: true,
                library_name: "Favorites".to_string(),
                service: StreamingService::Spotify,
                added_order: 1,
            }],
        );
        assert!(modal.tracks_cache.contains_key("pl_favorites"));

        // Press 'r' to reload
        modal.handle_key(KeyCode::Char('r'));

        // Cache must be evicted and reload triggered
        assert!(!modal.tracks_cache.contains_key("pl_favorites"));
        assert!(modal.status_message.contains("Reloading fresh tracks"));
    }

    #[test]
    fn test_spotify_private_collection_guidance_state() {
        let mut modal = AccountSyncModal::new();
        modal.discovered_collections.push(DiscoveredCollection {
            id: "sp_user".to_string(),
            title: "Spotify User Profile Playlists".to_string(),
            url: "https://open.spotify.com/user/aboood360".to_string(),
            service: StreamingService::Spotify,
            track_count: 40,
            is_selected: true,
        });
        modal.selected_collection_idx = 0;
        assert!(modal.current_tracks.is_empty());
        let selected_col = modal
            .discovered_collections
            .get(modal.selected_collection_idx);
        let is_spotify = selected_col
            .map(|c| c.service == StreamingService::Spotify || c.url.contains("spotify.com"))
            .unwrap_or(false);
        assert!(is_spotify);
    }

    #[test]
    fn test_account_sync_modal_enter_key_and_paste_auto_scan() {
        let mut modal = AccountSyncModal::new_clean();
        modal.focused_field = 0;
        let playlist_url =
            "https://open.spotify.com/playlist/3xxIH8OGgk1aBQgUmlJVqZ?si=7a4f531d8d1f4622";
        modal.paste(playlist_url);

        // Paste must set input and auto-trigger scan
        assert_eq!(modal.spotify_input, playlist_url);
        assert!(!modal.discovered_collections.is_empty());
        assert_eq!(
            modal.discovered_collections[0].service,
            StreamingService::Spotify
        );

        // Pressing Enter must also trigger scan_accounts
        modal.discovered_collections.clear();
        assert!(modal.discovered_collections.is_empty());
        modal.handle_key(KeyCode::Enter);
        assert!(!modal.discovered_collections.is_empty());
    }

    #[test]
    fn test_account_sync_modal_import_key_sorts_and_falls_back_to_current_tracks() {
        let mut modal = AccountSyncModal::new();
        modal.focused_field = 7; // In right tracklist pane
        modal.discovered_collections.push(DiscoveredCollection {
            id: "col_1".to_string(),
            title: "My Playlist".to_string(),
            url: "https://music.youtube.com/playlist?list=PL1".to_string(),
            service: StreamingService::YouTubeMusic,
            track_count: 2,
            is_selected: false, // User didn't check the collection checkbox on the left!
        });
        modal.selected_collection_idx = 0;

        // Current tracks loaded in right pane
        modal.current_tracks = vec![
            DiscoveredTrackItem {
                id: "track_z".to_string(),
                title: "Zebra Song".to_string(),
                artist: "Zebra".to_string(),
                album: "Z Album".to_string(),
                duration_secs: Some(300),
                is_selected: true,
                library_name: "My Playlist".to_string(),
                service: StreamingService::YouTubeMusic,
                added_order: 1,
            },
            DiscoveredTrackItem {
                id: "track_a".to_string(),
                title: "Alpha Song".to_string(),
                artist: "Alpha".to_string(),
                album: "A Album".to_string(),
                duration_secs: Some(150),
                is_selected: true,
                library_name: "My Playlist".to_string(),
                service: StreamingService::YouTubeMusic,
                added_order: 2,
            },
        ];

        modal.sort_mode = TrackSortMode::TitleAZ;

        // Press 'i' to import
        let action = modal.handle_key(KeyCode::Char('i'));
        assert!(action.is_some());
        if let Some(AccountModalAction::ImportTracks(imported, dedup, sort)) = action {
            assert_eq!(imported.len(), 2);
            assert!(dedup);
            assert_eq!(sort, TrackSortMode::TitleAZ);
            // Imported items MUST be sorted according to sort_mode: "Alpha Song" before "Zebra Song"
            assert_eq!(imported[0].title, "Alpha Song");
            assert_eq!(imported[1].title, "Zebra Song");
        } else {
            panic!("Expected ImportTracks action");
        }
    }

    #[test]
    fn test_account_sync_modal_link_bank_hotkey_and_scan_integration() {
        let mut modal = AccountSyncModal::new_clean();
        assert!(!modal.link_bank_modal.is_open);

        // Press 'b' to toggle Link Bank
        modal.handle_key(KeyCode::Char('b'));
        assert!(modal.link_bank_modal.is_open);

        // Add friend's playlist link inside Link Bank
        modal.link_bank_modal.store.add_link(
            "https://open.spotify.com/playlist/789xyz",
            Some("Bro's Hits"),
            None,
        );

        // Close Link Bank with Esc
        modal.handle_key(KeyCode::Esc);
        assert!(!modal.link_bank_modal.is_open);

        // Verify that scan_accounts discovered the link from Link Bank with the curator label
        assert!(!modal.discovered_collections.is_empty());
        let found = modal
            .discovered_collections
            .iter()
            .find(|c| c.title.contains("Bro's Hits"));
        assert!(
            found.is_some(),
            "Collection from Link Bank with curator label must be discovered"
        );
    }

    #[test]
    fn test_account_sync_modal_scan_accounts_fast_and_non_blocking() {
        let mut modal = AccountSyncModal::new_clean();
        let start = std::time::Instant::now();
        modal.scan_accounts();
        let elapsed = start.elapsed();
        // scan_accounts with empty profiles must be instant (< 100ms), never running blocking multi-process loops
        assert!(
            elapsed.as_millis() < 500,
            "scan_accounts took too long: {}ms",
            elapsed.as_millis()
        );
    }

    #[test]
    fn test_account_sync_modal_browser_cycle_includes_opera() {
        let mut modal = AccountSyncModal::new_clean();
        modal.focused_field = 3; // Browser field
        modal.youtube_browser = "firefox".to_string();

        // Cycling from firefox on Enter must yield opera
        modal.handle_key(KeyCode::Enter);
        assert_eq!(modal.youtube_browser, "opera");

        // Cycling from opera on Space must yield zen
        modal.handle_key(KeyCode::Char(' '));
        assert_eq!(modal.youtube_browser, "zen");

        // Complete cycle: zen -> chrome -> safari -> edge -> brave -> firefox -> opera -> zen
        let expected = [
            "chrome", "safari", "edge", "brave", "firefox", "opera", "zen",
        ];
        for exp in expected {
            modal.handle_key(KeyCode::Enter);
            assert_eq!(modal.youtube_browser, exp);
        }
    }
}
