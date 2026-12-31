//! Core downloader data models, job status labels, sorting, clustering, and text formatting.

use ratatui::layout::Rect;
use ratatui::style::Color;

use crate::harvest::nicotine::NicotineCandidate;
use crate::harvest::yt_dlp::AudioFormat;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[allow(non_camel_case_types)]
pub enum Mp3Quality {
    Mp3_320k,
    Mp3_V0,
    Mp3_256k,
    Mp3_128k,
    Aac_256k,
    FlacLossless,
    Wav24,
    Opus160k,
}

impl Mp3Quality {
    pub fn label(&self) -> &'static str {
        match self {
            Mp3Quality::Mp3_320k => "MP3 320k (CBR)",
            Mp3Quality::Mp3_V0 => "MP3 V0 (VBR)",
            Mp3Quality::Mp3_256k => "MP3 256k (CBR)",
            Mp3Quality::Mp3_128k => "MP3 128k (CBR)",
            Mp3Quality::Aac_256k => "AAC 256k (M4A)",
            Mp3Quality::FlacLossless => "FLAC Lossless",
            Mp3Quality::Wav24 => "WAV (24-bit)",
            Mp3Quality::Opus160k => "OPUS 160k",
        }
    }

    pub fn to_audio_format(&self) -> AudioFormat {
        match self {
            Mp3Quality::Aac_256k => AudioFormat::Aac,
            Mp3Quality::FlacLossless => AudioFormat::Flac,
            Mp3Quality::Wav24 => AudioFormat::Wav,
            Mp3Quality::Opus160k => AudioFormat::Opus,
            _ => AudioFormat::Mp3,
        }
    }

    pub fn next(&self) -> Self {
        match self {
            Mp3Quality::Mp3_320k => Mp3Quality::Mp3_V0,
            Mp3Quality::Mp3_V0 => Mp3Quality::Mp3_256k,
            Mp3Quality::Mp3_256k => Mp3Quality::Mp3_128k,
            Mp3Quality::Mp3_128k => Mp3Quality::Aac_256k,
            Mp3Quality::Aac_256k => Mp3Quality::FlacLossless,
            Mp3Quality::FlacLossless => Mp3Quality::Wav24,
            Mp3Quality::Wav24 => Mp3Quality::Opus160k,
            Mp3Quality::Opus160k => Mp3Quality::Mp3_320k,
        }
    }

    pub fn prev(&self) -> Self {
        match self {
            Mp3Quality::Mp3_320k => Mp3Quality::Opus160k,
            Mp3Quality::Mp3_V0 => Mp3Quality::Mp3_320k,
            Mp3Quality::Mp3_256k => Mp3Quality::Mp3_V0,
            Mp3Quality::Mp3_128k => Mp3Quality::Mp3_256k,
            Mp3Quality::Aac_256k => Mp3Quality::Mp3_128k,
            Mp3Quality::FlacLossless => Mp3Quality::Aac_256k,
            Mp3Quality::Wav24 => Mp3Quality::FlacLossless,
            Mp3Quality::Opus160k => Mp3Quality::Wav24,
        }
    }

    pub fn description(&self) -> &'static str {
        match self {
            Mp3Quality::Mp3_320k => "320kbps Constant Bitrate MP3 (Studio Master)",
            Mp3Quality::Mp3_V0 => "Variable Bitrate Extreme (~245kbps VBR)",
            Mp3Quality::Mp3_256k => "256kbps Constant Bitrate MP3",
            Mp3Quality::Mp3_128k => "128kbps Standard Compact MP3",
            Mp3Quality::Aac_256k => "256kbps Apple AAC / M4A Stream",
            Mp3Quality::FlacLossless => "24-bit / 48kHz Authentic Lossless FLAC",
            Mp3Quality::Wav24 => "24-bit Uncompressed PCM Broadcast WAV",
            Mp3Quality::Opus160k => "160kbps Low-Latency Audiophile Opus",
        }
    }
}

pub type SearchTargetEngine = AcquisitionPolicy;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum AcquisitionPolicy {
    #[default]
    LosslessOnly,
    Fallback,
    StandardMp3,
}

impl AcquisitionPolicy {
    pub fn label(&self) -> &'static str {
        match self {
            AcquisitionPolicy::LosslessOnly => "Lossless Only",
            AcquisitionPolicy::Fallback => "Fallback",
            AcquisitionPolicy::StandardMp3 => "Standard MP3",
        }
    }

    pub fn next(&self) -> Self {
        match self {
            AcquisitionPolicy::LosslessOnly => AcquisitionPolicy::Fallback,
            AcquisitionPolicy::Fallback => AcquisitionPolicy::StandardMp3,
            AcquisitionPolicy::StandardMp3 => AcquisitionPolicy::LosslessOnly,
        }
    }

    pub fn prev(&self) -> Self {
        match self {
            AcquisitionPolicy::LosslessOnly => AcquisitionPolicy::StandardMp3,
            AcquisitionPolicy::Fallback => AcquisitionPolicy::LosslessOnly,
            AcquisitionPolicy::StandardMp3 => AcquisitionPolicy::Fallback,
        }
    }

    pub fn description(&self) -> &'static str {
        match self {
            AcquisitionPolicy::LosslessOnly => "Finds authentic FLAC/WAV files on Soulseek.",
            AcquisitionPolicy::Fallback => {
                "Tries Soulseek lossless first; falls back to web download if not found."
            }
            AcquisitionPolicy::StandardMp3 => "Downloads fast web audio (MP3/AAC/Opus).",
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum JobPhase {
    Queued,
    Searching(usize),
    Downloading,
    AwaitingSelection(
        Vec<NicotineCandidate>,
        Vec<crate::harvest::slskd::SlskdFileResult>,
    ),
    /// The picker temporarily owns the waiting payload for this job.
    Choosing(usize),
    AwaitingQueryOverride(String),
    Auditing,
    Completed,
    Failed(String),
}

impl JobPhase {
    pub fn label(&self) -> String {
        match self {
            JobPhase::Queued => "[QUEUING]".to_string(),
            JobPhase::Searching(_) => "[SEARCHING]".to_string(),
            JobPhase::Downloading => "[DOWNLOADING]".to_string(),
            JobPhase::AwaitingSelection(_, _) | JobPhase::Choosing(_) => {
                "[SELECT QUALITY]".to_string()
            }
            JobPhase::AwaitingQueryOverride(_) => "[OVERRIDE QUERY]".to_string(),
            JobPhase::Auditing => "[AUDITING]".to_string(),
            JobPhase::Completed => "[COMPLETE]".to_string(),
            JobPhase::Failed(err) => format!("[FAILED: {}]", err),
        }
    }

    pub fn short_label(&self) -> String {
        match self {
            JobPhase::Queued => "[QUEUING]".to_string(),
            JobPhase::Searching(_) => "[SEARCHING]".to_string(),
            JobPhase::Downloading => "[DOWNLOADING]".to_string(),
            JobPhase::AwaitingSelection(_, _) | JobPhase::Choosing(_) => {
                "[SELECT QUALITY]".to_string()
            }
            JobPhase::AwaitingQueryOverride(_) => "[OVERRIDE QUERY]".to_string(),
            JobPhase::Auditing => "[AUDITING]".to_string(),
            JobPhase::Completed => "[COMPLETE]".to_string(),
            JobPhase::Failed(_) => "[FAILED]".to_string(),
        }
    }
}

/// Wrap status messages at terminal cell boundaries, including long paths.
pub fn wrap_text_to_chunks(text: &str, max_width: usize) -> Vec<String> {
    use crate::ui::streaming_hub::unicode_display_width;
    let mut lines = Vec::new();
    for line in text.split('\n') {
        let mut rest = line;
        while unicode_display_width(rest) > max_width {
            let mut end = 0;
            let mut cells = 0;
            for ch in rest.chars() {
                let w = unicode_display_width(ch.encode_utf8(&mut [0; 4]));
                if cells + w > max_width && end > 0 {
                    break;
                }
                cells += w;
                end += ch.len_utf8();
            }
            if let Some(space) = rest[..end].rfind(' ').filter(|&i| i > 0) {
                end = space;
            }
            lines.push(rest[..end].to_string());
            rest = rest[end..].trim_start();
        }
        lines.push(rest.to_owned());
    }
    lines
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DownloadScope {
    Track,
    Album,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RequestKind {
    Fields,
    Text,
    Url,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DownloadTarget {
    pub artist: String,
    pub track: String,
    pub album: String,
    pub scope: DownloadScope,
}

impl DownloadTarget {
    pub fn title(&self) -> &str {
        match self.scope {
            DownloadScope::Track => &self.track,
            DownloadScope::Album => &self.album,
        }
    }

    pub fn query(&self) -> String {
        crate::harvest::musicbrainz::build_nicotine_query(&self.artist, self.title())
    }

    pub fn enrich(&mut self, artist: &str, album: &str) {
        if self.artist.is_empty()
            && !artist.eq_ignore_ascii_case("Unknown Artist")
            && !artist.eq_ignore_ascii_case("Unknown")
        {
            self.artist = artist.to_owned();
        }
        if self.album.is_empty() {
            self.album = album.to_owned();
        }
    }

    pub fn label(&self) -> String {
        let title = self.title();
        let name = match (self.artist.is_empty(), title.is_empty()) {
            (true, _) => title.to_owned(),
            (_, true) => self.artist.clone(),
            _ => format!("{} - {}", self.artist, title),
        };
        match self.scope {
            DownloadScope::Track => name,
            DownloadScope::Album => format!("[ALBUM] {name}"),
        }
    }

    pub fn from_title(text: &str) -> Self {
        let cleaned = crate::harvest::title_cleaner::clean_title(text);
        Self {
            artist: cleaned.artist.unwrap_or_default(),
            track: cleaned.title,
            album: String::new(),
            scope: DownloadScope::Track,
        }
    }
}

#[derive(Debug, Clone)]
pub struct DownloadRequest {
    pub source: String,
    pub kind: RequestKind,
    pub target: DownloadTarget,
}

impl DownloadRequest {
    pub fn from_fields(artist: &str, track: &str, album: &str) -> Self {
        let target = DownloadTarget {
            artist: artist.trim().to_owned(),
            track: track.trim().to_owned(),
            album: album.trim().to_owned(),
            scope: if track.trim().is_empty() && !album.trim().is_empty() {
                DownloadScope::Album
            } else {
                DownloadScope::Track
            },
        };
        Self {
            source: target.query(),
            kind: RequestKind::Fields,
            target,
        }
    }

    pub fn from_text(text: &str) -> Self {
        let text = text.trim();
        let is_url = text.starts_with("http://") || text.starts_with("https://");
        let mut target = if is_url {
            DownloadTarget {
                artist: String::new(),
                track: text.to_owned(),
                album: String::new(),
                scope: DownloadScope::Track,
            }
        } else {
            DownloadTarget::from_title(text)
        };
        if is_url && crate::harvest::yt_dlp::is_playlist_or_album(text) {
            target.scope = DownloadScope::Album;
            target.album = text.to_owned();
            target.track.clear();
        }
        Self {
            source: text.to_owned(),
            kind: if is_url {
                RequestKind::Url
            } else {
                RequestKind::Text
            },
            target,
        }
    }

    pub fn label(&self) -> String {
        match (self.kind, self.target.scope) {
            (RequestKind::Text, DownloadScope::Track) => self.source.clone(),
            _ => self.target.label(),
        }
    }
}

#[derive(Debug, Clone)]
pub struct PickerView {
    pub album: bool,
    pub filter: String,
    pub sort: AlbumSortMode,
    pub selection: Option<(String, String)>,
    pub index: usize,
    pub offset: usize,
    pub swarm_count: usize,
}

#[derive(Debug, Clone)]
pub struct JobSearch {
    pub target_seeds: usize,
    pub duration_secs: u64,
    pub found_at: Option<std::time::SystemTime>,
    pub view: Option<PickerView>,
    pub draft: Option<String>,
    pub query: String,
    pub expanding: bool,
    pub saved: Option<JobPhase>,
}

impl Default for JobSearch {
    fn default() -> Self {
        Self {
            target_seeds: 20,
            duration_secs: 30,
            found_at: None,
            view: None,
            draft: None,
            query: String::new(),
            expanding: false,
            saved: None,
        }
    }
}

#[derive(Debug, Clone)]
pub struct DownloadJob {
    pub search: JobSearch,
    pub id: usize,
    pub request: DownloadRequest,
    pub attempt: u64,
    pub resolved: Option<DownloadTarget>,
    pub selected_file: Option<String>,
    pub display_name: String,
    pub output_path: Option<std::path::PathBuf>,
    pub quality: Mp3Quality,
    pub policy: AcquisitionPolicy,
    pub phase: JobPhase,
    pub progress: f32,
    pub speed: String,
    pub eta: String,
    pub spectral_verdict: Option<String>,
}

impl DownloadJob {
    pub fn queue_status(&self) -> (String, &'static str) {
        match &self.phase {
            JobPhase::AwaitingSelection(c, _) if c.is_empty() => ("No results".into(), "[Refine]"),
            JobPhase::AwaitingSelection(c, _)
                if self.search.view.is_none() && c.len() < self.search.target_seeds =>
            {
                (
                    format!("{} of {} found", c.len(), self.search.target_seeds),
                    "[Review]",
                )
            }
            JobPhase::AwaitingSelection(c, _) => (format!("{} results ready", c.len()), "[Choose]"),
            JobPhase::Choosing(n) => (format!("{n} results ready"), "[Choose]"),
            JobPhase::AwaitingQueryOverride(_) => ("Refine search".into(), "[Refine]"),
            JobPhase::Completed => ("Saved".into(), "[Play]"),
            JobPhase::Failed(reason) => (format!("Failed · {reason}"), "[Details]"),
            JobPhase::Queued => ("Queued".into(), "[Details]"),
            JobPhase::Searching(count) => (format!("Searching · {count} found"), "[Details]"),
            JobPhase::Downloading | JobPhase::Auditing => {
                let stage = if matches!(self.phase, JobPhase::Auditing) {
                    "Checking"
                } else {
                    "Downloading"
                };
                let mut status = format!("{stage} {:.0}% · {}", self.progress, self.speed);
                if self.eta != "--:--" {
                    status.push_str(&format!(" · {}", self.eta));
                }
                (status, "[Details]")
            }
        }
    }

    pub fn target(&self) -> &DownloadTarget {
        self.resolved.as_ref().unwrap_or(&self.request.target)
    }

    pub fn apply_metadata(&mut self, metadata: DownloadTarget) {
        let target = if self.request.kind == RequestKind::Url {
            metadata
        } else {
            let mut target = self.target().clone();
            target.enrich(&metadata.artist, &metadata.album);
            target
        };
        if self.request.kind != RequestKind::Text {
            self.display_name = target.label();
        }
        self.resolved = Some(target);
    }

    pub fn needs_url_title(&self) -> bool {
        self.request.kind == RequestKind::Url && self.target().title() == self.request.source
    }

    pub fn resolve_url_filename(&mut self, path: &std::path::Path) {
        if self.needs_url_title() {
            if let Some(stem) = path.file_stem().and_then(|s| s.to_str()) {
                self.apply_metadata(DownloadTarget::from_title(stem));
            }
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DownloaderTab {
    Queue,
    Library,
    Eq,
    Editor,
    Visuals,
}

impl DownloaderTab {
    pub fn label(&self) -> &'static str {
        match self {
            DownloaderTab::Queue => "[1] Queue",
            DownloaderTab::Library => "[2] Library",
            DownloaderTab::Eq => "[3] EQ Lab",
            DownloaderTab::Editor => "[4] Editor",
            DownloaderTab::Visuals => "[5] Player",
        }
    }

    pub fn next(&self) -> Self {
        match self {
            DownloaderTab::Queue => DownloaderTab::Library,
            DownloaderTab::Library => DownloaderTab::Eq,
            DownloaderTab::Eq => DownloaderTab::Editor,
            DownloaderTab::Editor => DownloaderTab::Visuals,
            DownloaderTab::Visuals => DownloaderTab::Queue,
        }
    }

    pub fn prev(&self) -> Self {
        match self {
            DownloaderTab::Queue => DownloaderTab::Visuals,
            DownloaderTab::Library => DownloaderTab::Queue,
            DownloaderTab::Eq => DownloaderTab::Library,
            DownloaderTab::Editor => DownloaderTab::Eq,
            DownloaderTab::Visuals => DownloaderTab::Editor,
        }
    }
}

/// Clickable UI rectangles updated on every Downloader render pass.
#[derive(Debug, Clone, Default)]
pub struct DownloaderHitboxes {
    // Top action bar
    pub tab_queue: Rect,
    pub tab_library: Rect,
    pub tab_eq: Rect,
    pub tab_editor: Rect,
    pub tab_visuals: Rect,
    pub btn_search_download: Rect,
    pub btn_soulseek_account: Rect,

    // Downloads queue table
    pub queue_list_area: Rect,
    pub queue_row_rects: Vec<(Rect, usize)>,
    pub queue_actions: Vec<(Rect, usize)>,
    pub details_back: Rect,
    pub details_retry: Rect,
    pub details_results: Rect,
    pub picker_back: Rect,
    pub picker_clear_filter: Rect,
    pub seed_back: Rect,
    pub query_back: Rect,
    pub query_submit: Rect,
    pub query_results: Rect,

    // Downloaded Library tab
    pub lib_list_area: Rect,
    pub lib_row_rects: Vec<(Rect, usize)>,
    pub lib_filter_box: Rect,
    pub lib_refresh_btn: Rect,

    // Shared Mini Transport Bar (Library & EQ Lab)
    pub mini_play_btn: Rect,
    pub mini_seek_bar: Rect,
    pub eq_export_btn: Rect,

    // Audio Editor tab
    pub editor_waveform_area: Rect,
    pub editor_style_btn: Rect,
    pub editor_btn_in: Rect,
    pub editor_btn_out: Rect,
    pub editor_btn_trim: Rect,
    pub editor_btn_cut: Rect,
    pub editor_btn_loop_preview: Rect,
    pub editor_btn_loop_bake: Rect,
    pub editor_btn_fade: Rect,
    pub editor_btn_norm: Rect,
    pub editor_btn_merge: Rect,
    pub editor_btn_export: Rect,
    pub editor_btn_undo: Rect,
    pub editor_btn_redo: Rect,
    pub editor_transition_btn: Rect,
    pub editor_merge_rows: Vec<(Rect, usize)>,

    // Export Modal
    pub export_modal_rect: Rect,
    pub export_confirm_btn: Rect,
    pub export_cancel_btn: Rect,

    // Release Picker (Picture 1)
    pub picker_modal_rect: Rect,
    pub picker_keybinds_btn: Rect,
    pub picker_scope_single: Rect,
    pub picker_scope_album: Rect,
    pub picker_sort_btn: Rect,
    pub picker_filter_btn: Rect,
    pub picker_swarm_dropdown_btn: Rect,
    pub picker_search_more_btn: Rect,
    pub picker_stop_search_btn: Rect,
    pub picker_swarm_dropdown_rect: Rect,
    pub picker_swarm_option_rects: [Rect; 5],
    pub picker_download_btn: Rect,
    pub picker_fast_web_btn: Rect,
    pub picker_check_quality_btn: Rect,
    pub picker_view_album_btn: Rect,
    pub picker_list_area: Rect,
    pub picker_list_item_height: u16,
    pub picker_album_track_rows: Vec<(Rect, usize)>,

    // Unified Search & Download Modal (Picture 4)
    pub search_modal_rect: Rect,
    pub search_keybinds_btn: Rect,
    pub search_field_link: Rect,
    pub search_field_artist: Rect,
    pub search_field_track: Rect,
    pub search_field_album: Rect,
    pub search_mode_lossless: Rect,
    pub search_mode_fallback: Rect,
    pub search_mode_mp3: Rect,
    pub search_format_prev: Rect,
    pub search_format_next: Rect,
    pub search_lyrics_toggle: Rect,
    pub search_submit_btn: Rect,
    pub search_cancel_btn: Rect,

    // Downloader EQ Tab
    pub eq_bypass_btn: Rect,
    pub eq_hpf_btn: Rect,
    pub eq_air_btn: Rect,
    pub eq_band_cols: [Rect; 10],

    // Downloader Player / Visuals Tab
    pub player_state_btn: Rect,
    pub player_vol_btn: Rect,
    pub player_seek_bar: Rect,

    // Secondary Modals (Seed Expansion, Query Override, Manual Entry)
    pub seed_modal_rect: Rect,
    pub seed_btn_expand: Rect,
    pub seed_btn_use: Rect,
    pub seed_btn_cancel: Rect,
    pub query_override_rect: Rect,
    pub manual_modal_rect: Rect,
    pub manual_fields: [Rect; 3],
}

pub const FREQ_LABELS: [&str; 10] = [
    "31Hz", "63Hz", "125Hz", "250Hz", "500Hz", "1kHz", "2kHz", "4kHz", "8kHz", "16kHz",
];

pub(super) fn find_file_recursive(
    dir: &std::path::Path,
    target_leaf: &str,
) -> Option<std::path::PathBuf> {
    // A stale copy in another album must never win by directory listing order.
    let mut dirs = vec![dir.to_path_buf()];
    let mut found = None;
    while let Some(dir) = dirs.pop() {
        for entry in std::fs::read_dir(dir).ok()? {
            let entry = entry.ok()?;
            let kind = entry.file_type().ok()?;
            if kind.is_dir() {
                dirs.push(entry.path());
            } else if kind.is_file()
                && entry
                    .file_name()
                    .to_str()
                    .is_some_and(|name| name.eq_ignore_ascii_case(target_leaf))
            {
                if found.is_some() {
                    return None;
                }
                found = Some(entry.path());
            }
        }
    }
    found
}

/// Truncates a string to at most `max_chars` Unicode characters, safely appending '...' if exceeded.
pub fn safe_truncate(s: &str, max_chars: usize) -> String {
    let chars: Vec<char> = s.chars().collect();
    if chars.len() > max_chars {
        let prefix: String = chars
            .into_iter()
            .take(max_chars.saturating_sub(3))
            .collect();
        format!("{}...", prefix)
    } else {
        s.to_string()
    }
}

/// Concise plain-English label for the release picker Sort button.
pub fn friendly_sort_label(mode: AlbumSortMode) -> &'static str {
    match mode {
        AlbumSortMode::FastestPeer => "Fastest",
        AlbumSortMode::TargetAndTrackCount => "Best Match",
        AlbumSortMode::ShortestQueue => "Ready Now",
        AlbumSortMode::HighestQuality => "Best Quality",
        AlbumSortMode::ReleaseTitle => "Title A-Z",
    }
}

/// Compact plain-English quality tag for release picker tables & album tracks.
pub fn friendly_quality_compact(
    auth: &crate::harvest::nicotine::AuthenticityBadge,
    bits: Option<u32>,
    sample_rate: Option<u32>,
) -> (&'static str, Color) {
    use crate::harvest::nicotine::AuthenticityBadge;
    match auth {
        AuthenticityBadge::ProbedAuthentic(khz) if *khz >= 23 => ("✓ HD", Color::LightCyan),
        AuthenticityBadge::ProbedAuthentic(_) => ("✓ Real", Color::Green),
        AuthenticityBadge::ProbedFake(_) => ("⚠ Fake", Color::Red),
        AuthenticityBadge::SuspectTranscode(_) => ("⚠ Check", Color::LightRed),
        AuthenticityBadge::GenuineHiRes(_, _) => ("HD 24b", Color::LightCyan),
        AuthenticityBadge::GenuineCD => ("CD", Color::Green),
        AuthenticityBadge::PlausibleLossless => {
            if bits.unwrap_or(16) >= 24 || sample_rate.unwrap_or(44100) >= 88200 {
                ("HD 24b", Color::LightCyan)
            } else {
                ("FLAC", Color::LightGreen)
            }
        }
    }
}

/// Full plain-English quality badge & explanation for the Track Details card.
pub fn friendly_quality_full(
    auth: &crate::harvest::nicotine::AuthenticityBadge,
    bits: Option<u32>,
    sample_rate: Option<u32>,
) -> (String, String, Color) {
    use crate::harvest::nicotine::AuthenticityBadge;
    match auth {
        AuthenticityBadge::ProbedAuthentic(khz) if *khz >= 23 => (
            "✓ Verified HD".to_string(),
            "Verified true high-resolution audio".to_string(),
            Color::LightCyan,
        ),
        AuthenticityBadge::ProbedAuthentic(_) => (
            "✓ Verified Real".to_string(),
            "Checked real — true lossless audio".to_string(),
            Color::Green,
        ),
        AuthenticityBadge::ProbedFake(_) => (
            "⚠ Possible Fake".to_string(),
            "High-confidence brickwall cutoff detected".to_string(),
            Color::Red,
        ),
        AuthenticityBadge::SuspectTranscode(reason) => (
            "⚠ Check Evidence".to_string(),
            reason.clone(),
            Color::LightRed,
        ),
        AuthenticityBadge::GenuineHiRes(b, khz) => (
            "★ Studio HD".to_string(),
            format!("{}-bit / {} kHz studio audio", b, khz),
            Color::LightCyan,
        ),
        AuthenticityBadge::GenuineCD => (
            "● CD Quality".to_string(),
            "16-bit / 44.1 kHz lossless audio".to_string(),
            Color::Green,
        ),
        AuthenticityBadge::PlausibleLossless => {
            let b = bits.unwrap_or(16);
            let khz = (sample_rate.unwrap_or(44100) as f32) / 1000.0;
            (
                "● Lossless".to_string(),
                format!("{}-bit / {:.1} kHz lossless audio", b, khz),
                Color::LightGreen,
            )
        }
    }
}

/// Prominent Instant / Queue / Donor availability indicator used in both Single Track and Full Album pickers.
pub fn friendly_availability_badge(in_queue: usize) -> (String, &'static str, Color) {
    if in_queue == 0 {
        ("● Instant".to_string(), "Starts right away", Color::Green)
    } else if in_queue <= 4 {
        (
            format!("◔ Queue: {}", in_queue),
            "Short wait in peer queue",
            Color::Yellow,
        )
    } else {
        (
            format!("♦ Donor ({})", in_queue),
            "Long queue — donors skip ahead",
            Color::LightMagenta,
        )
    }
}

/// Strips redundant `"ETA:"` and `"(Q:N)"` text so ETA displays cleanly as `~3s` or `~28s`.
pub fn friendly_eta_compact(eta_raw: &str) -> String {
    let trimmed = eta_raw.trim().trim_start_matches("ETA:").trim();
    let base = trimmed.split(" (Q:").next().unwrap_or(trimmed).trim();
    if base.is_empty() {
        "~?".to_string()
    } else {
        base.to_string()
    }
}

/// Strips file extensions, leading track/disc prefixes (`0105. `, `01 - `, `1-02 `),
/// and redundant album/artist prefixes so song titles are immediately readable.
pub fn clean_album_track_title(filename: &str, album_dir: &str) -> String {
    let normalized = filename.replace('\\', "/");
    let leaf = normalized
        .rsplit_once('/')
        .map(|(_, l)| l)
        .unwrap_or(&normalized);

    // Strip common audio extensions (char-boundary safe against Unicode case folding)
    let mut stem = leaf.to_string();
    for ext in [
        ".flac", ".wav", ".alac", ".aiff", ".aif", ".mp3", ".m4a", ".ogg", ".opus",
    ] {
        if stem.len() >= ext.len()
            && stem.is_char_boundary(stem.len() - ext.len())
            && stem[stem.len() - ext.len()..].eq_ignore_ascii_case(ext)
        {
            stem.truncate(stem.len() - ext.len());
            break;
        }
    }
    let fallback_stem = stem.trim().to_string();

    // Strip leading track / disc numbers like "0105. ", "01 - ", "1-02 ", "(01) ", "03_"
    let mut s = fallback_stem.as_str().trim();
    if let Some(rest) = s.strip_prefix('(') {
        if let Some((num_part, after)) = rest.split_once(')') {
            if !num_part.is_empty() && num_part.chars().all(|c| c.is_ascii_digit() || c == '-') {
                s = after.trim_start_matches([' ', '.', '-', '_']);
            }
        }
    }
    let bytes = s.as_bytes();
    let mut idx = 0usize;
    while idx < bytes.len() && (bytes[idx].is_ascii_digit() || bytes[idx] == b'-') {
        idx += 1;
    }
    if idx > 0 && idx < bytes.len() {
        let prefix = &s[..idx];
        let after = &s[idx..];
        let has_digit = prefix.chars().any(|c| c.is_ascii_digit());
        let starts_sep = after.starts_with('.')
            || after.starts_with(" - ")
            || after.starts_with(' ')
            || after.starts_with('_');
        // Avoid stripping real years like "1999" unless followed by "." or " - "
        let is_year_only = prefix.len() == 4
            && prefix.chars().all(|c| c.is_ascii_digit())
            && (prefix.starts_with("19") || prefix.starts_with("20"))
            && !(after.starts_with('.') || after.starts_with(" - "));
        if has_digit && starts_sep && !is_year_only {
            let trimmed_after = after
                .trim_start_matches('.')
                .trim_start()
                .trim_start_matches('-')
                .trim_start_matches('_')
                .trim_start();
            if !trimmed_after.is_empty() {
                s = trimmed_after;
            }
        }
    }

    // Normalize album_dir tokens for smart redundant-prefix removal
    let norm_alnum = |txt: &str| -> String {
        txt.chars()
            .filter(|c| c.is_alphanumeric())
            .flat_map(|c| c.to_lowercase())
            .collect()
    };
    let dir_norm = norm_alnum(album_dir);
    let parts: Vec<&str> = s
        .split(" - ")
        .map(|p| p.trim())
        .filter(|p| !p.is_empty())
        .collect();

    let candidate = if parts.len() >= 3 {
        // e.g. "Artist - Album - Song Title" -> "Song Title"
        parts[parts.len() - 1].to_string()
    } else if parts.len() == 2 {
        let left_norm = norm_alnum(parts[0]);
        let right = parts[1];
        // Strip leading "Artist - " or "Album - " when album_dir already shows context or looks like "Artist - Track"
        if !right.is_empty()
            && (!left_norm.is_empty() && (dir_norm.contains(&left_norm) || parts[0].len() >= 3))
        {
            right.to_string()
        } else {
            s.to_string()
        }
    } else {
        s.to_string()
    };

    let final_title = candidate.replace('_', " ").trim().to_string();
    if final_title.is_empty() {
        fallback_stem
    } else {
        final_title
    }
}

/// Selectable multi-swarm depth presets for `[ + Search More ]` in the Download Picker.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SwarmDepthPreset {
    One,
    Two,
    Three,
    Five,
    Eight,
}

impl SwarmDepthPreset {
    pub fn all() -> [SwarmDepthPreset; 5] {
        [
            SwarmDepthPreset::One,
            SwarmDepthPreset::Two,
            SwarmDepthPreset::Three,
            SwarmDepthPreset::Five,
            SwarmDepthPreset::Eight,
        ]
    }

    pub fn count(&self) -> usize {
        match self {
            SwarmDepthPreset::One => 1,
            SwarmDepthPreset::Two => 2,
            SwarmDepthPreset::Three => 3,
            SwarmDepthPreset::Five => 5,
            SwarmDepthPreset::Eight => 8,
        }
    }

    pub fn from_count(n: usize) -> Self {
        match n {
            1 => SwarmDepthPreset::One,
            2 => SwarmDepthPreset::Two,
            5 => SwarmDepthPreset::Five,
            8 => SwarmDepthPreset::Eight,
            _ => SwarmDepthPreset::Three,
        }
    }

    pub fn short_label(&self) -> &'static str {
        match self {
            SwarmDepthPreset::One => "1 Swarm",
            SwarmDepthPreset::Two => "2 Swarms",
            SwarmDepthPreset::Three => "3 Swarms",
            SwarmDepthPreset::Five => "5 Swarms",
            SwarmDepthPreset::Eight => "8 Swarms",
        }
    }

    pub fn description(&self) -> &'static str {
        match self {
            SwarmDepthPreset::One => "Quick      (~12s)",
            SwarmDepthPreset::Two => "Standard   (~20s)",
            SwarmDepthPreset::Three => "Deep       (~30s)",
            SwarmDepthPreset::Five => "Ultra Deep (~45s)",
            SwarmDepthPreset::Eight => "Maximum    (~65s)",
        }
    }
}

/// Non-blocking updates streamed from `[ + Search More ]` multi-swarm searches into the open picker.
/// Each variant carries `(gen, job_id)` so stale batches from closed/switched pickers can never leak
/// into a different song's candidate list.
#[derive(Debug, Clone)]
pub enum DeepSearchUpdate {
    Progress {
        gen: u64,
        job_id: Option<usize>,
        swarm_idx: usize,
        total_swarms: usize,
        query: String,
        swarm_hits: usize,
    },
    MergedBatch {
        gen: u64,
        job_id: Option<usize>,
        candidates: Vec<NicotineCandidate>,
        peer_files: Vec<crate::harvest::slskd::SlskdFileResult>,
    },
    Done {
        gen: u64,
        job_id: Option<usize>,
        cancelled: bool,
    },
    Error {
        gen: u64,
        job_id: Option<usize>,
        message: String,
    },
}

/// Builds up to `count` distinct, smartly varied Soulseek swarm queries so deeper scans
/// uncover alternate tags, full albums, 24-bit Hi-Res masters, and WAV rips.
pub fn build_deep_swarm_queries(
    artist: &str,
    title: &str,
    album: &str,
    count: usize,
) -> Vec<String> {
    let target_n = count.clamp(1, 8);
    let clean_piece = |s: &str| -> String { s.split_whitespace().collect::<Vec<_>>().join(" ") };
    let a = clean_piece(artist);
    let t = clean_piece(title);
    let al = clean_piece(album);

    let base = match (!a.is_empty(), !t.is_empty()) {
        (true, true) => format!("{} {}", a, t),
        (true, false) => a.clone(),
        (false, true) => t.clone(),
        (false, false) => al.clone(),
    };
    if base.is_empty() {
        return Vec::new();
    }

    let mut raw_candidates: Vec<String> = Vec::with_capacity(12);
    // 1. Primary extended listen pass
    raw_candidates.push(base.clone());
    // 2. Explicit FLAC tag pass
    raw_candidates.push(format!("{} flac", base));
    // 3. Album-focused sweep (uncovers full albums & alternate track numbering)
    if !a.is_empty() && !al.is_empty() {
        raw_candidates.push(format!("{} {}", a, al));
    } else if !al.is_empty() {
        raw_candidates.push(al.clone());
    } else {
        raw_candidates.push(format!("{} lossless", base));
    }
    // 4. Title-focused FLAC sweep (catches collaborations / compilation folders)
    if !t.is_empty() {
        raw_candidates.push(format!("{} flac", t));
    } else {
        raw_candidates.push(format!("{} lossless", base));
    }
    // 5. Hi-Res 24-bit master sweep
    if !a.is_empty() {
        raw_candidates.push(format!("{} 24bit", a));
    } else {
        raw_candidates.push(format!("{} 24bit", base));
    }
    // 6. Broad artist sweep
    if !a.is_empty() {
        raw_candidates.push(a.clone());
    } else {
        raw_candidates.push(format!("{} 24 96", base));
    }
    // 7. Album FLAC / Studio master sweep
    if !al.is_empty() {
        raw_candidates.push(format!("{} flac", al));
    } else if !t.is_empty() {
        raw_candidates.push(format!("{} 24bit", t));
    } else {
        raw_candidates.push(format!("{} cd", base));
    }
    // 8. Uncompressed WAV / alternate lossless sweep
    if !t.is_empty() {
        raw_candidates.push(format!("{} wav", t));
    } else {
        raw_candidates.push(format!("{} wav", base));
    }
    // Safety extras so distinct count can still reach 8 when artist or album is omitted
    raw_candidates.push(format!("{} wav", base));
    raw_candidates.push(format!("{} 16bit", base));
    raw_candidates.push(format!("{} 24-96", base));
    raw_candidates.push(format!("{} album", base));

    let mut seen = std::collections::HashSet::new();
    let mut out = Vec::with_capacity(target_n);
    for q in raw_candidates {
        let normalized = clean_piece(&q);
        if normalized.is_empty() {
            continue;
        }
        let key = normalized.to_lowercase();
        if seen.insert(key) {
            out.push(normalized);
            if out.len() >= target_n {
                break;
            }
        }
    }
    out
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum AlbumSortMode {
    #[default]
    FastestPeer,
    TargetAndTrackCount,
    ShortestQueue,
    HighestQuality,
    ReleaseTitle,
}

impl AlbumSortMode {
    pub fn next(&self) -> Self {
        match self {
            AlbumSortMode::FastestPeer => AlbumSortMode::TargetAndTrackCount,
            AlbumSortMode::TargetAndTrackCount => AlbumSortMode::ShortestQueue,
            AlbumSortMode::ShortestQueue => AlbumSortMode::HighestQuality,
            AlbumSortMode::HighestQuality => AlbumSortMode::ReleaseTitle,
            AlbumSortMode::ReleaseTitle => AlbumSortMode::FastestPeer,
        }
    }

    pub fn label(&self) -> &'static str {
        match self {
            AlbumSortMode::FastestPeer => "Fastest Peer (Speed ↓)",
            AlbumSortMode::TargetAndTrackCount => "Target & Tracks (Count ↓)",
            AlbumSortMode::ShortestQueue => "Shortest Queue (Queue ↑)",
            AlbumSortMode::HighestQuality => "Highest Quality (24-bit/96k+ ↓)",
            AlbumSortMode::ReleaseTitle => "Release Title (A-Z)",
        }
    }
}

#[derive(Debug, Clone)]
pub struct AlbumReleaseCluster {
    pub username: String,
    pub directory: String,
    pub tracks: Vec<crate::harvest::slskd::SlskdFileResult>,
    pub companion_images: Vec<crate::harvest::slskd::SlskdFileResult>,
    pub total_size_bytes: u64,
    pub speed_kbps: Option<f32>,
    pub in_queue: usize,
    pub target_track_idx: Option<usize>,
}

impl AlbumReleaseCluster {
    pub fn formatted_size(&self) -> String {
        let mb = self.total_size_bytes as f64 / (1024.0 * 1024.0);
        if mb >= 1024.0 {
            format!("{:.2} GB", mb / 1024.0)
        } else {
            format!("{:.1} MB", mb)
        }
    }

    pub fn formatted_speed(&self) -> String {
        match self.speed_kbps {
            Some(kb) if kb >= 1024.0 => format!("{:.1} MB/s", kb / 1024.0),
            Some(kb) if kb > 0.0 => format!("{:.0} KB/s", kb),
            _ => "Unmetered".to_string(),
        }
    }

    pub fn max_bit_depth(&self) -> Option<u32> {
        self.tracks.iter().filter_map(|t| t.bit_depth).max()
    }

    pub fn max_sample_rate(&self) -> Option<u32> {
        self.tracks.iter().filter_map(|t| t.sample_rate).max()
    }

    pub fn max_bitrate(&self) -> Option<u32> {
        self.tracks.iter().filter_map(|t| t.bitrate).max()
    }

    pub fn formatted_resolution(&self) -> String {
        let depth = self.max_bit_depth();
        let rate = self.max_sample_rate();
        let depth_str = match depth {
            Some(d) if d > 0 => format!("{}-bit", d),
            _ => "Lossless".to_string(),
        };
        let rate_str = match rate {
            Some(sr) if sr > 0 => {
                if sr % 1000 == 0 {
                    format!("{}kHz", sr / 1000)
                } else {
                    format!("{:.1}kHz", (sr as f32) / 1000.0)
                }
            }
            _ => "44.1kHz".to_string(),
        };
        format!("{}/{}", depth_str, rate_str)
    }

    pub fn inspected_counts(&self) -> (usize, usize, usize) {
        let total = self.tracks.len();
        let mut verified = 0;
        let mut fakes = 0;
        for t in &self.tracks {
            let auth = t.evaluate_authenticity();
            if auth.is_suspect_or_fake() {
                fakes += 1;
            } else if matches!(
                auth,
                crate::harvest::nicotine::AuthenticityBadge::ProbedAuthentic(_)
                    | crate::harvest::nicotine::AuthenticityBadge::GenuineHiRes(_, _)
                    | crate::harvest::nicotine::AuthenticityBadge::GenuineCD
            ) {
                verified += 1;
            }
        }
        (total, verified, fakes)
    }

    pub fn has_probed_tracks(&self) -> bool {
        self.tracks.iter().any(|t| t.probed_verdict.is_some())
    }

    pub fn relevance_score(&self, target_artist: &str, target_title: &str) -> u32 {
        let mut score = 0u32;
        let mut combined = format!("{} {} ", self.directory, self.username).to_lowercase();
        for t in &self.tracks {
            combined.push_str(&t.filename.to_lowercase());
            combined.push(' ');
        }
        let clean_combined: String = combined
            .chars()
            .map(|ch| {
                if ch.is_alphanumeric() || ch.is_whitespace() {
                    ch
                } else {
                    ' '
                }
            })
            .collect();

        let clean_artist = target_artist.trim().to_lowercase();
        let clean_title = target_title.trim().to_lowercase();

        let mut artist_matched = false;
        if !clean_artist.is_empty() {
            let artist_tokens: Vec<&str> = clean_artist.split_whitespace().collect();
            if !artist_tokens.is_empty()
                && artist_tokens.iter().all(|tok| {
                    let tok_clean: String = tok.chars().filter(|c| c.is_alphanumeric()).collect();
                    clean_combined.contains(&tok_clean) || combined.contains(tok)
                })
            {
                artist_matched = true;
                score += 40_000;
            }
        }

        let mut title_matched = false;
        if !clean_title.is_empty() {
            let title_tokens: Vec<&str> = clean_title.split_whitespace().collect();
            if !title_tokens.is_empty()
                && title_tokens.iter().all(|tok| {
                    let tok_clean: String = tok.chars().filter(|c| c.is_alphanumeric()).collect();
                    clean_combined.contains(&tok_clean) || combined.contains(tok)
                })
            {
                title_matched = true;
                score += 60_000;
            }
        }

        if artist_matched && title_matched {
            score += 100_000;
        }

        if self.target_track_idx.is_some() {
            score += 20_000;
        }

        score
    }
}
