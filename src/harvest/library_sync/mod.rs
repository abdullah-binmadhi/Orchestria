mod merge;
mod providers;

#[cfg(test)]
mod tests;

use crate::harvest::playlist_parser::StreamingService;
use serde::{Deserialize, Serialize};
use std::fs::{self, File};
use std::io::{Read, Write};
use std::path::PathBuf;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum DividerPlatformPriority {
    #[default]
    SpotifyFirst,
    AppleMusicFirst,
    YouTubeFirst,
}

impl DividerPlatformPriority {
    pub fn label(&self) -> &'static str {
        match self {
            DividerPlatformPriority::SpotifyFirst => "Spotify First (Spotify → Apple → YouTube)",
            DividerPlatformPriority::AppleMusicFirst => {
                "Apple Music First (Apple → Spotify → YouTube)"
            }
            DividerPlatformPriority::YouTubeFirst => {
                "YouTube Music First (YouTube → Spotify → Apple)"
            }
        }
    }

    pub fn short_label(&self) -> &'static str {
        match self {
            DividerPlatformPriority::SpotifyFirst => "Spotify 1st",
            DividerPlatformPriority::AppleMusicFirst => "Apple 1st",
            DividerPlatformPriority::YouTubeFirst => "YouTube 1st",
        }
    }

    pub fn next(&self) -> Self {
        match self {
            DividerPlatformPriority::SpotifyFirst => DividerPlatformPriority::AppleMusicFirst,
            DividerPlatformPriority::AppleMusicFirst => DividerPlatformPriority::YouTubeFirst,
            DividerPlatformPriority::YouTubeFirst => DividerPlatformPriority::SpotifyFirst,
        }
    }

    pub fn rank(&self, service: StreamingService) -> u8 {
        match self {
            DividerPlatformPriority::SpotifyFirst => match service {
                StreamingService::Spotify => 0,
                StreamingService::AppleMusic => 1,
                StreamingService::YouTubeMusic => 2,
                _ => 3,
            },
            DividerPlatformPriority::AppleMusicFirst => match service {
                StreamingService::AppleMusic => 0,
                StreamingService::Spotify => 1,
                StreamingService::YouTubeMusic => 2,
                _ => 3,
            },
            DividerPlatformPriority::YouTubeFirst => match service {
                StreamingService::YouTubeMusic => 0,
                StreamingService::Spotify => 1,
                StreamingService::AppleMusic => 2,
                _ => 3,
            },
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum DividerSubSort {
    #[default]
    LatestAdded,
    OldestAdded,
    ArtistAZ,
    TitleAZ,
    DurationShortest,
    DurationLongest,
}

impl DividerSubSort {
    pub fn label(&self) -> &'static str {
        match self {
            DividerSubSort::LatestAdded => "Newest to Oldest (Latest Added)",
            DividerSubSort::OldestAdded => "Oldest to Newest (Playlist Order)",
            DividerSubSort::ArtistAZ => "Artist (A - Z)",
            DividerSubSort::TitleAZ => "Title (A - Z)",
            DividerSubSort::DurationShortest => "Duration (Shortest)",
            DividerSubSort::DurationLongest => "Duration (Longest)",
        }
    }

    pub fn short_label(&self) -> &'static str {
        match self {
            DividerSubSort::LatestAdded => "Newest → Oldest",
            DividerSubSort::OldestAdded => "Oldest → Newest",
            DividerSubSort::ArtistAZ => "Artist A-Z",
            DividerSubSort::TitleAZ => "Title A-Z",
            DividerSubSort::DurationShortest => "Shortest",
            DividerSubSort::DurationLongest => "Longest",
        }
    }

    pub fn next(&self) -> Self {
        match self {
            DividerSubSort::LatestAdded => DividerSubSort::OldestAdded,
            DividerSubSort::OldestAdded => DividerSubSort::ArtistAZ,
            DividerSubSort::ArtistAZ => DividerSubSort::TitleAZ,
            DividerSubSort::TitleAZ => DividerSubSort::DurationShortest,
            DividerSubSort::DurationShortest => DividerSubSort::DurationLongest,
            DividerSubSort::DurationLongest => DividerSubSort::LatestAdded,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum TrackSortMode {
    LatestAdded,
    OldestAdded,
    TitleAZ,
    TitleZA,
    ArtistAZ,
    ArtistZA,
    DurationShortest,
    DurationLongest,
    PlatformDividers,
}

impl TrackSortMode {
    pub fn label(&self) -> &'static str {
        match self {
            TrackSortMode::LatestAdded => "Latest Added",
            TrackSortMode::OldestAdded => "Oldest Added",
            TrackSortMode::TitleAZ => "Title A-Z",
            TrackSortMode::TitleZA => "Title Z-A",
            TrackSortMode::ArtistAZ => "Artist A-Z",
            TrackSortMode::ArtistZA => "Artist Z-A",
            TrackSortMode::DurationShortest => "Duration (Shortest)",
            TrackSortMode::DurationLongest => "Duration (Longest)",
            TrackSortMode::PlatformDividers => "Platform & Library Dividers",
        }
    }

    pub fn short_label(&self) -> &'static str {
        match self {
            TrackSortMode::LatestAdded => "Latest Added",
            TrackSortMode::OldestAdded => "Oldest Added",
            TrackSortMode::TitleAZ => "Title A-Z",
            TrackSortMode::TitleZA => "Title Z-A",
            TrackSortMode::ArtistAZ => "Artist A-Z",
            TrackSortMode::ArtistZA => "Artist Z-A",
            TrackSortMode::DurationShortest => "Shortest",
            TrackSortMode::DurationLongest => "Longest",
            TrackSortMode::PlatformDividers => "Dividers",
        }
    }

    pub fn next(&self) -> Self {
        match self {
            TrackSortMode::LatestAdded => TrackSortMode::OldestAdded,
            TrackSortMode::OldestAdded => TrackSortMode::TitleAZ,
            TrackSortMode::TitleAZ => TrackSortMode::TitleZA,
            TrackSortMode::TitleZA => TrackSortMode::ArtistAZ,
            TrackSortMode::ArtistAZ => TrackSortMode::ArtistZA,
            TrackSortMode::ArtistZA => TrackSortMode::DurationShortest,
            TrackSortMode::DurationShortest => TrackSortMode::DurationLongest,
            TrackSortMode::DurationLongest => TrackSortMode::PlatformDividers,
            TrackSortMode::PlatformDividers => TrackSortMode::LatestAdded,
        }
    }
}

fn default_sort_mode() -> TrackSortMode {
    TrackSortMode::ArtistAZ
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum PlatformColorMode {
    #[default]
    None,
    Accent,
    Full,
}

impl PlatformColorMode {
    pub fn label(&self) -> &'static str {
        match self {
            PlatformColorMode::None => "None (Monochrome Theme)",
            PlatformColorMode::Accent => "Option B: Targeted Accent (Track Index)",
            PlatformColorMode::Full => "Option A: Full Row (Title & Artist)",
        }
    }

    pub fn cycle(&self) -> Self {
        match self {
            PlatformColorMode::None => PlatformColorMode::Accent,
            PlatformColorMode::Accent => PlatformColorMode::Full,
            PlatformColorMode::Full => PlatformColorMode::None,
        }
    }
}

/// Controls what happens when the user pastes a playlist link directly into Stream's Search bar.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum PlaylistPasteMode {
    /// Scrape reliably into Saved Playlists and open the Preview modal so you can
    /// browse/select which playlist or tracks to play (Option B + 1-click play).
    #[default]
    PreviewFirst,
    /// Scrape & save to Saved Playlists in background, then immediately load into
    /// the Play Queue and start playing with zero popup (Option A).
    AutoPlay,
}

impl PlaylistPasteMode {
    pub fn short_label(&self) -> &'static str {
        match self {
            PlaylistPasteMode::PreviewFirst => "Preview",
            PlaylistPasteMode::AutoPlay => "Auto-Play",
        }
    }

    pub fn description(&self) -> &'static str {
        match self {
            PlaylistPasteMode::PreviewFirst => "Scrape & preview playlists before playing",
            PlaylistPasteMode::AutoPlay => "Scrape & start playing immediately",
        }
    }

    pub fn toggle(&self) -> Self {
        match self {
            PlaylistPasteMode::PreviewFirst => PlaylistPasteMode::AutoPlay,
            PlaylistPasteMode::AutoPlay => PlaylistPasteMode::PreviewFirst,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LinkedAccountsConfig {
    #[serde(default)]
    pub spotify_profile: String,
    #[serde(default)]
    pub spotify_sources: Vec<String>,
    pub apple_profile: String,
    pub youtube_profile: String,
    pub youtube_browser: String,
    pub deduplicate: bool,
    #[serde(default = "default_sort_mode")]
    pub sort_mode: TrackSortMode,
    #[serde(default)]
    pub sort_by_artist: Option<bool>,
    #[serde(default)]
    pub divider_platform_priority: DividerPlatformPriority,
    #[serde(default)]
    pub divider_sub_sort: DividerSubSort,
    #[serde(default)]
    pub platform_color_mode: PlatformColorMode,
    #[serde(default)]
    pub playlist_paste_mode: PlaylistPasteMode,
}

impl Default for LinkedAccountsConfig {
    fn default() -> Self {
        Self {
            spotify_profile: String::new(),
            spotify_sources: Vec::new(),
            apple_profile: String::new(),
            youtube_profile: String::new(),
            youtube_browser: "chrome".to_string(),
            deduplicate: true,
            sort_mode: TrackSortMode::ArtistAZ,
            sort_by_artist: None,
            divider_platform_priority: DividerPlatformPriority::SpotifyFirst,
            divider_sub_sort: DividerSubSort::LatestAdded,
            platform_color_mode: PlatformColorMode::None,
            playlist_paste_mode: PlaylistPasteMode::PreviewFirst,
        }
    }
}

impl LinkedAccountsConfig {
    pub fn config_path() -> PathBuf {
        #[cfg(test)]
        {
            return std::env::temp_dir().join(format!(
                "orchestria_test_accounts_{}_{:?}.json",
                std::process::id(),
                std::thread::current().id()
            ));
        }
        #[cfg(not(test))]
        if let Ok(home) = std::env::var("HOME") {
            PathBuf::from(home)
                .join(".config")
                .join("orchestria")
                .join("accounts.json")
        } else if let Ok(user_profile) = std::env::var("USERPROFILE") {
            PathBuf::from(user_profile)
                .join(".config")
                .join("orchestria")
                .join("accounts.json")
        } else {
            PathBuf::from(".config/orchestria/accounts.json")
        }
    }

    pub fn load() -> Self {
        let path = Self::config_path();
        if !path.exists() {
            return Self::default();
        }

        if let Ok(mut file) = File::open(&path) {
            let mut contents = String::new();
            if file.read_to_string(&mut contents).is_ok() {
                if let Ok(mut cfg) = serde_json::from_str::<LinkedAccountsConfig>(&contents) {
                    if cfg.spotify_sources.is_empty() && !cfg.spotify_profile.trim().is_empty() {
                        cfg.spotify_sources
                            .push(cfg.spotify_profile.trim().to_string());
                    }
                    if let Some(by_artist) = cfg.sort_by_artist {
                        if !by_artist && cfg.sort_mode == TrackSortMode::ArtistAZ {
                            cfg.sort_mode = TrackSortMode::LatestAdded;
                        }
                    }
                    return cfg;
                }
            }
        }
        Self::default()
    }

    pub fn save(&self) {
        let path = Self::config_path();
        if let Some(parent) = path.parent() {
            let _ = fs::create_dir_all(parent);
        }

        if let Ok(json) = serde_json::to_string_pretty(self) {
            if let Ok(mut file) = File::create(&path) {
                let _ = file.write_all(json.as_bytes());
            }
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DiscoveredCollection {
    pub id: String,
    pub title: String,
    pub service: StreamingService,
    pub track_count: usize,
    pub url: String,
    pub is_selected: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DiscoveredTrackItem {
    pub id: String,
    pub title: String,
    pub artist: String,
    pub album: String,
    pub duration_secs: Option<u32>,
    pub is_selected: bool,
    #[serde(default)]
    pub library_name: String,
    #[serde(default)]
    pub service: StreamingService,
    #[serde(default)]
    pub added_order: u64,
}

#[derive(Debug, Clone)]
pub enum LibrarySyncProgress {
    ServiceStarted(StreamingService, String),
    ServiceProgress(StreamingService, usize, usize, String),
    ServiceCompleted(StreamingService, usize),
    CollectionDiscovered(DiscoveredCollection),
    CollectionMetadataUpdated {
        collection_id: String,
        title: String,
        track_count: usize,
    },
    TracksLoaded {
        collection_id: String,
        tracks: Vec<DiscoveredTrackItem>,
    },
    Done(String),
    Error(String),
}

pub struct LibrarySyncEngine;
