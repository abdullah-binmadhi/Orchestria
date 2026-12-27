//! Orchestria Harvester: Audio Downloader, Tagging & Quality Analysis Subsystem.

pub mod bootstrap;
pub mod http;
pub mod integrity;
pub mod library_sync;
pub mod link_bank;
pub mod lyrics;
pub mod musicbrainz;
pub mod nicotine;
pub mod playlist_parser;
pub mod slskd;
pub mod soulseek;
pub mod spectral;
pub mod stream_resolver;
pub mod tagger;
pub mod title_cleaner;
pub mod updater;
pub mod yt_dlp;

pub use library_sync::{DiscoveredCollection, LibrarySyncEngine, LinkedAccountsConfig};
pub use link_bank::{LinkBankEntry, LinkBankStore};

pub use lyrics::{fetch_lyrics_lrclib, resolve_and_save_lyrics, LyricsData};
pub use musicbrainz::{
    build_nicotine_query, fetch_cover_art_archive, lookup_metadata, MusicBrainzMetadata,
};
pub use nicotine::{score_candidate, DiscoveredAccount, NicotineCandidate, NicotineConfig};
pub use playlist_parser::{ParsedPlaylist, ParsedTrack, PlaylistParser, StreamingService};
pub use slskd::{SlskdClient, SlskdDownloadStatus, SlskdFileResult};
pub use soulseek::{EnginePreference, SharePolicy, SoulseekOrchestrator};
pub use spectral::{
    analyze_file, analyze_partial_file, analyze_samples, QualityVerdict, SpectralAnalysisResult,
    SpectralConfidence,
};
pub use stream_resolver::{probe_media, AudioQualityTier, MediaProperties};
pub use tagger::{read_tags, write_tags, AudioTrackInfo};
pub use title_cleaner::{clean_title, CleanedTrackMeta};
pub use updater::{check_latest_release, parse_semver, UpdateInfo};
pub use yt_dlp::{
    check_installed, download_audio, fetch_video_title, parse_progress_line, AudioFormat,
    YtDlpProgress,
};

#[derive(Debug, Clone)]
pub struct HarvesterManager {
    pub slskd: SlskdClient,
    pub download_dir: String,
}

impl Default for HarvesterManager {
    fn default() -> Self {
        Self {
            slskd: SlskdClient::detect_local(),
            download_dir: "./downloads".to_string(),
        }
    }
}
