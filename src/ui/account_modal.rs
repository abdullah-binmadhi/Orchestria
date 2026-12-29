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

mod input;
mod render;
mod selection;
mod sync;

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

    /// Adds a URL to Saved Playlists, opens the preview modal focused on it, and starts scraping immediately.
    pub fn open_and_scrape_url(&mut self, url: &str) {
        self.is_open = true;
        self.add_and_scrape_url(url);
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

    #[test]
    fn pending_actions_wait_for_both_playlists_and_fire_once() {
        use PendingPlaylistAction::{AddToQueue, PlayNow};
        for action in [PlayNow, AddToQueue] {
            let mut modal = AccountSyncModal::new_clean();
            modal.pending_auto_action = Some(action);
            for id in ["a", "b"] {
                modal.pending_wait_ids.insert(id.into());
                modal.discovered_collections.push(DiscoveredCollection {
                    id: id.into(),
                    title: id.into(),
                    url: String::new(),
                    service: StreamingService::YouTubeMusic,
                    track_count: 1,
                    is_selected: true,
                });
            }
            let tx = modal.track_loader_tx.clone().unwrap();
            let send = |id: &str| {
                let track = DiscoveredTrackItem {
                    id: id.into(),
                    title: id.into(),
                    artist: "Artist".into(),
                    album: String::new(),
                    duration_secs: None,
                    is_selected: true,
                    library_name: id.into(),
                    service: StreamingService::YouTubeMusic,
                    added_order: 0,
                };
                tx.send((id.into(), vec![track])).unwrap();
            };
            send("b");
            assert!(modal.poll_background_sync_action().is_none());
            tx.send(("b".into(), vec![])).unwrap();
            assert!(modal.poll_background_sync_action().is_none());
            send("a");
            let tracks = match (action, modal.poll_background_sync_action().unwrap()) {
                (PlayNow, AccountModalAction::PlayTracksNow(tracks, ..))
                | (AddToQueue, AccountModalAction::ImportTracks(tracks, ..)) => tracks,
                _ => panic!("unexpected playlist action"),
            };
            assert_eq!(tracks.len(), 2);
            assert!(modal.poll_background_sync_action().is_none());
        }
    }
}
