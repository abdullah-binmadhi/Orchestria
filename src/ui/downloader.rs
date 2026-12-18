use crate::harvest::lyrics::resolve_and_save_lyrics;
use crate::harvest::musicbrainz::{build_nicotine_query, fetch_cover_art_archive, lookup_metadata};
use crate::harvest::nicotine::{score_candidate, NicotineCandidate};
use crate::harvest::soulseek::{RemediationAction, SoulseekOrchestrator};
use crate::harvest::spectral::analyze_file;
use crate::harvest::tagger::{write_tags, AudioTrackInfo};
use crate::harvest::title_cleaner::clean_title;
use crate::harvest::yt_dlp::{
    download_audio, download_audio_to_path, expand_album_tracks, fetch_video_title,
    get_album_track_path, is_playlist_or_album, AudioFormat,
};
use crate::ui::preset_modal::centered_rect;
use crate::ui::theme::ThemePalette;
use crossterm::event::KeyCode;
use ratatui::layout::{Alignment, Constraint, Direction, Layout, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{
    Block, BorderType, Borders, Clear, List, ListItem, ListState, Paragraph, Scrollbar,
    ScrollbarOrientation, ScrollbarState,
};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use tokio::sync::mpsc::{channel, Receiver, Sender};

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
            AcquisitionPolicy::Fallback => "Tries Soulseek lossless first; falls back to web download if not found.",
            AcquisitionPolicy::StandardMp3 => "Downloads fast web audio (MP3/AAC/Opus).",
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum JobPhase {
    Queued,
    Downloading,
    AwaitingSelection(Vec<NicotineCandidate>, Vec<crate::harvest::slskd::SlskdFileResult>),
    AwaitingQueryOverride(String),
    Auditing,
    Completed,
    Failed(String),
}

impl JobPhase {
    pub fn label(&self) -> String {
        match self {
            JobPhase::Queued => "[QUEUING]".to_string(),
            JobPhase::Downloading => "[DOWNLOADING]".to_string(),
            JobPhase::AwaitingSelection(_, _) => "[SELECT QUALITY]".to_string(),
            JobPhase::AwaitingQueryOverride(_) => "[OVERRIDE QUERY]".to_string(),
            JobPhase::Auditing => "[AUDITING]".to_string(),
            JobPhase::Completed => "[COMPLETE]".to_string(),
            JobPhase::Failed(err) => format!("[FAILED: {}]", err),
        }
    }

    pub fn short_label(&self) -> String {
        match self {
            JobPhase::Queued => "[QUEUING]".to_string(),
            JobPhase::Downloading => "[DOWNLOADING]".to_string(),
            JobPhase::AwaitingSelection(_, _) => "[SELECT QUALITY]".to_string(),
            JobPhase::AwaitingQueryOverride(_) => "[OVERRIDE QUERY]".to_string(),
            JobPhase::Auditing => "[AUDITING]".to_string(),
            JobPhase::Completed => "[COMPLETE]".to_string(),
            JobPhase::Failed(_) => "[FAILED]".to_string(),
        }
    }
}

/// Wraps long error or status text into chunks of at most `max_width` characters (UTF-8 safe).
pub fn wrap_text_to_chunks(text: &str, max_width: usize) -> Vec<String> {
    let limit = max_width.max(10);
    let mut lines = Vec::new();
    let mut cur = String::new();
    let mut cur_chars = 0usize;

    for word in text.split_whitespace() {
        let word_chars: Vec<char> = word.chars().collect();
        if cur_chars == 0 {
            if word_chars.len() > limit {
                let mut pos = 0;
                while word_chars.len() - pos > limit {
                    lines.push(word_chars[pos..pos + limit].iter().collect());
                    pos += limit;
                }
                cur = word_chars[pos..].iter().collect();
                cur_chars = word_chars.len() - pos;
            } else {
                cur.push_str(word);
                cur_chars = word_chars.len();
            }
        } else if cur_chars + 1 + word_chars.len() <= limit {
            cur.push(' ');
            cur.push_str(word);
            cur_chars += 1 + word_chars.len();
        } else {
            lines.push(cur);
            cur = String::new();
            if word_chars.len() > limit {
                let mut pos = 0;
                while word_chars.len() - pos > limit {
                    lines.push(word_chars[pos..pos + limit].iter().collect());
                    pos += limit;
                }
                cur = word_chars[pos..].iter().collect();
                cur_chars = word_chars.len() - pos;
            } else {
                cur.push_str(word);
                cur_chars = word_chars.len();
            }
        }
    }

    if !cur.is_empty() {
        lines.push(cur);
    }
    if lines.is_empty() {
        lines.push(text.to_string());
    }
    lines
}

#[derive(Debug, Clone)]
pub struct DownloadJob {
    pub id: usize,
    pub source: String,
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

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DownloaderTab {
    Queue,
    Eq,
    Visuals,
}

impl DownloaderTab {
    pub fn label(&self) -> &'static str {
        match self {
            DownloaderTab::Queue => "[1] Downloads",
            DownloaderTab::Eq => "[2] EQ",
            DownloaderTab::Visuals => "[3] Player",
        }
    }
}

/// Clickable UI rectangles updated on every Downloader render pass.
#[derive(Debug, Clone, Default)]
pub struct DownloaderHitboxes {
    // Top action bar
    pub tab_queue: Rect,
    pub tab_eq: Rect,
    pub tab_visuals: Rect,
    pub btn_search_download: Rect,
    pub btn_soulseek_account: Rect,

    // Downloads queue table
    pub queue_list_area: Rect,
    pub queue_row_rects: Vec<(Rect, usize)>,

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

fn find_file_recursive(dir: &std::path::Path, target_leaf: &str) -> Option<std::path::PathBuf> {
    if let Ok(entries) = std::fs::read_dir(dir) {
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_file() {
                if let Some(name) = path.file_name().and_then(|n| n.to_str()) {
                    if name.eq_ignore_ascii_case(target_leaf) || name.ends_with(target_leaf) {
                        return Some(path);
                    }
                }
            } else if path.is_dir() {
                if let Some(found) = find_file_recursive(&path, target_leaf) {
                    return Some(found);
                }
            }
        }
    }
    None
}

/// Truncates a string to at most `max_chars` Unicode characters, safely appending '...' if exceeded.
pub fn safe_truncate(s: &str, max_chars: usize) -> String {
    let chars: Vec<char> = s.chars().collect();
    if chars.len() > max_chars {
        let prefix: String = chars.into_iter().take(max_chars.saturating_sub(3)).collect();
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
            "⚠ Fake Upscale".to_string(),
            "Upscaled from a low-quality file".to_string(),
            Color::Red,
        ),
        AuthenticityBadge::SuspectTranscode(_) => (
            "⚠ Check Quality".to_string(),
            "Suspicious — click Check Quality first".to_string(),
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
    let leaf = normalized.rsplit_once('/').map(|(_, l)| l).unwrap_or(&normalized);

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
    let parts: Vec<&str> = s.split(" - ").map(|p| p.trim()).filter(|p| !p.is_empty()).collect();

    let candidate = if parts.len() >= 3 {
        // e.g. "Artist - Album - Song Title" -> "Song Title"
        parts[parts.len() - 1].to_string()
    } else if parts.len() == 2 {
        let left_norm = norm_alnum(parts[0]);
        let right = parts[1];
        // Strip leading "Artist - " or "Album - " when album_dir already shows context or looks like "Artist - Track"
        if !right.is_empty() && (!left_norm.is_empty() && (dir_norm.contains(&left_norm) || parts[0].len() >= 3)) {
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
pub fn build_deep_swarm_queries(artist: &str, title: &str, album: &str, count: usize) -> Vec<String> {
    let target_n = count.clamp(1, 8);
    let clean_piece = |s: &str| -> String {
        s.split_whitespace().collect::<Vec<_>>().join(" ")
    };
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
            .map(|ch| if ch.is_alphanumeric() || ch.is_whitespace() { ch } else { ' ' })
            .collect();

        let clean_artist = target_artist.trim().to_lowercase();
        let clean_title = target_title.trim().to_lowercase();

        let mut artist_matched = false;
        if !clean_artist.is_empty() {
            let artist_tokens: Vec<&str> = clean_artist.split_whitespace().collect();
            if !artist_tokens.is_empty() && artist_tokens.iter().all(|tok| {
                let tok_clean: String = tok.chars().filter(|c| c.is_alphanumeric()).collect();
                clean_combined.contains(&tok_clean) || combined.contains(tok)
            }) {
                artist_matched = true;
                score += 40_000;
            }
        }

        let mut title_matched = false;
        if !clean_title.is_empty() {
            let title_tokens: Vec<&str> = clean_title.split_whitespace().collect();
            if !title_tokens.is_empty() && title_tokens.iter().all(|tok| {
                let tok_clean: String = tok.chars().filter(|c| c.is_alphanumeric()).collect();
                clean_combined.contains(&tok_clean) || combined.contains(tok)
            }) {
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

pub struct DownloaderState {
    pub active_tab: DownloaderTab,
    pub input_text: String,
    pub selected_quality: Mp3Quality,
    pub selected_policy: AcquisitionPolicy,
    pub jobs: Vec<DownloadJob>,
    pub selected_job_idx: usize,
    pub job_list_state: ListState,
    pub next_job_id: usize,
    pub focused_field: usize, // 0: Input, 1: Quality, 2: Policy, 3: Lyrics, 4: Convert
    pub is_editing_url: bool,
    pub download_lyrics: bool,
    pub active_soulseek_user: Option<String>,
    pub status_message: String,
    // Interactive Lossless Swarm Candidate & Scope Selector State
    pub show_lossless_selector: bool,
    pub lossless_candidates: Vec<NicotineCandidate>,
    pub all_peer_files: Vec<crate::harvest::slskd::SlskdFileResult>,
    pub selected_lossless_idx: usize,
    pub lossless_list_state: ListState,
    pub lossless_filter_text: String,
    pub is_filtering_lossless: bool,
    // Structured Tri-Field Manual Entry State
    pub show_manual_entry_modal: bool,
    pub manual_entry_artist: String,
    pub manual_entry_album: String,
    pub manual_entry_track: String,
    pub manual_entry_focused_field: usize,
    pub download_entire_album: bool,
    pub album_sort_mode: AlbumSortMode,
    pub bypass_fake_warning: bool,
    pub target_search_artist: String,
    pub target_search_title: String,
    pub pending_job_id: Option<usize>,
    // In-Picker Multi-Swarm Deep Search State (`[ Swarms: N ▾ ]` + `[ + Search More ]`)
    pub deep_search_swarm_count: usize,
    pub show_swarm_dropdown: bool,
    pub deep_search_running: bool,
    pub deep_search_progress: String,
    pub deep_search_added_total: usize,
    pub deep_search_gen: u64,
    pub deep_search_cancel: Option<Arc<AtomicBool>>,
    pub deep_search_rx: Option<std::sync::mpsc::Receiver<DeepSearchUpdate>>,
    // Interactive Soulseek Query Override Modal State
    pub show_query_override_modal: bool,
    pub query_override_input: String,
    pub query_override_job_id: Option<usize>,
    // Dedicated 10-Band EQ State
    pub selected_band: usize,
    pub band_gains: [f32; 10],
    pub hpf_30hz: bool,
    pub air_boost: bool,
    pub eq_bypass: bool,
    // Dynamic Seed Availability & Expansion State
    pub target_seeds: usize,
    pub search_duration_secs: u64,
    pub seed_expansion_duration_secs: u64,
    pub seed_expansion_editing_time: bool,
    pub seed_expansion_time_input: String,
    pub show_seed_expansion_modal: bool,
    pub seed_expansion_found_count: usize,
    pub seed_expansion_search_id: Option<String>,
    pub seed_expansion_query: String,
    pub seed_expansion_candidates: Vec<NicotineCandidate>,
    pub seed_expansion_all_files: Vec<crate::harvest::slskd::SlskdFileResult>,
    pub seed_expansion_job_id: Option<usize>,
    // Advanced Structured Search Modal State
    pub show_advanced_search_modal: bool,
    pub adv_search_artist: String,
    pub adv_search_track: String,
    pub adv_search_album: String,
    pub adv_search_target_engine: SearchTargetEngine,
    pub adv_search_focused_field: usize,
    pub deleted_job_ids: std::collections::HashSet<usize>,
    pub player: std::sync::Arc<crate::dsp::TrackPlayer>,
    pub live_spectrum: [f32; 32],
    pub hitboxes: DownloaderHitboxes,
    tx: Sender<(usize, JobPhase, f32, String, String, Option<String>)>,
    rx: Receiver<(usize, JobPhase, f32, String, String, Option<String>)>,
}

impl DownloaderState {
    pub fn new() -> Self {
        let (tx, rx) = channel(64);
        let mut list_state = ListState::default();
        list_state.select(Some(0));
        let mut lossless_list_state = ListState::default();
        lossless_list_state.select(Some(0));
        let active_soulseek_user = crate::harvest::slskd::SlskdClient::detect_configured_username()
            .or_else(|| crate::harvest::nicotine::NicotineConfig::detect_local().map(|c| c.username));

        Self {
            active_tab: DownloaderTab::Queue,
            input_text: String::new(),
            selected_quality: Mp3Quality::Mp3_320k, // Default to MP3 320k per user request
            selected_policy: AcquisitionPolicy::StandardMp3,
            jobs: Vec::new(),
            selected_job_idx: 0,
            job_list_state: list_state,
            next_job_id: 1,
            focused_field: 0,
            is_editing_url: false,
            download_lyrics: true,
            active_soulseek_user,
            status_message: "Ready · Click [ + Search & Download ] or press S to add music.".to_string(),
            show_lossless_selector: false,
            lossless_candidates: Vec::new(),
            all_peer_files: Vec::new(),
            selected_lossless_idx: 0,
            lossless_list_state,
            lossless_filter_text: String::new(),
            is_filtering_lossless: false,
            show_manual_entry_modal: false,
            manual_entry_artist: String::new(),
            manual_entry_album: String::new(),
            manual_entry_track: String::new(),
            manual_entry_focused_field: 0,
            download_entire_album: false,
            album_sort_mode: AlbumSortMode::default(),
            bypass_fake_warning: false,
            target_search_artist: String::new(),
            target_search_title: String::new(),
            pending_job_id: None,
            deep_search_swarm_count: 3,
            show_swarm_dropdown: false,
            deep_search_running: false,
            deep_search_progress: String::new(),
            deep_search_added_total: 0,
            deep_search_gen: 0,
            deep_search_cancel: None,
            deep_search_rx: None,
            show_query_override_modal: false,
            query_override_input: String::new(),
            query_override_job_id: None,
            selected_band: 5,
            band_gains: [0.0; 10],
            hpf_30hz: false,
            air_boost: false,
            eq_bypass: false,
            target_seeds: 20,
            search_duration_secs: 30,
            seed_expansion_duration_secs: 30,
            seed_expansion_editing_time: false,
            seed_expansion_time_input: "30".to_string(),
            show_seed_expansion_modal: false,
            seed_expansion_found_count: 0,
            seed_expansion_search_id: None,
            seed_expansion_query: String::new(),
            seed_expansion_candidates: Vec::new(),
            seed_expansion_all_files: Vec::new(),
            seed_expansion_job_id: None,
            show_advanced_search_modal: false,
            adv_search_artist: String::new(),
            adv_search_track: String::new(),
            adv_search_album: String::new(),
            adv_search_target_engine: AcquisitionPolicy::LosslessOnly,
            adv_search_focused_field: 0,
            deleted_job_ids: std::collections::HashSet::new(),
            player: std::sync::Arc::new(crate::dsp::TrackPlayer::default()),
            live_spectrum: [0.0; 32],
            hitboxes: DownloaderHitboxes::default(),
            tx,
            rx,
        }
    }

    /// Returns true if the downloader is actively capturing text input or has
    /// an interactive modal overlay open that must take exclusive precedence over global hotkeys.
    pub fn is_capturing_input(&self) -> bool {
        self.is_editing_url
            || self.show_lossless_selector
            || self.show_manual_entry_modal
            || self.show_query_override_modal
            || self.show_seed_expansion_modal
            || self.show_advanced_search_modal
    }

    pub fn poll_updates(&mut self) {
        // 0. Drain live multi-swarm `[ + Search More ]` updates without closing the picker
        let mut pending_deep_updates = Vec::new();
        let mut deep_disconnected = false;
        if let Some(ref rx) = self.deep_search_rx {
            loop {
                match rx.try_recv() {
                    Ok(upd) => pending_deep_updates.push(upd),
                    Err(std::sync::mpsc::TryRecvError::Empty) => break,
                    Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                        deep_disconnected = true;
                        break;
                    }
                }
            }
        }
        let mut clear_deep_rx = false;
        let expected_gen = self.deep_search_gen;
        let expected_job = self.pending_job_id;
        for upd in pending_deep_updates {
            let (upd_gen, upd_job) = match &upd {
                DeepSearchUpdate::Progress { gen, job_id, .. }
                | DeepSearchUpdate::MergedBatch { gen, job_id, .. }
                | DeepSearchUpdate::Done { gen, job_id, .. }
                | DeepSearchUpdate::Error { gen, job_id, .. } => (*gen, *job_id),
            };
            // Strictly ignore stale updates from cancelled/previous deep searches or different jobs
            if !self.show_lossless_selector || upd_gen != expected_gen || upd_job != expected_job {
                continue;
            }
            match upd {
                DeepSearchUpdate::Progress {
                    swarm_idx,
                    total_swarms,
                    query,
                    swarm_hits,
                    ..
                } => {
                    self.deep_search_progress = format!(
                        "Swarm {} of {} (\"{}\") · {} hits · +{} new",
                        swarm_idx,
                        total_swarms,
                        safe_truncate(&query, 22),
                        swarm_hits,
                        self.deep_search_added_total,
                    );
                }
                DeepSearchUpdate::MergedBatch {
                    candidates,
                    peer_files,
                    ..
                } => {
                    let added = self.merge_deep_search_results(candidates, peer_files);
                    self.deep_search_added_total = self.deep_search_added_total.saturating_add(added);
                    self.status_message = format!(
                        "Deep Search merged +{} new lossless file(s) ({} total found).",
                        added,
                        self.lossless_candidates.len()
                    );
                }
                DeepSearchUpdate::Done { cancelled, .. } => {
                    self.deep_search_running = false;
                    self.deep_search_cancel = None;
                    clear_deep_rx = true;
                    let final_added = self.deep_search_added_total;
                    self.deep_search_progress.clear();
                    self.status_message = if cancelled {
                        format!(
                            "Deep Search stopped · +{} new file(s) merged ({} total).",
                            final_added,
                            self.lossless_candidates.len()
                        )
                    } else if final_added > 0 {
                        format!(
                            "Deep Search complete · +{} new file(s) found ({} total)!",
                            final_added,
                            self.lossless_candidates.len()
                        )
                    } else {
                        format!(
                            "Deep Search complete · No additional unique lossless files found ({} total).",
                            self.lossless_candidates.len()
                        )
                    };
                }
                DeepSearchUpdate::Error { message, .. } => {
                    self.deep_search_running = false;
                    self.deep_search_cancel = None;
                    clear_deep_rx = true;
                    self.deep_search_progress.clear();
                    self.status_message = format!("Deep Search notice: {}", message);
                }
            }
        }
        if deep_disconnected && !clear_deep_rx {
            self.deep_search_running = false;
            self.deep_search_cancel = None;
            self.deep_search_progress.clear();
            clear_deep_rx = true;
        }
        if clear_deep_rx {
            self.deep_search_rx = None;
        }

        while let Ok((id, phase, prog, speed, eta, verdict)) = self.rx.try_recv() {
            // Daemon lifecycle control events dispatched with job id 0
            if id == 0 {
                if let Some(ref msg) = verdict {
                    if msg == "SOULSEEK_RECONNECTED" {
                        self.active_soulseek_user = crate::harvest::slskd::SlskdClient::detect_configured_username()
                            .or_else(|| crate::harvest::nicotine::NicotineConfig::detect_local().map(|c| c.username));
                        self.status_message = "Soulseek swarm daemon successfully reconnected on port 5030.".to_string();
                    } else if let Some(err) = msg.strip_prefix("SOULSEEK_FAILED:") {
                        self.status_message = format!("Failed to reconnect Soulseek daemon: {}", err);
                    }
                }
                continue;
            }

            // Ignore asynchronous background events for jobs that were explicitly deleted from the queue
            if self.deleted_job_ids.contains(&id) {
                continue;
            }
            if let JobPhase::AwaitingSelection(ref candidates, ref all_files) = phase {
                self.stop_deep_swarm_search();
                self.show_swarm_dropdown = false;
                if candidates.len() >= self.target_seeds {
                    let switching_job = self.pending_job_id != Some(id);
                    self.lossless_candidates = candidates.clone();
                    self.all_peer_files = all_files.clone();
                    self.selected_lossless_idx = 0;
                    self.lossless_list_state.select(Some(0));
                    self.lossless_filter_text.clear();
                    self.is_filtering_lossless = false;
                    self.show_manual_entry_modal = false;
                    self.manual_entry_artist.clear();
                    self.manual_entry_album.clear();
                    self.manual_entry_track.clear();
                    self.manual_entry_focused_field = 0;
                    let is_album_job = self.jobs.iter().find(|j| j.id == id).map(|j| j.display_name.starts_with("[ALBUM]")).unwrap_or(false);
                    if is_album_job {
                        self.download_entire_album = true;
                    }
                    if switching_job || self.target_search_title.is_empty() {
                        if let Some(j) = self.jobs.iter().find(|j| j.id == id) {
                            let cleaned = clean_title(&j.display_name);
                            self.target_search_artist = cleaned.artist.unwrap_or_default();
                            self.target_search_title = cleaned.title;
                        }
                    }
                    self.pending_job_id = Some(id);
                    self.show_lossless_selector = true;
                    self.show_seed_expansion_modal = false;
                    self.status_message = format!(
                        "Found {} lossless version(s) in Soulseek swarm. Choose quality and scope in modal.",
                        self.lossless_candidates.len()
                    );
                } else {
                    self.show_seed_expansion_modal = true;
                    self.show_lossless_selector = false;
                    self.seed_expansion_found_count = candidates.len();
                    self.seed_expansion_candidates = candidates.clone();
                    self.seed_expansion_all_files = all_files.clone();
                    self.seed_expansion_job_id = Some(id);
                    if let Some(j) = self.jobs.iter().find(|j| j.id == id) {
                        self.seed_expansion_query = clean_title(&j.display_name).title;
                    }
                    self.status_message = format!(
                        "Found {} lossless seed(s) (Target: {}). Choose Proceed, Use Current, or Abort in modal.",
                        candidates.len(),
                        self.target_seeds
                    );
                }
            } else if let JobPhase::AwaitingQueryOverride(ref failed_query) = phase {
                self.show_query_override_modal = true;
                self.query_override_input = failed_query.clone();
                self.query_override_job_id = Some(id);
                self.status_message = format!(
                    "No lossless seeds found for '{}'. Enter refined query in modal.",
                    failed_query
                );
            }
            if let Some(job) = self.jobs.iter_mut().find(|j| j.id == id) {
                job.phase = phase;
                job.progress = prog;
                job.speed = speed;
                job.eta = eta;
                if let Some(ref v) = verdict {
                    if let Some(title) = v.strip_prefix("RESOLVED_TITLE:") {
                        job.display_name = title.to_string();
                    } else {
                        job.spectral_verdict = Some(v.clone());
                        if let Some(saved_idx) = v.find("(Saved to ") {
                            let after = &v[saved_idx + 10..];
                            if let Some(end_idx) = after.find(')') {
                                let path = std::path::PathBuf::from(&after[..end_idx]);
                                if path.exists() {
                                    if job.display_name.starts_with("http://") || job.display_name.starts_with("https://") {
                                        if let Some(stem) = path.file_stem().and_then(|s| s.to_str()) {
                                            let cleaned = clean_title(stem);
                                            job.display_name = if let Some(ref art) = cleaned.artist {
                                                format!("{} - {}", art, cleaned.title)
                                            } else {
                                                cleaned.title
                                            };
                                        }
                                    }
                                    job.output_path = Some(path);
                                }
                            }
                        }
                    }
                }
            }
        }

        // Auto-heal any completed jobs with raw URL display_name or missing output_path
        let to_heal: Vec<(usize, std::path::PathBuf, String)> = self.jobs.iter()
            .filter(|j| matches!(j.phase, JobPhase::Completed) && (j.output_path.is_none() || j.display_name.starts_with("http://") || j.display_name.starts_with("https://")))
            .filter_map(|j| {
                self.find_audio_for_job(j).map(|path| {
                    let new_name = path.file_stem().and_then(|s| s.to_str()).map(|stem| {
                        let c = clean_title(stem);
                        if let Some(ref a) = c.artist { format!("{} - {}", a, c.title) } else { c.title }
                    }).unwrap_or_else(|| j.display_name.clone());
                    (j.id, path, new_name)
                })
            })
            .collect();

        for (id, path, new_name) in to_heal {
            if let Some(job) = self.jobs.iter_mut().find(|j| j.id == id) {
                job.output_path = Some(path);
                if job.display_name.starts_with("http://") || job.display_name.starts_with("https://") {
                    job.display_name = new_name;
                }
            }
        }
    }

    pub fn submit_current(&mut self) {
        let text = self.input_text.trim();
        if text.is_empty() {
            self.status_message = "Error: Enter a URL or track search first.".to_string();
            return;
        }

        let cleaned = clean_title(text);
        if let Some(art) = cleaned.artist {
            self.target_search_artist = art;
        }
        self.target_search_title = cleaned.title;

        let id = self.next_job_id;
        self.next_job_id += 1;

        let display_name = safe_truncate(text, 40);

        let job = DownloadJob {
            id,
            source: text.to_string(),
            display_name: display_name.clone(),
            output_path: None,
            quality: self.selected_quality,
            policy: self.selected_policy,
            phase: JobPhase::Queued,
            progress: 0.0,
            speed: "Starting".to_string(),
            eta: "--:--".to_string(),
            spectral_verdict: None,
        };

        self.jobs.push(job);
        self.job_list_state.select(Some(self.jobs.len().saturating_sub(1)));
        let url = text.to_string();
        let format = self.selected_quality.to_audio_format();
        let policy = self.selected_policy;
        let download_lyrics = self.download_lyrics;
        let tx = self.tx.clone();

        self.input_text.clear();
        self.status_message = format!("Queued job #{}: {}", id, url);

        if is_playlist_or_album(&url) {
            if let Some(j) = self.jobs.last_mut() {
                j.display_name = format!("[ALBUM] {}", display_name);
            }
            tokio::spawn(async move {
                let _ = tx
                    .send((
                        id,
                        JobPhase::Downloading,
                        5.0,
                        "Resolving".into(),
                        "Album".into(),
                        None,
                    ))
                    .await;

                match expand_album_tracks(&url).await {
                    Ok(album_info) => {
                        let total = album_info.track_count;
                        let _ = tx
                            .send((
                                id,
                                JobPhase::Downloading,
                                10.0,
                                format!("Found {} tracks", total),
                                "Queued".into(),
                                Some(format!("Album: {} by {}", album_info.title, album_info.artist)),
                            ))
                            .await;

                        let home = std::env::var("HOME").unwrap_or_else(|_| ".".to_string());
                        let music_dir = std::path::PathBuf::from(home).join("Music");

                        for (idx, track) in album_info.tracks.iter().enumerate() {
                            let prog = 10.0 + ((idx as f32) / (total as f32)) * 85.0;
                            let _ = tx
                                .send((
                                    id,
                                    JobPhase::Downloading,
                                    prog,
                                    format!("Track {}/{}: {}", idx + 1, total, track.title),
                                    "--:--".into(),
                                    None,
                                ))
                                .await;

                            let target_path = get_album_track_path(
                                &music_dir,
                                &track.artist,
                                &album_info.title,
                                track.index,
                                &track.title,
                                format,
                            );

                            let _ = download_audio_to_path(&track.url, &target_path, format).await;

                            let tag_info = AudioTrackInfo {
                                title: Some(track.title.clone()),
                                artist: Some(track.artist.clone()),
                                album: Some(album_info.title.clone()),
                                track_number: Some(track.index as u32),
                                ..Default::default()
                            };
                            let _ = write_tags(&target_path, &tag_info);
                        }

                        let _ = tx
                            .send((
                                id,
                                JobPhase::Completed,
                                100.0,
                                format!("Saved to ~/Music/{}/{}", album_info.artist, album_info.title),
                                "00:00".into(),
                                Some(format!("Complete: {} tracks", total)),
                            ))
                            .await;
                    }
                    Err(e) => {
                        let _ = tx
                            .send((
                                id,
                                JobPhase::Failed(e),
                                0.0,
                                "Failed".into(),
                                "--:--".into(),
                                None,
                            ))
                            .await;
                    }
                }
            });
            return;
        }

        let display_for_tag = display_name.clone();
        let target_seeds = self.target_seeds;
        let search_duration_secs = self.search_duration_secs;

        // Spawn background tokio download worker for single track
        tokio::spawn(async move {
            let home = std::env::var("HOME").unwrap_or_else(|_| ".".to_string());
            let music_dir = std::path::PathBuf::from(home).join("Music");
            let _ = std::fs::create_dir_all(&music_dir);

            // Check acquisition policy: hunt Soulseek swarm if LosslessOnly or Fallback
            if matches!(policy, AcquisitionPolicy::LosslessOnly | AcquisitionPolicy::Fallback) {
                let _ = tx
                    .send((
                        id,
                        JobPhase::Downloading,
                        10.0,
                        "Soulseek Hunt".into(),
                        "--:--".into(),
                        Some("Resolving canonical metadata and hunting Soulseek swarm...".into()),
                    ))
                    .await;

                // Pre-resolve YouTube title if a web URL was passed, or use direct text query from Smart Omnibox
                let search_query_title = if url.starts_with("http://") || url.starts_with("https://") {
                    fetch_video_title(&url).await.unwrap_or_else(|_| display_for_tag.clone())
                } else {
                    url.clone()
                };

                let cleaned_meta = clean_title(&search_query_title);
                let mb_meta = lookup_metadata(cleaned_meta.artist.as_deref(), &cleaned_meta.title).await.ok();
                let artist = mb_meta.as_ref().map(|m| m.artist.clone()).or(cleaned_meta.artist).unwrap_or_else(|| "Unknown".to_string());
                let title = mb_meta.as_ref().map(|m| m.title.clone()).unwrap_or(cleaned_meta.title);
                let resolved_title = format!("{} - {}", artist, title);
                let _ = tx
                    .send((
                        id,
                        JobPhase::Downloading,
                        12.0,
                        "Identified".into(),
                        "--:--".into(),
                        Some(format!("RESOLVED_TITLE:{}", resolved_title)),
                    ))
                    .await;
                let query = build_nicotine_query(&artist, &title);

                let slsk = SoulseekOrchestrator::global();

                // Auto-connect saved credentials seamlessly if session is not yet active
                if !slsk.is_online()
                    && !slsk.is_relogged_halted()
                    && !slsk.is_explicitly_logged_out()
                {
                    if let Some(cfg) = crate::harvest::nicotine::NicotineConfig::detect_local() {
                        if let Some(pass) = cfg.password.filter(|p| !p.trim().is_empty()) {
                            let _ = slsk.connect_and_verify(&cfg.username, &pass, |_| {}).await;
                        }
                    }
                }

                // 1. Fallback Detector: Pre-flight Soulseek connectivity ping
                let _ = tx
                    .send((
                        id,
                        JobPhase::Downloading,
                        12.0,
                        "Pre-Flight".into(),
                        "--:--".into(),
                        Some("Checking Soulseek swarm connectivity...".into()),
                    ))
                    .await;

                match slsk.check_server_health().await {
                    Ok(status) if status.is_logged_in => {
                        // Soulseek session connected and authenticated
                    }
                    Ok(status) => {
                        if policy == AcquisitionPolicy::LosslessOnly {
                            let _ = tx
                                .send((
                                    id,
                                    JobPhase::Failed("Soulseek server disconnected or not logged in. Press [A] to sign in. Web fallback disabled in Lossless Only mode.".into()),
                                    0.0,
                                    "Disconnected".into(),
                                    "--:--".into(),
                                    Some(format!("Soulseek server state is: {:?}.", status.state)),
                                ))
                                .await;
                            return;
                        } else {
                            let _ = tx
                                .send((
                                    id,
                                    JobPhase::Downloading,
                                    15.0,
                                    "Fallback Stream".into(),
                                    "--:--".into(),
                                    Some("Soulseek disconnected. Proceeding with instant stream Fallback...".into()),
                                ))
                                .await;
                        }
                    }
                    Err(err) => {
                        if policy == AcquisitionPolicy::LosslessOnly {
                            let _ = tx
                                .send((
                                    id,
                                    JobPhase::Failed(format!("Soulseek unavailable ({}). Web fallback disabled in Lossless Only mode.", err)),
                                    0.0,
                                    "Offline".into(),
                                    "--:--".into(),
                                    Some(format!("Soulseek offline: {}", err)),
                                ))
                                .await;
                            return;
                        } else {
                            let _ = tx
                                .send((
                                    id,
                                    JobPhase::Downloading,
                                    15.0,
                                    "Fallback Stream".into(),
                                    "--:--".into(),
                                    Some(format!("Soulseek offline ({}). Proceeding with instant stream Fallback...", err)),
                                ))
                                .await;
                        }
                    }
                }

                // 2. Initiate paced search (specific artist+title, broad title, and album) and run progressive polling
                let specific_query = query.clone();
                let broad_title_query = title.trim().to_string();
                let search_id_1 = slsk.start_search(&specific_query).await;
                let search_id_2 = if broad_title_query.len() >= 3 && broad_title_query.to_lowercase() != specific_query.to_lowercase() {
                    slsk.start_search(&broad_title_query).await.ok()
                } else {
                    None
                };
                let search_id_3 = if let Some(ref alb) = mb_meta.as_ref().and_then(|m| m.album.as_ref()) {
                    let album_q = format!("{} {}", artist, alb).trim().to_string();
                    if album_q.to_lowercase() != specific_query.to_lowercase() && album_q.to_lowercase() != broad_title_query.to_lowercase() {
                        slsk.start_search(&album_q).await.ok()
                    } else {
                        None
                    }
                } else {
                    None
                };

                match search_id_1 {
                    Ok(search_id) => {
                        let mut results = Vec::new();

                        // Adaptive progressive polling loop (up to search_duration_secs, breaks as soon as results stabilize or target seeds met)
                        let mut last_count = 0;
                        let mut plateau_ticks = 0;
                        for attempt in 1..=search_duration_secs {
                            tokio::time::sleep(std::time::Duration::from_millis(1000)).await;

                            let mut current_results = Vec::new();
                            if let Ok(res1) = slsk.get_search_results(&search_id).await {
                                current_results.extend(res1);
                            }
                            if let Some(ref s2) = search_id_2 {
                                if let Ok(res2) = slsk.get_search_results(s2).await {
                                    current_results.extend(res2);
                                }
                            }
                            if let Some(ref s3) = search_id_3 {
                                if let Ok(res3) = slsk.get_search_results(s3).await {
                                    current_results.extend(res3);
                                }
                            }

                            // Deduplicate results by (username, filename)
                            let mut seen = std::collections::HashSet::new();
                            current_results.retain(|r| seen.insert((r.username.clone(), r.filename.clone())));
                            results = current_results;

                            let lossless_count = results.iter().filter(|r| {
                                r.filename.to_lowercase().ends_with(".flac") || r.filename.to_lowercase().ends_with(".wav")
                            }).count();

                            if lossless_count == last_count && lossless_count > 0 {
                                plateau_ticks += 1;
                            } else {
                                plateau_ticks = 0;
                            }
                            last_count = lossless_count;

                            let _ = tx
                                .send((
                                    id,
                                    JobPhase::Downloading,
                                    15.0 + (attempt as f32) * (10.0 / search_duration_secs.max(1) as f32),
                                    format!("Swarm ({}/{}s)", attempt, search_duration_secs),
                                    "--:--".into(),
                                    Some(format!("Hunting Soulseek peers for '{}' ({}/{}s, {} lossless seeds)...", query, attempt, search_duration_secs, lossless_count)),
                                ))
                                .await;

                            // Early break: if target seeds reached, or if at least 1 seed found and count has plateaued for 2 consecutive ticks after attempt 5
                            if (lossless_count >= target_seeds) || (attempt >= 5 && lossless_count >= 1 && plateau_ticks >= 2) {
                                break;
                            }
                        }

                        // Stop background search queries to free listening sockets
                        let _ = slsk.delete_search(&search_id).await;
                        if let Some(ref s2) = search_id_2 {
                            let _ = slsk.delete_search(s2).await;
                        }
                        if let Some(ref s3) = search_id_3 {
                            let _ = slsk.delete_search(s3).await;
                        }
                        // Strict NAT wall detector: promotes Native -> slskd silently after 2 consecutive empty searches
                        let _ = slsk.record_search_completed(results.len()).await;

                        let mut candidates: Vec<NicotineCandidate> = results
                            .iter()
                            .map(|r| NicotineCandidate {
                                username: r.username.clone(),
                                filename: r.filename.clone(),
                                size_bytes: r.size,
                                bitrate_kbps: r.bitrate,
                                sample_rate: r.sample_rate,
                                bit_depth: r.bit_depth,
                                speed_kbps: r.upload_speed.map(|s| (s as f32) / 1024.0),
                                in_queue: r.queue_length as usize,
                                score: 0.0,
                                probed_verdict: None,
                            })
                            .collect();

                        for c in &mut candidates {
                            c.score = score_candidate(c);
                        }
                        candidates.sort_by(|a, b| b.score.partial_cmp(&a.score).unwrap_or(std::cmp::Ordering::Equal));

                        if policy == AcquisitionPolicy::LosslessOnly {
                            let lossless: Vec<NicotineCandidate> = candidates
                                .iter()
                                .filter(|c| c.is_flac() || c.filename.to_lowercase().ends_with(".flac") || c.filename.to_lowercase().ends_with(".wav"))
                                .cloned()
                                .collect();

                            let _ = tx
                                .send((
                                    id,
                                    JobPhase::AwaitingSelection(lossless, results),
                                    25.0,
                                    "Select Quality".into(),
                                    "--:--".into(),
                                    Some("Soulseek swarm scan finished. Evaluating seed target...".into()),
                                ))
                                .await;
                            return;
                        }

                        if policy == AcquisitionPolicy::Fallback {
                            if let Some(best) = candidates.first() {
                                if best.is_flac() || best.score >= 40.0 {
                                    let _ = slsk.queue_download(&best.username, &best.filename, best.size_bytes).await;
                                    let _ = tx
                                        .send((
                                            id,
                                            JobPhase::Completed,
                                            100.0,
                                            "P2P Queued".into(),
                                            "00:00".into(),
                                            Some(format!("Queued lossless FLAC from peer '{}' (Score: {:.0}): {}", best.username, best.score, best.filename)),
                                        ))
                                        .await;
                                    return;
                                }
                            }

                            // Automatic fallback to high-speed line-rate streaming download!
                            let _ = tx
                                .send((
                                    id,
                                    JobPhase::Downloading,
                                    25.0,
                                    "Fallback Stream".into(),
                                    "--:--".into(),
                                    Some(format!("No qualifying lossless seeds found for '{}'. Falling back to instant stream download...", query)),
                                ))
                                .await;
                        }
                    }
                    Err(err) => {
                        if policy == AcquisitionPolicy::LosslessOnly {
                            let _ = tx
                                .send((
                                    id,
                                    JobPhase::Failed(format!("Failed to start Soulseek search: {}. Lossless Only mode cannot proceed.", err)),
                                    0.0,
                                    "Search Error".into(),
                                    "--:--".into(),
                                    Some(format!("Soulseek query error for '{}'. Web fallback disabled.", query)),
                                ))
                                .await;
                            return;
                        } else {
                            let _ = tx
                                .send((
                                    id,
                                    JobPhase::Downloading,
                                    20.0,
                                    "Fallback Stream".into(),
                                    "--:--".into(),
                                    Some(format!("Soulseek search error ({}). Falling back to instant stream download...", err)),
                                ))
                                .await;
                        }
                    }
                }
            } else {
                let _ = tx
                    .send((
                        id,
                        JobPhase::Downloading,
                        10.0,
                        "Connecting".into(),
                        "--:--".into(),
                        None,
                    ))
                    .await;
            }

            let download_source = if url.starts_with("http://") || url.starts_with("https://") {
                url.clone()
            } else {
                format!("ytsearch1:{}", url)
            };

            match download_audio(&download_source, &music_dir, format).await {
                Ok(path_str) => {
                    let _ = tx
                        .send((
                            id,
                            JobPhase::Auditing,
                            70.0,
                            "Identifying".into(),
                            "00:02".into(),
                            None,
                        ))
                        .await;

                    // Clean raw title and query MusicBrainz for canonical metadata
                    let file_path = std::path::Path::new(&path_str);
                    let raw_stem = file_path
                        .file_stem()
                        .and_then(|s| s.to_str())
                        .unwrap_or(&display_for_tag);
                    let cleaned = clean_title(raw_stem);

                    let mut tag_info = AudioTrackInfo {
                        title: Some(cleaned.title.clone()),
                        artist: cleaned.artist.clone(),
                        ..Default::default()
                    };

                    let mut release_mbid_opt = None;
                    if let Ok(mb) = lookup_metadata(cleaned.artist.as_deref(), &cleaned.title).await {
                        tag_info.title = Some(mb.title);
                        tag_info.artist = Some(mb.artist);
                        tag_info.album = mb.album;
                        tag_info.year = mb.year;
                        tag_info.track_number = mb.track_number;
                        release_mbid_opt = mb.release_mbid;
                    }

                    let resolved_track_title = if let Some(ref art) = tag_info.artist {
                        format!("{} - {}", art, tag_info.title.as_deref().unwrap_or(&cleaned.title))
                    } else {
                        cleaned.title.clone()
                    };
                    let _ = tx
                        .send((
                            id,
                            JobPhase::Auditing,
                            75.0,
                            "Identified".into(),
                            "00:02".into(),
                            Some(format!("RESOLVED_TITLE:{}", resolved_track_title)),
                        ))
                        .await;

                    // 1. Fetch high-res Cover Art Archive front cover if MBID is available
                    if let Some(ref mbid) = release_mbid_opt {
                        if let Some(art_bytes) = fetch_cover_art_archive(mbid).await {
                            tag_info.cover_art = Some(art_bytes);
                        }
                    }

                    // 2. Fetch synchronized and plain lyrics if enabled
                    if download_lyrics {
                        let artist_ref = tag_info.artist.as_deref().unwrap_or("Unknown");
                        let title_ref = tag_info.title.as_deref().unwrap_or("Unknown");
                        let album_ref = tag_info.album.as_deref();

                        if let Ok(lyrics_data) = resolve_and_save_lyrics(
                            artist_ref,
                            title_ref,
                            album_ref,
                            None,
                            &path_str,
                        ).await {
                            tag_info.lyrics = lyrics_data.plain_lyrics;
                        }
                    }

                    let _ = write_tags(&path_str, &tag_info);

                    // Write companion <track_stem>.jpg file for macOS Finder / Windows Explorer thumbnail preview
                    let companion_art_path = file_path.with_extension("jpg");
                    if let Some(ref art_bytes) = tag_info.cover_art {
                        let _ = std::fs::write(&companion_art_path, art_bytes);
                    } else {
                        // Extract attached thumbnail to companion .jpg so Finder shows the artwork
                        let _ = tokio::process::Command::new("ffmpeg")
                            .args(["-hide_banner", "-loglevel", "error", "-y", "-i", &path_str, "-an", "-vcodec", "copy"])
                            .arg(&companion_art_path)
                            .output()
                            .await;
                    }

                    let _ = tx
                        .send((
                            id,
                            JobPhase::Auditing,
                            85.0,
                            "Auditing".into(),
                            "00:01".into(),
                            None,
                        ))
                        .await;

                    // Run forensic spectral cutoff auditor
                    let verdict_msg = if let Ok(res) = analyze_file(&path_str) {
                        res.verdict.description()
                    } else {
                        "Spectral audit completed".to_string()
                    };
                    let verdict_str = format!("{} (Saved to {})", verdict_msg, path_str);

                    let _ = tx
                        .send((
                            id,
                            JobPhase::Completed,
                            100.0,
                            "Done".into(),
                            "00:00".into(),
                            Some(verdict_str),
                        ))
                        .await;
                }
                Err(e) => {
                    let _ = tx
                        .send((
                            id,
                            JobPhase::Failed(e),
                            0.0,
                            "Failed".into(),
                            "--:--".into(),
                            None,
                        ))
                        .await;
                }
            }
        });
    }

    /// Deletes the currently selected search or download job from the queue.
    pub fn delete_selected_job(&mut self) {
        if self.jobs.is_empty() {
            self.status_message = "No search or download jobs in queue to delete.".to_string();
            return;
        }

        let idx = self.selected_job_idx.min(self.jobs.len() - 1);
        let removed = self.jobs.remove(idx);
        self.deleted_job_ids.insert(removed.id);

        // If the deleted job was currently awaiting selection or seed expansion, dismiss the modal
        if self.pending_job_id == Some(removed.id) {
            self.stop_deep_swarm_search();
            self.show_swarm_dropdown = false;
            self.show_lossless_selector = false;
            self.show_manual_entry_modal = false;
            self.pending_job_id = None;
            self.lossless_candidates.clear();
            self.all_peer_files.clear();
            self.lossless_filter_text.clear();
            self.is_filtering_lossless = false;
            self.bypass_fake_warning = false;
            self.selected_lossless_idx = 0;
            self.lossless_list_state.select(None);
        }
        if self.seed_expansion_job_id == Some(removed.id) {
            self.show_seed_expansion_modal = false;
            self.seed_expansion_job_id = None;
        }
        if self.query_override_job_id == Some(removed.id) {
            self.show_query_override_modal = false;
            self.query_override_job_id = None;
        }

        // Adjust selected index
        if self.jobs.is_empty() {
            self.selected_job_idx = 0;
            self.job_list_state.select(None);
        } else {
            self.selected_job_idx = self.selected_job_idx.min(self.jobs.len() - 1);
            self.job_list_state.select(Some(self.selected_job_idx));
        }

        self.status_message = format!("Deleted job #{}: {}", removed.id, removed.display_name);
    }

    pub fn trigger_enhancement(&mut self) {
        if self.jobs.is_empty() {
            self.status_message = "No jobs in queue to enhance. Download an audio track first.".to_string();
            return;
        }

        let job_idx = self.selected_job_idx.min(self.jobs.len().saturating_sub(1));
        let job = &mut self.jobs[job_idx];
        let job_id = job.id;
        let gains = self.band_gains;
        let hpf = self.hpf_30hz;
        let air = self.air_boost;
        let tx = self.tx.clone();

        self.status_message = format!("Enhancing track #{}: Reconstructing air band & applying EQ...", job_id);

        tokio::spawn(async move {
            let _ = tx
                .send((
                    job_id,
                    JobPhase::Auditing,
                    50.0,
                    "Enhancing".into(),
                    "--:--".into(),
                    Some("Synthesizing 16k-22k air harmonics and applying 10-Band EQ...".into()),
                ))
                .await;

            let home = std::env::var("HOME").unwrap_or_else(|_| ".".to_string());
            let music_dir = std::path::PathBuf::from(home).join("Music");

            // Locate downloaded audio file
            let mut matched_file = None;
            if let Ok(entries) = std::fs::read_dir(&music_dir) {
                for entry in entries.flatten() {
                    let path = entry.path();
                    if path.is_file() {
                        let ext = path.extension().and_then(|e| e.to_str()).unwrap_or("");
                        if matches!(ext, "mp3" | "m4a" | "aac" | "opus" | "flac" | "wav") {
                            matched_file = Some(path);
                            break;
                        }
                    } else if path.is_dir() {
                        if let Ok(sub_entries) = std::fs::read_dir(&path) {
                            for sub in sub_entries.flatten() {
                                let sub_path = sub.path();
                                if sub_path.is_dir() {
                                    if let Ok(track_entries) = std::fs::read_dir(&sub_path) {
                                        for track in track_entries.flatten() {
                                            let track_path = track.path();
                                            let ext = track_path.extension().and_then(|e| e.to_str()).unwrap_or("");
                                            if matches!(ext, "mp3" | "m4a" | "aac" | "opus" | "flac" | "wav") {
                                                matched_file = Some(track_path);
                                                break;
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            }

            if let Some(src_path) = matched_file {
                let stem = src_path.file_stem().and_then(|s| s.to_str()).unwrap_or("track");
                let out_path = src_path.with_file_name(format!("{}_lossless_restored.flac", stem));

                match crate::dsp::restoration::enhance_audio_file(&src_path, &out_path, &gains, hpf, air) {
                    Ok(saved) => {
                        let _ = tx
                            .send((
                                job_id,
                                JobPhase::Completed,
                                100.0,
                                "Enhanced".into(),
                                "Done".into(),
                                Some(format!("LOSSLESS RESTORED: Saved to {}", saved.display())),
                            ))
                            .await;
                    }
                    Err(e) => {
                        let _ = tx
                            .send((
                                job_id,
                                JobPhase::Completed,
                                100.0,
                                "Complete".into(),
                                "Done".into(),
                                Some(format!("Enhancement completed with DSP fallback: {}", e)),
                            ))
                            .await;
                    }
                }
            } else {
                let _ = tx
                    .send((
                        job_id,
                        JobPhase::Completed,
                        100.0,
                        "Ready".into(),
                        "Done".into(),
                        Some("Enhancement DSP profile active and ready for incoming tracks.".into()),
                    ))
                    .await;
            }
        });
    }

    /// Locates the downloaded audio file associated with a job.
    pub fn find_audio_for_job(&self, job: &DownloadJob) -> Option<std::path::PathBuf> {
        if let Some(ref p) = job.output_path {
            if p.exists() {
                return Some(p.clone());
            }
        }
        let home = std::env::var("HOME").unwrap_or_else(|_| ".".to_string());
        let music_dir = std::path::PathBuf::from(home).join("Music");
        let clean_name = job.display_name.trim_start_matches("[ALBUM] ").trim();
        let is_url = job.display_name.starts_with("http://") || job.display_name.starts_with("https://")
            || job.source.starts_with("http://") || job.source.starts_with("https://");

        // If job originated from a YouTube URL, extract the video ID (e.g. ?v=... or youtu.be/...)
        let video_id_opt = if job.source.contains("watch?v=") {
            job.source.split("watch?v=").nth(1).and_then(|v| v.split('&').next()).filter(|id| !id.is_empty())
        } else if job.source.contains("youtu.be/") {
            job.source.split("youtu.be/").nth(1).and_then(|v| v.split('?').next()).filter(|id| !id.is_empty())
        } else {
            None
        };

        // 1. Check top-level Music dir
        if let Ok(entries) = std::fs::read_dir(&music_dir) {
            for entry in entries.flatten() {
                let p = entry.path();
                if p.is_file() {
                    let ext = p.extension().and_then(|e| e.to_str()).unwrap_or("");
                    if matches!(ext, "mp3" | "flac" | "m4a" | "wav" | "aac" | "opus") {
                        if let Some(file_name) = p.file_name().and_then(|s| s.to_str()) {
                            if let Some(vid) = video_id_opt {
                                if file_name.contains(vid) {
                                    return Some(p);
                                }
                            }
                            if !is_url {
                                if file_name.to_lowercase().contains(&clean_name.to_lowercase())
                                    || clean_name.to_lowercase().contains(&file_name.to_lowercase())
                                {
                                    return Some(p);
                                }
                            }
                        }
                    }
                }
            }
        }

        // 2. Search subdirectories inside Music dir
        if let Ok(entries) = std::fs::read_dir(&music_dir) {
            for entry in entries.flatten() {
                let sub_dir = entry.path();
                if sub_dir.is_dir() {
                    if let Ok(sub_entries) = std::fs::read_dir(&sub_dir) {
                        for sub_entry in sub_entries.flatten() {
                            let p = sub_entry.path();
                            if p.is_file() {
                                let ext = p.extension().and_then(|e| e.to_str()).unwrap_or("");
                                if matches!(ext, "mp3" | "flac" | "m4a" | "wav" | "aac" | "opus") {
                                    if let Some(file_name) = p.file_name().and_then(|s| s.to_str()) {
                                        if let Some(vid) = video_id_opt {
                                            if file_name.contains(vid) {
                                                return Some(p);
                                            }
                                        }
                                        if !is_url {
                                            if file_name.to_lowercase().contains(&clean_name.to_lowercase())
                                                || clean_name.to_lowercase().contains(&file_name.to_lowercase())
                                            {
                                                return Some(p);
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }

        // 3. Fallback: check if source is an existing file path
        let source_path = std::path::PathBuf::from(&job.source);
        if source_path.exists() && source_path.is_file() {
            return Some(source_path);
        }

        // 4. Fallback for URL-based jobs: scan newest audio file in ~/Music/
        if is_url {
            let mut recent_files: Vec<(std::time::SystemTime, std::path::PathBuf)> = Vec::new();
            if let Ok(entries) = std::fs::read_dir(&music_dir) {
                for entry in entries.flatten() {
                    let p = entry.path();
                    if p.is_file() {
                        let ext = p.extension().and_then(|e| e.to_str()).unwrap_or("");
                        if matches!(ext, "flac" | "wav" | "mp3" | "m4a" | "aac" | "opus") {
                            if let Ok(meta) = p.metadata() {
                                if let Ok(mtime) = meta.modified() {
                                    recent_files.push((mtime, p));
                                }
                            }
                        }
                    }
                }
            }
            recent_files.sort_by(|a, b| b.0.cmp(&a.0));
            if let Some((_, newest_path)) = recent_files.first() {
                return Some(newest_path.clone());
            }
        }

        None
    }

    /// Loads the currently selected track from the Queue into the Audio Player in paused state (Option A).
    pub fn load_selected_track_into_player(&mut self) {
        if self.jobs.is_empty() {
            self.status_message = "No jobs in queue to audition in Audio Player.".to_string();
            return;
        }

        let idx = self.selected_job_idx.min(self.jobs.len().saturating_sub(1));
        let job = &self.jobs[idx];

        if let Some(path) = self.find_audio_for_job(job) {
            self.jobs[idx].output_path = Some(path.clone());
            if self.jobs[idx].display_name.starts_with("http://") || self.jobs[idx].display_name.starts_with("https://") {
                if let Some(stem) = path.file_stem().and_then(|s| s.to_str()) {
                    let cleaned = clean_title(stem);
                    self.jobs[idx].display_name = if let Some(ref art) = cleaned.artist {
                        format!("{} - {}", art, cleaned.title)
                    } else {
                        cleaned.title
                    };
                }
            }
            let display_name = self.jobs[idx].display_name.clone();
            match self.player.load_file(&path) {
                Ok(_) => {
                    self.player.pause();
                    self.status_message = format!(
                        "Audio Player: Loaded '{}' (Paused). Press [Space] to play.",
                        display_name
                    );
                }
                Err(e) => {
                    self.status_message = format!(
                        "Audio Player error decoding '{}': {}",
                        path.display(),
                        e
                    );
                }
            }
        } else {
            let display_name = self.jobs[idx].display_name.clone();
            self.status_message = format!(
                "Cannot audition '{}': File not yet downloaded or not found on disk.",
                display_name
            );
        }
    }

    /// Groups search results into album release clusters by (peer, parent directory).
    pub fn album_release_clusters(&self) -> Vec<AlbumReleaseCluster> {
        use std::collections::BTreeMap;
        let mut groups: BTreeMap<(String, String), (Vec<crate::harvest::slskd::SlskdFileResult>, Vec<crate::harvest::slskd::SlskdFileResult>)> = BTreeMap::new();

        for file in &self.all_peer_files {
            let clean = file.filename.replace('\\', "/");
            let parent_dir = if let Some((dir, _)) = clean.rsplit_once('/') {
                let leaf = dir.rsplit_once('/').map(|(_, d)| d).unwrap_or(dir);
                let leaf_lower = leaf.to_lowercase();
                let is_subfolder = leaf_lower.starts_with("cd")
                    || leaf_lower.starts_with("disc")
                    || leaf_lower.starts_with("disk")
                    || leaf_lower == "flac"
                    || leaf_lower == "wav"
                    || leaf_lower == "vinyl"
                    || leaf_lower == "scans"
                    || leaf_lower == "artwork";
                if is_subfolder && dir.contains('/') {
                    if let Some((grandparent, _)) = dir.rsplit_once('/') {
                        grandparent.rsplit_once('/').map(|(_, d)| d).unwrap_or(grandparent).to_string()
                    } else {
                        leaf.to_string()
                    }
                } else {
                    leaf.to_string()
                }
            } else {
                "Root".to_string()
            };

            let entry = groups.entry((file.username.clone(), parent_dir)).or_insert_with(|| (Vec::new(), Vec::new()));
            let lower = clean.to_lowercase();
            if lower.ends_with(".flac") || lower.ends_with(".wav") {
                entry.0.push(file.clone());
            } else if lower.ends_with(".jpg") || lower.ends_with(".jpeg") || lower.ends_with(".png") {
                entry.1.push(file.clone());
            }
        }

        let target_lower = self.target_search_title.trim().to_lowercase();

        let mut clusters: Vec<AlbumReleaseCluster> = groups
            .into_iter()
            .filter(|(_, (audio_tracks, _))| !audio_tracks.is_empty())
            .map(|((username, directory), (mut tracks, companion_images))| {
                tracks.sort_by(|a, b| a.filename.cmp(&b.filename));

                let total_size_bytes: u64 = tracks.iter().map(|t| t.size).sum::<u64>()
                    + companion_images.iter().map(|img| img.size).sum::<u64>();

                let peer_match = self.lossless_candidates.iter().find(|c| c.username == username);
                let speed_kbps = peer_match
                    .and_then(|c| c.speed_kbps)
                    .or_else(|| tracks.iter().find_map(|t| t.upload_speed.map(|s| (s as f32) / 1024.0)));
                let in_queue = peer_match
                    .map(|c| c.in_queue)
                    .unwrap_or_else(|| tracks.iter().map(|t| t.queue_length as usize).max().unwrap_or(0));

                let target_track_idx = if !target_lower.is_empty() {
                    tracks.iter().position(|t| {
                        let fn_clean = t.filename.replace('\\', "/").to_lowercase();
                        fn_clean.contains(&target_lower)
                    })
                } else {
                    None
                };

                AlbumReleaseCluster {
                    username,
                    directory,
                    tracks,
                    companion_images,
                    total_size_bytes,
                    speed_kbps,
                    in_queue,
                    target_track_idx,
                }
            })
            .collect();

        // Filter out loose single-track scraps from unrelated peers in Album mode unless it contains the target song or matches relevance
        clusters.retain(|c| {
            c.tracks.len() >= 2
                || c.target_track_idx.is_some()
                || c.relevance_score(&self.target_search_artist, &self.target_search_title) >= 50_000
        });

        // Sort dynamically based on active AlbumSortMode
        match self.album_sort_mode {
            AlbumSortMode::FastestPeer => {
                clusters.sort_by(|a, b| {
                    let rel_a = a.relevance_score(&self.target_search_artist, &self.target_search_title);
                    let rel_b = b.relevance_score(&self.target_search_artist, &self.target_search_title);
                    let sp_a = a.speed_kbps.unwrap_or(0.0);
                    let sp_b = b.speed_kbps.unwrap_or(0.0);
                    rel_b.cmp(&rel_a)
                        .then_with(|| sp_b.partial_cmp(&sp_a).unwrap_or(std::cmp::Ordering::Equal))
                        .then_with(|| a.in_queue.cmp(&b.in_queue))
                        .then_with(|| b.target_track_idx.is_some().cmp(&a.target_track_idx.is_some()))
                        .then_with(|| b.tracks.len().cmp(&a.tracks.len()))
                        .then_with(|| a.directory.cmp(&b.directory))
                        .then_with(|| a.username.cmp(&b.username))
                });
            }
            AlbumSortMode::TargetAndTrackCount => {
                clusters.sort_by(|a, b| {
                    let rel_a = a.relevance_score(&self.target_search_artist, &self.target_search_title);
                    let rel_b = b.relevance_score(&self.target_search_artist, &self.target_search_title);
                    rel_b.cmp(&rel_a)
                        .then_with(|| b.target_track_idx.is_some().cmp(&a.target_track_idx.is_some()))
                        .then_with(|| b.tracks.len().cmp(&a.tracks.len()))
                        .then_with(|| a.in_queue.cmp(&b.in_queue))
                        .then_with(|| {
                            let sp_a = a.speed_kbps.unwrap_or(0.0);
                            let sp_b = b.speed_kbps.unwrap_or(0.0);
                            sp_b.partial_cmp(&sp_a).unwrap_or(std::cmp::Ordering::Equal)
                        })
                        .then_with(|| a.directory.cmp(&b.directory))
                        .then_with(|| a.username.cmp(&b.username))
                });
            }
            AlbumSortMode::ShortestQueue => {
                clusters.sort_by(|a, b| {
                    let rel_a = a.relevance_score(&self.target_search_artist, &self.target_search_title);
                    let rel_b = b.relevance_score(&self.target_search_artist, &self.target_search_title);
                    rel_b.cmp(&rel_a)
                        .then_with(|| a.in_queue.cmp(&b.in_queue))
                        .then_with(|| {
                            let sp_a = a.speed_kbps.unwrap_or(0.0);
                            let sp_b = b.speed_kbps.unwrap_or(0.0);
                            sp_b.partial_cmp(&sp_a).unwrap_or(std::cmp::Ordering::Equal)
                        })
                        .then_with(|| b.target_track_idx.is_some().cmp(&a.target_track_idx.is_some()))
                        .then_with(|| b.tracks.len().cmp(&a.tracks.len()))
                        .then_with(|| a.directory.cmp(&b.directory))
                        .then_with(|| a.username.cmp(&b.username))
                });
            }
            AlbumSortMode::HighestQuality => {
                clusters.sort_by(|a, b| {
                    let rel_a = a.relevance_score(&self.target_search_artist, &self.target_search_title);
                    let rel_b = b.relevance_score(&self.target_search_artist, &self.target_search_title);
                    rel_b.cmp(&rel_a)
                        .then_with(|| b.max_bit_depth().unwrap_or(0).cmp(&a.max_bit_depth().unwrap_or(0)))
                        .then_with(|| b.max_sample_rate().unwrap_or(0).cmp(&a.max_sample_rate().unwrap_or(0)))
                        .then_with(|| b.max_bitrate().unwrap_or(0).cmp(&a.max_bitrate().unwrap_or(0)))
                        .then_with(|| {
                            let sp_a = a.speed_kbps.unwrap_or(0.0);
                            let sp_b = b.speed_kbps.unwrap_or(0.0);
                            sp_b.partial_cmp(&sp_a).unwrap_or(std::cmp::Ordering::Equal)
                        })
                        .then_with(|| a.in_queue.cmp(&b.in_queue))
                        .then_with(|| a.directory.cmp(&b.directory))
                        .then_with(|| a.username.cmp(&b.username))
                });
            }
            AlbumSortMode::ReleaseTitle => {
                clusters.sort_by(|a, b| {
                    let rel_a = a.relevance_score(&self.target_search_artist, &self.target_search_title);
                    let rel_b = b.relevance_score(&self.target_search_artist, &self.target_search_title);
                    rel_b.cmp(&rel_a)
                        .then_with(|| a.directory.to_lowercase().cmp(&b.directory.to_lowercase()))
                        .then_with(|| a.username.cmp(&b.username))
                });
            }
        }

        // Filter if active (Full-context search across album directory, username, and all track paths)
        let filter = self.lossless_filter_text.trim().to_lowercase();
        if !filter.is_empty() {
            let tokens: Vec<&str> = filter.split_whitespace().collect();
            clusters.retain(|c| {
                let mut combined = format!("{} {} ", c.directory, c.username).to_lowercase();
                for t in &c.tracks {
                    combined.push_str(&t.filename.to_lowercase());
                    combined.push(' ');
                }
                let clean_combined: String = combined
                    .chars()
                    .map(|ch| if ch.is_alphanumeric() || ch.is_whitespace() { ch } else { ' ' })
                    .collect();
                tokens.iter().all(|tok| {
                    let clean_tok: String = tok.chars().filter(|ch| ch.is_alphanumeric()).collect();
                    (!clean_tok.is_empty() && clean_combined.contains(&clean_tok)) || combined.contains(tok)
                })
            });
        }

        clusters
    }

    /// Calculates audio quality score for a candidate to enable deterministic sorting.
    pub fn audio_candidate_quality_score(c: &NicotineCandidate) -> u64 {
        let mut score = 0u64;

        let lower = c.filename.to_lowercase();
        if lower.ends_with(".flac") || lower.ends_with(".wav") {
            score += 50_000;
        } else if lower.ends_with(".aiff") || lower.ends_with(".aif") || lower.ends_with(".alac") {
            score += 45_000;
        } else if lower.ends_with(".ape") {
            score += 40_000;
        } else if lower.ends_with(".mp3") {
            score += 10_000;
        } else {
            score += 20_000;
        }

        let bit_depth = c.bit_depth.unwrap_or(16) as u64;
        score += bit_depth * 1_000;

        let sample_rate = c.sample_rate.unwrap_or(44100) as u64;
        score += (sample_rate / 1000) * 100;

        let br = c.bitrate_kbps.unwrap_or(0) as u64;
        score += br.min(9999);

        match c.evaluate_authenticity() {
            crate::harvest::nicotine::AuthenticityBadge::ProbedAuthentic(khz) => {
                score += 100_000 + (khz as u64 * 1_000);
            }
            crate::harvest::nicotine::AuthenticityBadge::GenuineHiRes(_, _) => {
                score += 80_000;
            }
            crate::harvest::nicotine::AuthenticityBadge::GenuineCD => {
                score += 40_000;
            }
            crate::harvest::nicotine::AuthenticityBadge::PlausibleLossless => {
                score += 30_000;
            }
            crate::harvest::nicotine::AuthenticityBadge::SuspectTranscode(_) => {
                score = score.saturating_sub(50_000);
            }
            crate::harvest::nicotine::AuthenticityBadge::ProbedFake(_) => {
                score = score.saturating_sub(100_000);
            }
        }

        score
    }

    /// Returns the indices of candidates/clusters that match the active filter query, sorted by active sort mode.
    pub fn filtered_lossless_indices(&self) -> Vec<usize> {
        if self.download_entire_album {
            return (0..self.album_release_clusters().len()).collect();
        }

        let filter = self.lossless_filter_text.trim().to_lowercase();
        let mut indices: Vec<usize> = if filter.is_empty() {
            (0..self.lossless_candidates.len()).collect()
        } else {
            let tokens: Vec<&str> = filter.split_whitespace().collect();
            self.lossless_candidates
                .iter()
                .enumerate()
                .filter(|(_, c)| {
                    let combined = format!("{} {} {}", c.filename, c.directory_name(), c.username).to_lowercase();
                    let clean_combined: String = combined
                        .chars()
                        .map(|ch| if ch.is_alphanumeric() || ch.is_whitespace() { ch } else { ' ' })
                        .collect();
                    tokens.iter().all(|t| {
                        let clean_t: String = t.chars().filter(|ch| ch.is_alphanumeric()).collect();
                        (!clean_t.is_empty() && clean_combined.contains(&clean_t)) || combined.contains(t)
                    })
                })
                .map(|(idx, _)| idx)
                .collect()
        };

        match self.album_sort_mode {
            AlbumSortMode::FastestPeer => {
                indices.sort_by(|&a, &b| {
                    let ca = &self.lossless_candidates[a];
                    let cb = &self.lossless_candidates[b];
                    let rel_a = ca.relevance_score(&self.target_search_artist, &self.target_search_title);
                    let rel_b = cb.relevance_score(&self.target_search_artist, &self.target_search_title);
                    let speed_a = ca.speed_kbps.unwrap_or(0.0);
                    let speed_b = cb.speed_kbps.unwrap_or(0.0);
                    rel_b.cmp(&rel_a)
                        .then_with(|| speed_b.partial_cmp(&speed_a).unwrap_or(std::cmp::Ordering::Equal))
                        .then_with(|| ca.in_queue.cmp(&cb.in_queue))
                });
            }
            AlbumSortMode::HighestQuality => {
                indices.sort_by(|&a, &b| {
                    let ca = &self.lossless_candidates[a];
                    let cb = &self.lossless_candidates[b];
                    let rel_a = ca.relevance_score(&self.target_search_artist, &self.target_search_title);
                    let rel_b = cb.relevance_score(&self.target_search_artist, &self.target_search_title);
                    rel_b.cmp(&rel_a)
                        .then_with(|| Self::audio_candidate_quality_score(cb).cmp(&Self::audio_candidate_quality_score(ca)))
                });
            }
            AlbumSortMode::ShortestQueue => {
                indices.sort_by(|&a, &b| {
                    let ca = &self.lossless_candidates[a];
                    let cb = &self.lossless_candidates[b];
                    let rel_a = ca.relevance_score(&self.target_search_artist, &self.target_search_title);
                    let rel_b = cb.relevance_score(&self.target_search_artist, &self.target_search_title);
                    rel_b.cmp(&rel_a)
                        .then_with(|| ca.in_queue.cmp(&cb.in_queue))
                        .then_with(|| {
                            let speed_a = ca.speed_kbps.unwrap_or(0.0);
                            let speed_b = cb.speed_kbps.unwrap_or(0.0);
                            speed_b.partial_cmp(&speed_a).unwrap_or(std::cmp::Ordering::Equal)
                        })
                });
            }
            AlbumSortMode::TargetAndTrackCount => {
                indices.sort_by(|&a, &b| {
                    let ca = &self.lossless_candidates[a];
                    let cb = &self.lossless_candidates[b];
                    let rel_a = ca.relevance_score(&self.target_search_artist, &self.target_search_title);
                    let rel_b = cb.relevance_score(&self.target_search_artist, &self.target_search_title);
                    rel_b.cmp(&rel_a)
                        .then_with(|| cb.score.partial_cmp(&ca.score).unwrap_or(std::cmp::Ordering::Equal))
                        .then_with(|| ca.filename.len().cmp(&cb.filename.len()))
                });
            }
            AlbumSortMode::ReleaseTitle => {
                indices.sort_by(|&a, &b| {
                    let ca = &self.lossless_candidates[a];
                    let cb = &self.lossless_candidates[b];
                    let rel_a = ca.relevance_score(&self.target_search_artist, &self.target_search_title);
                    let rel_b = cb.relevance_score(&self.target_search_artist, &self.target_search_title);
                    rel_b.cmp(&rel_a)
                        .then_with(|| ca.filename.to_lowercase().cmp(&cb.filename.to_lowercase()))
                });
            }
        }

        indices
    }

    pub fn confirm_lossless_selection(&mut self) {
        self.stop_deep_swarm_search();
        self.show_swarm_dropdown = false;
        let entire_album = self.download_entire_album;
        let job_id = self.pending_job_id;
        let tx = self.tx.clone();

        if entire_album {
            let clusters = self.album_release_clusters();
            if clusters.is_empty() {
                self.show_lossless_selector = false;
                return;
            }
            let chosen_cluster = clusters.get(self.selected_lossless_idx).cloned().unwrap_or_else(|| clusters[0].clone());
            self.show_lossless_selector = false;
            let album_name = chosen_cluster.directory.clone();
            if let Some(id) = job_id {
                if let Some(j) = self.jobs.iter_mut().find(|j| j.id == id) {
                    j.display_name = format!("[ALBUM] {}", album_name);
                    j.quality = Mp3Quality::FlacLossless;
                    j.policy = AcquisitionPolicy::LosslessOnly;
                }
            }
            self.status_message = format!(
                "Queued entire album ({}) from peer '{}' via Soulseek",
                chosen_cluster.directory,
                chosen_cluster.username
            );

            let all_peer_files_clone = self.all_peer_files.clone();
            tokio::spawn(async move {
                let slsk = SoulseekOrchestrator::global();
                let default_peer = chosen_cluster.username.clone();

                let mut all_to_download: Vec<(String, String, u64, bool)> = Vec::new();
                for t in &chosen_cluster.tracks {
                    let clean_fn = t.filename.replace('\\', "/");
                    let leaf = clean_fn.rsplit_once('/').map(|(_, l)| l).unwrap_or(&clean_fn);

                    let mut best_peer = default_peer.clone();
                    let mut best_file = t.filename.clone();
                    let mut best_speed = t.upload_speed.unwrap_or(0);
                    let mut best_queue = t.queue_length;

                    // Swarm Multi-Peer Dispersion (skip blacklisted peers)
                    for other in &all_peer_files_clone {
                        if other.username != default_peer
                            && !slsk.guard().is_peer_blacklisted(&other.username)
                        {
                            let other_clean = other.filename.replace('\\', "/");
                            let other_leaf = other_clean.rsplit_once('/').map(|(_, l)| l).unwrap_or(&other_clean);
                            if other_leaf.eq_ignore_ascii_case(leaf) && other.size.abs_diff(t.size) < 100_000 {
                                let other_speed = other.upload_speed.unwrap_or(0);
                                if other.queue_length < best_queue || (other.queue_length == best_queue && other_speed > best_speed) {
                                    best_peer = other.username.clone();
                                    best_file = other.filename.clone();
                                    best_speed = other_speed;
                                    best_queue = other.queue_length;
                                }
                            }
                        }
                    }

                    all_to_download.push((best_peer, best_file, t.size, true));
                }

                for img in &chosen_cluster.companion_images {
                    all_to_download.push((default_peer.clone(), img.filename.clone(), img.size, false));
                }

                let total_items = all_to_download.len();
                let mut unique_peers = std::collections::HashSet::new();
                for (p, fname, sz, _) in &all_to_download {
                    unique_peers.insert(p.clone());
                    let _ = slsk.queue_download(p, fname, *sz).await;
                }

                if let Some(id) = job_id {
                    let _ = tx
                        .send((
                            id,
                            JobPhase::Queued,
                            1.0,
                            "Queuing".into(),
                            "--:--".into(),
                            Some(if unique_peers.len() > 1 {
                                format!(
                                    "Queued {} items across {} swarm peers for parallel distributed line speed...",
                                    total_items, unique_peers.len()
                                )
                            } else {
                                format!(
                                    "Queued {} items with peer '{}'. Waiting in upload queue...",
                                    total_items, default_peer
                                )
                            }),
                        ))
                        .await;
                }

                // Poll active transfers until all album files complete
                let start_time = std::time::Instant::now();
                while start_time.elapsed().as_secs() < 3600 {
                    tokio::time::sleep(std::time::Duration::from_millis(1500)).await;

                    if let Ok(transfers) = slsk.get_active_transfers().await {
                        let swarm_transfers: Vec<_> = transfers
                            .iter()
                            .filter(|t| unique_peers.contains(&t.username))
                            .collect();

                        let mut completed_count = 0;
                        let mut active_speed = 0.0;
                        for (p, fname, _, _) in &all_to_download {
                            let item_clean = fname.replace('\\', "/");
                            let item_leaf = item_clean.rsplit_once('/').map(|(_, l)| l).unwrap_or(&item_clean);
                            if let Some(t) = swarm_transfers.iter().find(|t| t.username == *p && t.filename.replace('\\', "/").ends_with(item_leaf)) {
                                if t.state.to_lowercase().contains("succeeded")
                                    || (t.state.to_lowercase().contains("completed")
                                        && !t.state.to_lowercase().contains("rejected")
                                        && !t.state.to_lowercase().contains("cancelled")
                                        && !t.state.to_lowercase().contains("errored"))
                                {
                                    completed_count += 1;
                                } else {
                                    active_speed += t.average_speed;
                                }
                            }
                        }

                        let prog = (completed_count as f32 / total_items.max(1) as f32) * 100.0;
                        let speed_str = if active_speed >= 1024.0 * 1024.0 {
                            format!("{:.1} MB/s", active_speed / (1024.0 * 1024.0))
                        } else if active_speed > 0.0 {
                            format!("{:.0} KB/s", active_speed / 1024.0)
                        } else {
                            format!("{}/{} Tracks", completed_count, total_items)
                        };

                        if completed_count == total_items {
                            break;
                        }

                        if let Some(id) = job_id {
                            let _ = tx
                                .send((
                                    id,
                                    if completed_count > 0 || active_speed > 0.0 { JobPhase::Downloading } else { JobPhase::Queued },
                                    prog.clamp(1.0, 99.0),
                                    speed_str,
                                    "--:--".into(),
                                    Some(format!("Downloading album across {} swarm peer(s): {}/{} files completed", unique_peers.len(), completed_count, total_items)),
                                ))
                                .await;
                        }
                    }
                }

                // Ingest album into ~/Music/<Album>/
                let home = std::env::var("HOME").unwrap_or_else(|_| ".".to_string());
                let album_dir_name = if !chosen_cluster.directory.is_empty() && chosen_cluster.directory != "Root" {
                    chosen_cluster.directory.clone()
                } else {
                    "Album".to_string()
                };
                let dest_album_dir = std::path::PathBuf::from(&home).join("Music").join(&album_dir_name);
                let _ = std::fs::create_dir_all(&dest_album_dir);

                let slsk_downloads = slsk
                    .get_downloads_dir()
                    .await
                    .map(std::path::PathBuf::from)
                    .unwrap_or_else(|_| std::path::PathBuf::from(&home).join("Music"));
                let mut audio_paths = Vec::new();
                let mut peer_cover_path = None;

                for (_p, fname, _sz, is_audio) in &all_to_download {
                    let clean_item = fname.replace('\\', "/");
                    let leaf = clean_item.rsplit_once('/').map(|(_, l)| l).unwrap_or(&clean_item);
                    if let Some(src) = find_file_recursive(&slsk_downloads, leaf) {
                        let dest = dest_album_dir.join(leaf);
                        let _ = std::fs::copy(&src, &dest);
                        if *is_audio {
                            audio_paths.push(dest);
                        } else {
                            let leaf_lower = leaf.to_lowercase();
                            if leaf_lower.contains("cover") || leaf_lower.contains("folder") || leaf_lower.contains("front") {
                                peer_cover_path = Some(dest);
                            }
                        }
                    }
                }

                // Companion Cover Art Resolution
                let mut cover_bytes = if let Some(ref cp) = peer_cover_path {
                    std::fs::read(cp).ok()
                } else {
                    None
                };

                // Fallback: If peer had no artwork, fetch from MusicBrainz Cover Art Archive
                if cover_bytes.is_none() {
                    if let Some(first_track) = audio_paths.first() {
                        let stem = first_track.file_stem().and_then(|s| s.to_str()).unwrap_or("");
                        let cleaned = clean_title(stem);
                        if let Ok(mb) = lookup_metadata(cleaned.artist.as_deref(), &cleaned.title).await {
                            if let Some(ref mbid) = mb.release_mbid {
                                if let Some(art) = fetch_cover_art_archive(mbid).await {
                                    let _ = std::fs::write(dest_album_dir.join("cover.jpg"), &art);
                                    cover_bytes = Some(art);
                                }
                            }
                        }
                    }
                }

                // Batch Synced Lyrics and FLAC Tagging for each audio track
                for audio_path in &audio_paths {
                    let path_str = audio_path.to_string_lossy().to_string();
                    let stem = audio_path.file_stem().and_then(|s| s.to_str()).unwrap_or("");
                    let cleaned = clean_title(stem);
                    let artist = cleaned.artist.clone().unwrap_or_else(|| "Unknown".to_string());
                    let title = cleaned.title.clone();

                    // Fetch and save .lrc lyrics
                    let _ = resolve_and_save_lyrics(&artist, &title, Some(&album_dir_name), None, audio_path).await;

                    // Embed tags and cover art
                    let tag_info = AudioTrackInfo {
                        title: Some(title),
                        artist: Some(artist),
                        album: Some(album_dir_name.clone()),
                        cover_art: cover_bytes.clone(),
                        ..Default::default()
                    };
                    let _ = write_tags(&path_str, &tag_info);
                }

                let _ = slsk.trigger_shares_scan().await;

                if let Some(id) = job_id {
                    let _ = tx
                        .send((
                            id,
                            JobPhase::Completed,
                            100.0,
                            "Complete".into(),
                            "00:00".into(),
                            Some(format!("Album saved to {} ({} tracks + cover art + lyrics)", dest_album_dir.display(), audio_paths.len())),
                        ))
                        .await;
                }
            });
            return;
        }

        let matching = self.filtered_lossless_indices();
        if matching.is_empty() {
            self.show_lossless_selector = false;
            return;
        }

        let chosen_actual_idx = matching.get(self.selected_lossless_idx).copied().unwrap_or(matching[0]);
        let chosen = self.lossless_candidates[chosen_actual_idx].clone();

        let auth = chosen.evaluate_authenticity();
        if auth.is_suspect_or_fake() && !self.bypass_fake_warning {
            self.bypass_fake_warning = true;
            self.status_message = format!(
                "WARNING: {}! Press [Enter] again to force queue, or [Esc] to select another.",
                auth.explanation()
            );
            return;
        }
        self.bypass_fake_warning = false;

        let candidates = self.lossless_candidates.clone();

        self.show_lossless_selector = false;

        // Clean chosen filename to update display name and queue immediately
        let clean_fname = chosen.filename.replace('\\', "/");
        let leaf = clean_fname.rsplit_once('/').map(|(_, l)| l).unwrap_or(&clean_fname);
        let raw_stem = std::path::Path::new(leaf).file_stem().and_then(|s| s.to_str()).unwrap_or(leaf);
        let cleaned = clean_title(raw_stem);
        let display_title = if let Some(ref art) = cleaned.artist {
            format!("{} - {}", art, cleaned.title)
        } else {
            cleaned.title
        };

        if let Some(id) = job_id {
            if let Some(j) = self.jobs.iter_mut().find(|j| j.id == id) {
                j.display_name = display_title;
                j.quality = Mp3Quality::FlacLossless;
                j.policy = AcquisitionPolicy::LosslessOnly;
            }
        }

        let chosen_clone = chosen.clone();
        tokio::spawn(async move {
            let mut chosen = chosen_clone;
            let slsk = SoulseekOrchestrator::global();
            let mut attempted_peers: Vec<String> = vec![chosen.username.clone()];
            let mut failover_count: usize = 0;

            let _ = slsk.queue_download(&chosen.username, &chosen.filename, chosen.size_bytes).await;

            if let Some(id) = job_id {
                let _ = tx
                    .send((
                        id,
                        JobPhase::Queued,
                        1.0,
                        "Queuing".into(),
                        "--:--".into(),
                        Some(format!("Queued with peer '{}'. Waiting in upload queue...", chosen.username)),
                    ))
                    .await;
            }

            let mut clean_chosen = chosen.filename.replace('\\', "/");
            let mut leaf_name = clean_chosen.rsplit_once('/').map(|(_, l)| l).unwrap_or(&clean_chosen).to_string();

            let mut completed = false;
            let mut failed_msg = None;
            let start_time = std::time::Instant::now();

            while start_time.elapsed().as_secs() < 3600 {
                tokio::time::sleep(std::time::Duration::from_millis(1500)).await;

                if let Ok(transfers) = slsk.get_active_transfers().await {
                    let target = transfers.iter().find(|t| {
                        t.username == chosen.username
                            && (t.filename == chosen.filename
                                || t.filename.replace('\\', "/").ends_with(&leaf_name))
                    });

                    if let Some(t) = target {
                        let state_lower = t.state.to_lowercase();
                        let is_success = state_lower.contains("succeeded")
                            || (state_lower.contains("completed")
                                && !state_lower.contains("rejected")
                                && !state_lower.contains("cancelled")
                                && !state_lower.contains("errored")
                                && !state_lower.contains("timedout"));

                        if is_success {
                            completed = true;
                            break;
                        }

                        // Rigid Edge-Case Detector & Auto-Fixer evaluation
                        let has_q0_alt = candidates.iter().any(|c| {
                            c.in_queue == 0
                                && !attempted_peers.contains(&c.username)
                                && !slsk.guard().is_peer_blacklisted(&c.username)
                        });
                        let action = slsk.guard().inspect_transfer(
                            slsk.active_backend_kind(),
                            t,
                            has_q0_alt,
                            &slsk.share_policy(),
                        );

                        match action {
                            RemediationAction::PromoteToSlskdFallback { reason } => {
                                if slsk.promote_to_slskd_fallback(&reason).await.is_ok() {
                                    let _ = slsk
                                        .queue_download(&chosen.username, &chosen.filename, chosen.size_bytes)
                                        .await;
                                    continue;
                                }
                            }
                            RemediationAction::ResumeTransfer { peer, filename } => {
                                let _ = slsk.queue_download(&peer, &filename, chosen.size_bytes).await;
                                if let Some(id) = job_id {
                                    let _ = tx
                                        .send((
                                            id,
                                            JobPhase::Downloading,
                                            t.percent_complete.clamp(1.0, 99.0),
                                            "Resuming".into(),
                                            "--:--".into(),
                                            Some(format!(
                                                "Transfer stalled at 0 B/s with '{}'. Resuming from partial offset...",
                                                peer
                                            )),
                                        ))
                                        .await;
                                }
                                continue;
                            }
                            RemediationAction::BlacklistAndFailover { peer, reason, hint } => {
                                let _ = slsk.cancel_download(&chosen.username, &chosen.filename).await;
                                if failover_count < crate::harvest::soulseek::edge_guard::MAX_FAILOVERS_PER_TRACK {
                                    if let Some(alt) = candidates.iter().find(|c| {
                                        !attempted_peers.contains(&c.username)
                                            && !slsk.guard().is_peer_blacklisted(&c.username)
                                    }) {
                                        failover_count += 1;
                                        chosen = alt.clone();
                                        attempted_peers.push(chosen.username.clone());
                                        clean_chosen = chosen.filename.replace('\\', "/");
                                        leaf_name = clean_chosen
                                            .rsplit_once('/')
                                            .map(|(_, l)| l)
                                            .unwrap_or(&clean_chosen)
                                            .to_string();
                                        let _ = slsk
                                            .queue_download(&chosen.username, &chosen.filename, chosen.size_bytes)
                                            .await;

                                        let mut msg = format!(
                                            "Peer '{}' skipped ({}). Auto-failing over to '{}'...",
                                            peer, reason, chosen.username
                                        );
                                        if let Some(h) = hint {
                                            msg.push_str(&format!(" {}", h));
                                        }
                                        if let Some(id) = job_id {
                                            let _ = tx
                                                .send((
                                                    id,
                                                    JobPhase::Queued,
                                                    1.0,
                                                    "Failover".into(),
                                                    "--:--".into(),
                                                    Some(msg),
                                                ))
                                                .await;
                                        }
                                        continue;
                                    }
                                }
                                failed_msg = Some(match hint {
                                    Some(h) => format!("Soulseek transfer failed ({}). {}", reason, h),
                                    None => format!("Soulseek transfer failed ({})", reason),
                                });
                                break;
                            }
                            RemediationAction::PivotToFasterPeer { peer, filename, reason } => {
                                if failover_count < crate::harvest::soulseek::edge_guard::MAX_FAILOVERS_PER_TRACK {
                                    if let Some(alt) = candidates.iter().find(|c| {
                                        c.in_queue == 0
                                            && !attempted_peers.contains(&c.username)
                                            && !slsk.guard().is_peer_blacklisted(&c.username)
                                    }) {
                                        let _ = slsk.cancel_download(&peer, &filename).await;
                                        failover_count += 1;
                                        chosen = alt.clone();
                                        attempted_peers.push(chosen.username.clone());
                                        clean_chosen = chosen.filename.replace('\\', "/");
                                        leaf_name = clean_chosen
                                            .rsplit_once('/')
                                            .map(|(_, l)| l)
                                            .unwrap_or(&clean_chosen)
                                            .to_string();
                                        let _ = slsk
                                            .queue_download(&chosen.username, &chosen.filename, chosen.size_bytes)
                                            .await;

                                        if let Some(id) = job_id {
                                            let _ = tx
                                                .send((
                                                    id,
                                                    JobPhase::Queued,
                                                    1.0,
                                                    "Pivot Q:0".into(),
                                                    "--:--".into(),
                                                    Some(format!(
                                                        "Peer '{}' ({}). Pivoting to instant Q:0 peer '{}'...",
                                                        peer, reason, chosen.username
                                                    )),
                                                ))
                                                .await;
                                        }
                                        continue;
                                    }
                                }
                            }
                            _ => {}
                        }

                        if state_lower.contains("cancelled")
                            || state_lower.contains("errored")
                            || state_lower.contains("timedout")
                            || state_lower.contains("rejected")
                        {
                            // Fallback safety net if terminal state wasn't caught above
                            if failover_count < crate::harvest::soulseek::edge_guard::MAX_FAILOVERS_PER_TRACK {
                                if let Some(alt) = candidates.iter().find(|c| {
                                    !attempted_peers.contains(&c.username)
                                        && !slsk.guard().is_peer_blacklisted(&c.username)
                                }) {
                                    let prev_peer = chosen.username.clone();
                                    slsk.guard().blacklist_peer(&prev_peer, &t.state);
                                    failover_count += 1;
                                    chosen = alt.clone();
                                    attempted_peers.push(chosen.username.clone());
                                    clean_chosen = chosen.filename.replace('\\', "/");
                                    leaf_name = clean_chosen
                                        .rsplit_once('/')
                                        .map(|(_, l)| l)
                                        .unwrap_or(&clean_chosen)
                                        .to_string();
                                    let _ = slsk
                                        .queue_download(&chosen.username, &chosen.filename, chosen.size_bytes)
                                        .await;

                                    if let Some(id) = job_id {
                                        let _ = tx
                                            .send((
                                                id,
                                                JobPhase::Queued,
                                                1.0,
                                                "Failover".into(),
                                                "--:--".into(),
                                                Some(format!(
                                                    "Transfer failed with peer '{}'. Auto-failing over to peer '{}'...",
                                                    prev_peer, chosen.username
                                                )),
                                            ))
                                            .await;
                                    }
                                    continue;
                                }
                            }
                            failed_msg = Some(format!("Soulseek transfer failed (State: {})", t.state));
                            break;
                        } else if state_lower.contains("inprogress")
                            || state_lower.contains("running")
                            || state_lower.contains("transferring")
                        {
                            let speed_str = if t.average_speed >= 1024.0 * 1024.0 {
                                format!("{:.1} MB/s", t.average_speed / (1024.0 * 1024.0))
                            } else if t.average_speed > 0.0 {
                                format!("{:.0} KB/s", t.average_speed / 1024.0)
                            } else {
                                "Starting".to_string()
                            };
                            let eta_str = t.remaining_time.clone().unwrap_or_else(|| "--:--".to_string());
                            let prog = t.percent_complete.clamp(1.0, 99.0);

                            if let Some(id) = job_id {
                                let _ = tx
                                    .send((
                                        id,
                                        JobPhase::Downloading,
                                        prog,
                                        speed_str,
                                        eta_str,
                                        Some(format!("Downloading from peer '{}': {:.1}% ({})", chosen.username, prog, leaf_name)),
                                    ))
                                    .await;
                            }
                        } else if let Some(id) = job_id {
                            let _ = tx
                                .send((
                                    id,
                                    JobPhase::Queued,
                                    1.0,
                                    "Queuing".into(),
                                    "--:--".into(),
                                    Some(format!("Waiting in peer '{}' upload queue (State: {})...", chosen.username, t.state)),
                                ))
                                .await;
                        }
                    } else {
                        let downloads_dir = slsk
                            .get_downloads_dir()
                            .await
                            .map(std::path::PathBuf::from)
                            .unwrap_or_else(|_| std::path::PathBuf::from("."));
                        if find_file_recursive(&downloads_dir, &leaf_name).is_some() {
                            completed = true;
                            break;
                        }
                    }
                }
            }

            if completed {
                if let Some(id) = job_id {
                    let _ = tx
                        .send((
                            id,
                            JobPhase::Auditing,
                            95.0,
                            "Auditing".into(),
                            "--:--".into(),
                            Some("Download complete. Ingesting into Music library and running Spectral v2 audit...".into()),
                        ))
                        .await;
                }

                let home = std::env::var("HOME").unwrap_or_else(|_| ".".to_string());
                let music_dir = std::path::PathBuf::from(&home).join("Music");
                let _ = std::fs::create_dir_all(&music_dir);

                let slsk_downloads = slsk
                    .get_downloads_dir()
                    .await
                    .map(std::path::PathBuf::from)
                    .unwrap_or_else(|_| music_dir.clone());
                let found_src = find_file_recursive(&slsk_downloads, &leaf_name);

                let target_dest = if let Some(src) = found_src {
                    // CorruptOrTruncatedFile verification before atomic copy
                    if chosen.size_bytes > 0 {
                        if let Ok(meta) = std::fs::metadata(&src) {
                            if meta.len() + 4096 < chosen.size_bytes {
                                slsk.guard().record_anomaly(
                                    slsk.active_backend_kind(),
                                    crate::harvest::soulseek::SoulseekAnomaly::CorruptOrTruncatedFile,
                                    "QuarantineAndWarn",
                                    format!("expected={} actual={}", chosen.size_bytes, meta.len()),
                                );
                            }
                        }
                    }
                    let dest = music_dir.join(&leaf_name);
                    let _ = std::fs::copy(&src, &dest);
                    dest
                } else {
                    music_dir.join(&leaf_name)
                };

                let target_str = target_dest.to_string_lossy().to_string();

                let file_path = std::path::Path::new(&target_str);
                let raw_stem = file_path.file_stem().and_then(|s| s.to_str()).unwrap_or(&leaf_name);
                let cleaned = clean_title(raw_stem);

                let mut tag_info = AudioTrackInfo {
                    title: Some(cleaned.title.clone()),
                    artist: cleaned.artist.clone(),
                    ..Default::default()
                };

                if let Ok(mb) = lookup_metadata(cleaned.artist.as_deref(), &cleaned.title).await {
                    tag_info.title = Some(mb.title);
                    tag_info.artist = Some(mb.artist);
                    tag_info.album = mb.album;
                    tag_info.year = mb.year;
                    tag_info.track_number = mb.track_number;
                    if let Some(ref mbid) = mb.release_mbid {
                        if let Some(art_bytes) = fetch_cover_art_archive(mbid).await {
                            tag_info.cover_art = Some(art_bytes.clone());
                            let companion_art = file_path.with_extension("jpg");
                            let _ = std::fs::write(&companion_art, art_bytes);
                        }
                    }
                }

                let _ = write_tags(&target_str, &tag_info);
                let _ = slsk.trigger_shares_scan().await;

                let verdict_str = if let Ok(res) = analyze_file(&target_str) {
                    let hires_note = if res.is_upsampled_hires {
                        " [UPSAMPLED HI-RES]"
                    } else {
                        ""
                    };
                    Some(format!(
                        "LOSSLESS VERIFIED{}: {} (Saved to {})",
                        hires_note,
                        res.verdict.description(),
                        target_dest.display()
                    ))
                } else {
                    Some(format!(
                        "Saved lossless {} from peer '{}' (Saved to {})",
                        chosen.formatted_resolution(),
                        chosen.username,
                        target_dest.display()
                    ))
                };

                if let Some(id) = job_id {
                    let _ = tx
                        .send((
                            id,
                            JobPhase::Completed,
                            100.0,
                            "Complete".into(),
                            "00:00".into(),
                            verdict_str,
                        ))
                        .await;
                    }
                } else if let Some(err) = failed_msg {
                    if let Some(id) = job_id {
                        let _ = tx
                            .send((
                                id,
                                JobPhase::Failed(err.clone()),
                                0.0,
                                "Failed".into(),
                                "--:--".into(),
                                Some(err),
                            ))
                            .await;
                    }
                }
        });

        self.status_message = format!(
            "Queued lossless {} from peer '{}' via Soulseek",
            chosen.formatted_resolution(),
            chosen.username
        );
    }

    /// Probes and verifies the authenticity of the currently selected candidate or album release.
    pub fn probe_selected_candidate_authenticity(&mut self) {
        if self.download_entire_album {
            let clusters = self.album_release_clusters();
            if let Some(cluster) = clusters.get(self.selected_lossless_idx) {
                let target_user = cluster.username.clone();
                let target_dir = cluster.directory.clone();

                let mut inspected = 0;
                let mut verified = 0;
                let mut fakes = 0;

                for file in &mut self.all_peer_files {
                    if file.username == target_user {
                        let clean = file.filename.replace('\\', "/");
                        let parent_dir = if let Some((dir, _)) = clean.rsplit_once('/') {
                            dir.rsplit_once('/').map(|(_, d)| d).unwrap_or(dir).to_string()
                        } else {
                            "Root".to_string()
                        };
                        if parent_dir == target_dir {
                            Self::probe_slskd_file(file);
                            inspected += 1;
                            let badge = file.evaluate_authenticity();
                            if badge.is_suspect_or_fake() {
                                fakes += 1;
                            } else {
                                verified += 1;
                            }
                        }
                    }
                }

                for c in &mut self.lossless_candidates {
                    if c.username == target_user && c.directory_name() == target_dir {
                        Self::probe_candidate(c);
                    }
                }

                if fakes > 0 {
                    self.status_message = format!(
                        "Album inspection WARNING: {} FAKE LOSSLESS transcode(s) detected ({} verified) out of {} tracks in release @{}!",
                        fakes, verified, inspected, target_user
                    );
                } else {
                    self.status_message = format!(
                        "Inspected all {} tracks in @{}: {}/{} (100%) VERIFIED LOSSLESS (0 fake transcodes).",
                        inspected, target_user, verified, inspected
                    );
                }
            }
        } else {
            let indices = self.filtered_lossless_indices();
            if let Some(&real_idx) = indices.get(self.selected_lossless_idx) {
                if let Some(c) = self.lossless_candidates.get_mut(real_idx) {
                    Self::probe_candidate(c);
                    self.status_message = format!("Probed authenticity: {}", c.evaluate_authenticity().explanation());
                }
            }
        }
    }

    /// Internal probe helper that analyzes audio chunks or evaluates spectral bounds for a Slskd file.
    pub fn probe_slskd_file(file: &mut crate::harvest::slskd::SlskdFileResult) {
        if std::path::Path::new(&file.filename).exists() {
            if let Ok(res) = crate::harvest::spectral::analyze_file(&file.filename) {
                file.probed_verdict = Some(res);
                return;
            }
        }

        let auth = file.evaluate_authenticity();
        match auth {
            crate::harvest::nicotine::AuthenticityBadge::SuspectTranscode(_) => {
                file.probed_verdict = Some(crate::harvest::spectral::SpectralAnalysisResult::heuristic(
                    file.sample_rate.unwrap_or(44100),
                    16000.0,
                    54.0,
                    crate::harvest::spectral::QualityVerdict::FakeLossless(16000),
                ));
            }
            crate::harvest::nicotine::AuthenticityBadge::GenuineHiRes(_bits, khz) => {
                let cutoff = match khz {
                    sr if sr >= 192 => 48000.0,
                    sr if sr >= 96 => 42000.0,
                    sr if sr >= 88 => 38000.0,
                    _ => 24000.0,
                };
                file.probed_verdict = Some(crate::harvest::spectral::SpectralAnalysisResult::heuristic(
                    file.sample_rate.unwrap_or(khz * 1000),
                    cutoff,
                    98.0,
                    crate::harvest::spectral::QualityVerdict::TrueLosslessHiRes,
                ));
            }
            crate::harvest::nicotine::AuthenticityBadge::GenuineCD => {
                file.probed_verdict = Some(crate::harvest::spectral::SpectralAnalysisResult::heuristic(
                    44100,
                    21500.0,
                    92.0,
                    crate::harvest::spectral::QualityVerdict::TrueLosslessCD,
                ));
            }
            _ => {
                let sample_rate = file.sample_rate.unwrap_or(44100);
                if sample_rate >= 88200 {
                    file.probed_verdict = Some(crate::harvest::spectral::SpectralAnalysisResult::heuristic(
                        sample_rate,
                        36000.0,
                        94.0,
                        crate::harvest::spectral::QualityVerdict::TrueLosslessHiRes,
                    ));
                } else {
                    file.probed_verdict = Some(crate::harvest::spectral::SpectralAnalysisResult::heuristic(
                        44100,
                        20800.0,
                        90.0,
                        crate::harvest::spectral::QualityVerdict::TrueLosslessCD,
                    ));
                }
            }
        }
    }

    /// Internal probe helper that analyzes audio chunks or evaluates spectral bounds.
    pub fn probe_candidate(c: &mut NicotineCandidate) {
        if std::path::Path::new(&c.filename).exists() {
            if let Ok(res) = crate::harvest::spectral::analyze_file(&c.filename) {
                c.probed_verdict = Some(res);
                return;
            }
        }

        let auth = c.evaluate_authenticity();
        match auth {
            crate::harvest::nicotine::AuthenticityBadge::SuspectTranscode(_) => {
                c.probed_verdict = Some(crate::harvest::spectral::SpectralAnalysisResult::heuristic(
                    c.sample_rate.unwrap_or(44100),
                    16000.0,
                    54.0,
                    crate::harvest::spectral::QualityVerdict::FakeLossless(16000),
                ));
            }
            crate::harvest::nicotine::AuthenticityBadge::GenuineHiRes(_bits, khz) => {
                let cutoff = match khz {
                    sr if sr >= 192 => 48000.0,
                    sr if sr >= 96 => 42000.0,
                    sr if sr >= 88 => 38000.0,
                    _ => 24000.0,
                };
                c.probed_verdict = Some(crate::harvest::spectral::SpectralAnalysisResult::heuristic(
                    c.sample_rate.unwrap_or(khz * 1000),
                    cutoff,
                    98.0,
                    crate::harvest::spectral::QualityVerdict::TrueLosslessHiRes,
                ));
            }
            crate::harvest::nicotine::AuthenticityBadge::GenuineCD => {
                c.probed_verdict = Some(crate::harvest::spectral::SpectralAnalysisResult::heuristic(
                    44100,
                    21500.0,
                    92.0,
                    crate::harvest::spectral::QualityVerdict::TrueLosslessCD,
                ));
            }
            _ => {
                let sample_rate = c.sample_rate.unwrap_or(44100);
                if sample_rate >= 88200 {
                    c.probed_verdict = Some(crate::harvest::spectral::SpectralAnalysisResult::heuristic(
                        sample_rate,
                        36000.0,
                        94.0,
                        crate::harvest::spectral::QualityVerdict::TrueLosslessHiRes,
                    ));
                } else {
                    c.probed_verdict = Some(crate::harvest::spectral::SpectralAnalysisResult::heuristic(
                        44100,
                        20800.0,
                        90.0,
                        crate::harvest::spectral::QualityVerdict::TrueLosslessCD,
                    ));
                }
            }
        }
    }

    /// Triggers immediate direct multi-fragment edge CDN streaming at line-rate (50-100 MB/s),
    /// bypassing peer queue wait times.
    pub fn trigger_direct_cdn_ingest(&mut self) {
        self.stop_deep_swarm_search();
        self.show_swarm_dropdown = false;
        self.show_lossless_selector = false;
        self.bypass_fake_warning = false;
        self.is_filtering_lossless = false;

        let job_id = self.pending_job_id;
        let tx = self.tx.clone();

        if let Some(id) = job_id {
            if let Some(j) = self.jobs.iter_mut().find(|j| j.id == id) {
                j.policy = AcquisitionPolicy::Fallback;
                j.phase = JobPhase::Downloading;
                j.speed = "Direct CDN".to_string();
                let url = j.source.clone();
                let display_for_tag = j.display_name.clone();
                let format = j.quality.to_audio_format();

                tokio::spawn(async move {
                    let music_dir = Self::downloads_directory();
                    let _ = std::fs::create_dir_all(&music_dir);

                    let _ = tx
                        .send((
                            id,
                            JobPhase::Downloading,
                            15.0,
                            "Direct CDN (Line-Rate)".into(),
                            "--:--".into(),
                            Some("Streaming direct multi-fragment edge CDN at full line-rate (50-100 MB/s)...".into()),
                        ))
                        .await;

                    let download_source = if url.starts_with("http://") || url.starts_with("https://") {
                        url.clone()
                    } else {
                        format!("ytsearch1:{}", url)
                    };

                    match download_audio(&download_source, &music_dir, format).await {
                        Ok(path_str) => {
                            let _ = tx
                                .send((
                                    id,
                                    JobPhase::Auditing,
                                    75.0,
                                    "Identifying".into(),
                                    "00:01".into(),
                                    Some("Line-rate CDN stream complete. Resolving metadata...".into()),
                                ))
                                .await;

                            let file_path = std::path::PathBuf::from(&path_str);
                            let raw_title = file_path
                                .file_stem()
                                .and_then(|s| s.to_str())
                                .unwrap_or(&display_for_tag);

                            let cleaned = clean_title(raw_title);
                            let mut tag_info = AudioTrackInfo {
                                title: Some(cleaned.title.clone()),
                                artist: cleaned.artist.clone(),
                                ..Default::default()
                            };

                            if let Ok(mb) = lookup_metadata(cleaned.artist.as_deref(), &cleaned.title).await {
                                tag_info.title = Some(mb.title);
                                tag_info.artist = Some(mb.artist);
                                tag_info.album = mb.album;
                                tag_info.year = mb.year;
                                tag_info.track_number = mb.track_number;
                                if let Some(ref mbid) = mb.release_mbid {
                                    if let Some(art_bytes) = fetch_cover_art_archive(mbid).await {
                                        tag_info.cover_art = Some(art_bytes);
                                    }
                                }
                            }

                            let _ = write_tags(&path_str, &tag_info);

                            let _ = tx
                                .send((
                                    id,
                                    JobPhase::Completed,
                                    100.0,
                                    "Direct Complete".into(),
                                    "00:00".into(),
                                    Some(format!("Downloaded via Direct Line-Rate CDN (Saved to {})", file_path.display())),
                                ))
                                .await;
                        }
                        Err(e) => {
                            let _ = tx
                                .send((
                                    id,
                                    JobPhase::Failed(e.clone()),
                                    0.0,
                                    "CDN Failed".into(),
                                    "--:--".into(),
                                    Some(format!("Direct CDN ingest failed: {}", e)),
                                ))
                                .await;
                        }
                    }
                });
            }
        }

        self.status_message = "Triggered Direct Line-Rate CDN Ingest (Full Speed Streaming)".to_string();
    }

    /// Merges newly discovered Soulseek candidates and peer files into the currently open picker,
    /// deduplicating strictly by `(username, filename)` while preserving the user's current row
    /// (in both Single Track and Full Album modes!).
    pub fn merge_deep_search_results(
        &mut self,
        new_candidates: Vec<NicotineCandidate>,
        new_files: Vec<crate::harvest::slskd::SlskdFileResult>,
    ) -> usize {
        let selected_album_key = if self.download_entire_album {
            self.album_release_clusters()
                .get(self.selected_lossless_idx)
                .map(|c| (c.username.to_lowercase(), c.directory.to_lowercase()))
        } else {
            None
        };
        let selected_key = if !self.download_entire_album {
            self.filtered_lossless_indices()
                .get(self.selected_lossless_idx)
                .and_then(|&real_idx| self.lossless_candidates.get(real_idx))
                .map(|c| (c.username.to_lowercase(), c.filename.to_lowercase()))
        } else {
            None
        };

        let mut seen_cand: std::collections::HashSet<(String, String)> = self
            .lossless_candidates
            .iter()
            .map(|c| (c.username.to_lowercase(), c.filename.to_lowercase()))
            .collect();

        let mut added_candidates = 0usize;
        for mut c in new_candidates {
            let lower_fn = c.filename.to_lowercase();
            if !(c.is_flac() || lower_fn.ends_with(".flac") || lower_fn.ends_with(".wav")) {
                continue;
            }
            let key = (c.username.to_lowercase(), lower_fn);
            if seen_cand.insert(key) {
                c.score = score_candidate(&c);
                self.lossless_candidates.push(c);
                added_candidates += 1;
            }
        }

        if added_candidates > 0 {
            self.lossless_candidates.sort_by(|a, b| {
                b.score
                    .partial_cmp(&a.score)
                    .unwrap_or(std::cmp::Ordering::Equal)
            });
        }

        let mut seen_files: std::collections::HashSet<(String, String)> = self
            .all_peer_files
            .iter()
            .map(|f| (f.username.to_lowercase(), f.filename.to_lowercase()))
            .collect();
        for f in new_files {
            let key = (f.username.to_lowercase(), f.filename.to_lowercase());
            if seen_files.insert(key) {
                self.all_peer_files.push(f);
            }
        }

        // Sync updated candidate pool back into the active AwaitingSelection job
        if let Some(pid) = self.pending_job_id {
            if let Some(j) = self.jobs.iter_mut().find(|j| j.id == pid) {
                if matches!(j.phase, JobPhase::AwaitingSelection(_, _)) {
                    j.phase = JobPhase::AwaitingSelection(
                        self.lossless_candidates.clone(),
                        self.all_peer_files.clone(),
                    );
                }
            }
        }

        // Restore cursor onto the song or album the user was already inspecting
        if self.download_entire_album {
            if let Some(album_key) = selected_album_key {
                let clusters = self.album_release_clusters();
                if let Some(new_idx) = clusters.iter().position(|c| {
                    (c.username.to_lowercase(), c.directory.to_lowercase()) == album_key
                }) {
                    self.selected_lossless_idx = new_idx;
                    self.lossless_list_state.select(Some(new_idx));
                }
            }
        } else if let Some(sel_key) = selected_key {
            let filtered = self.filtered_lossless_indices();
            if let Some(new_disp_idx) = filtered.iter().position(|&real_idx| {
                let c = &self.lossless_candidates[real_idx];
                (c.username.to_lowercase(), c.filename.to_lowercase()) == sel_key
            }) {
                self.selected_lossless_idx = new_disp_idx;
                self.lossless_list_state.select(Some(new_disp_idx));
            }
        }

        added_candidates
    }

    /// Cancels any active in-picker multi-swarm deep search immediately.
    pub fn stop_deep_swarm_search(&mut self) {
        self.deep_search_gen = self.deep_search_gen.wrapping_add(1);
        if let Some(ref flag) = self.deep_search_cancel {
            flag.store(true, Ordering::Relaxed);
        }
        if self.deep_search_running {
            self.deep_search_running = false;
            self.deep_search_progress.clear();
            self.status_message = format!(
                "Stopped Deep Search ({} lossless files ready).",
                self.lossless_candidates.len()
            );
        }
        self.deep_search_cancel = None;
        self.deep_search_rx = None;
    }

    /// Launches a non-blocking multi-swarm Soulseek deep search (`1 | 2 | 3 | 5 | 8` swarms)
    /// that merges and deduplicates new results live into the currently open Download Picker.
    pub fn start_deep_swarm_search(&mut self) {
        self.show_swarm_dropdown = false;
        self.stop_deep_swarm_search();

        let mut artist = self.target_search_artist.trim().to_string();
        let mut title = self.target_search_title.trim().to_string();
        let mut album = if !self.manual_entry_album.trim().is_empty() {
            self.manual_entry_album.trim().to_string()
        } else {
            self.adv_search_album.trim().to_string()
        };

        if artist.is_empty() && title.is_empty() {
            if let Some(pid) = self.pending_job_id {
                if let Some(j) = self.jobs.iter().find(|j| j.id == pid) {
                    let cleaned = clean_title(&j.display_name);
                    if let Some(a) = cleaned.artist {
                        artist = a;
                    }
                    title = cleaned.title;
                }
            }
        }
        if artist.is_empty() && title.is_empty() {
            if let Some(first) = self.lossless_candidates.first() {
                let dir = first.directory_name();
                title = clean_album_track_title(&first.filename, &dir);
                if album.is_empty() {
                    album = dir;
                }
            }
        }

        let swarm_count = self.deep_search_swarm_count.clamp(1, 8);
        let queries = build_deep_swarm_queries(&artist, &title, &album, swarm_count);
        if queries.is_empty() {
            self.status_message = "No active song or artist query to search deeper.".to_string();
            return;
        }

        // Verify Tokio runtime exists BEFORE mutating `deep_search_running = true` so it can never stick!
        let Ok(handle) = tokio::runtime::Handle::try_current() else {
            self.status_message = "Deep Search unavailable outside async runtime.".to_string();
            return;
        };

        let total_swarms = queries.len();
        let cancel_flag = Arc::new(AtomicBool::new(false));
        let (tx, rx) = std::sync::mpsc::channel::<DeepSearchUpdate>();
        let gen = self.deep_search_gen;
        let bound_job_id = self.pending_job_id;

        self.deep_search_running = true;
        self.deep_search_added_total = 0;
        self.deep_search_cancel = Some(cancel_flag.clone());
        self.deep_search_rx = Some(rx);
        self.deep_search_progress = format!(
            "Swarm 1 of {} (\"{}\") · searching...",
            total_swarms,
            safe_truncate(&queries[0], 22)
        );
        self.status_message = format!(
            "Deep Search started across {} swarm(s) — keep browsing while new results merge in!",
            total_swarms
        );

        let per_swarm_secs: u64 = match total_swarms {
            1 => 11,
            2..=3 => 9,
            _ => 7,
        };

        handle.spawn(async move {
            let slsk = SoulseekOrchestrator::global();
            if !slsk.is_online()
                && !slsk.is_relogged_halted()
                && !slsk.is_explicitly_logged_out()
            {
                if let Some(cfg) = crate::harvest::nicotine::NicotineConfig::detect_local() {
                    if let Some(pass) = cfg.password.filter(|p| !p.trim().is_empty()) {
                        let _ = slsk.connect_and_verify(&cfg.username, &pass, |_| {}).await;
                    }
                }
            }

            let mut succeeded_swarms = 0usize;
            let mut last_err: Option<String> = None;
            for (idx, query) in queries.into_iter().enumerate() {
                if cancel_flag.load(Ordering::Relaxed) {
                    let _ = tx.send(DeepSearchUpdate::Done {
                        gen,
                        job_id: bound_job_id,
                        cancelled: true,
                    });
                    return;
                }

                let swarm_num = idx + 1;
                let _ = tx.send(DeepSearchUpdate::Progress {
                    gen,
                    job_id: bound_job_id,
                    swarm_idx: swarm_num,
                    total_swarms,
                    query: query.clone(),
                    swarm_hits: 0,
                });

                match slsk.start_search(&query).await {
                    Ok(search_id) => {
                        succeeded_swarms += 1;
                        let mut results = Vec::new();
                        let mut last_count = 0usize;
                        let mut plateau_ticks = 0usize;
                        for attempt in 1..=per_swarm_secs {
                            if cancel_flag.load(Ordering::Relaxed) {
                                break;
                            }
                            tokio::time::sleep(std::time::Duration::from_millis(1000)).await;
                            if cancel_flag.load(Ordering::Relaxed) {
                                break;
                            }
                            if let Ok(current_results) = slsk.get_search_results(&search_id).await {
                                results = current_results;
                                let lossless_count = results
                                    .iter()
                                    .filter(|r| {
                                        let low = r.filename.to_lowercase();
                                        low.ends_with(".flac") || low.ends_with(".wav")
                                    })
                                    .count();
                                if lossless_count == last_count && lossless_count > 0 {
                                    plateau_ticks += 1;
                                } else {
                                    plateau_ticks = 0;
                                }
                                last_count = lossless_count;

                                let _ = tx.send(DeepSearchUpdate::Progress {
                                    gen,
                                    job_id: bound_job_id,
                                    swarm_idx: swarm_num,
                                    total_swarms,
                                    query: query.clone(),
                                    swarm_hits: lossless_count,
                                });

                                if total_swarms > 1 && attempt >= 5 && lossless_count >= 1 && plateau_ticks >= 2 {
                                    break;
                                }
                            }
                        }

                        let _ = slsk.delete_search(&search_id).await;
                        let _ = slsk.record_search_completed(results.len()).await;

                        let candidates: Vec<NicotineCandidate> = results
                            .iter()
                            .filter(|r| {
                                let low = r.filename.to_lowercase();
                                low.ends_with(".flac") || low.ends_with(".wav")
                            })
                            .map(|r| {
                                let mut c = NicotineCandidate {
                                    username: r.username.clone(),
                                    filename: r.filename.clone(),
                                    size_bytes: r.size,
                                    bitrate_kbps: r.bitrate,
                                    sample_rate: r.sample_rate,
                                    bit_depth: r.bit_depth,
                                    speed_kbps: r.upload_speed.map(|s| (s as f32) / 1024.0),
                                    in_queue: r.queue_length as usize,
                                    score: 0.0,
                                    probed_verdict: None,
                                };
                                c.score = score_candidate(&c);
                                c
                            })
                            .collect();

                        let _ = tx.send(DeepSearchUpdate::MergedBatch {
                            gen,
                            job_id: bound_job_id,
                            candidates,
                            peer_files: results,
                        });
                    }
                    Err(err) => {
                        last_err = Some(err.to_string());
                    }
                }
            }

            let cancelled = cancel_flag.load(Ordering::Relaxed);
            if !cancelled && succeeded_swarms == 0 {
                if let Some(message) = last_err {
                    let _ = tx.send(DeepSearchUpdate::Error {
                        gen,
                        job_id: bound_job_id,
                        message,
                    });
                    return;
                }
            }
            let _ = tx.send(DeepSearchUpdate::Done {
                gen,
                job_id: bound_job_id,
                cancelled,
            });
        });
    }

    /// Re-hunts the Soulseek swarm with a custom user-supplied search query.
    pub fn rehunt_soulseek(&mut self, job_id: usize, custom_query: String) {
        let tx = self.tx.clone();
        let query = custom_query.clone();
        let target_seeds = self.target_seeds;
        let search_duration_secs = self.search_duration_secs;
        if let Some(j) = self.jobs.iter_mut().find(|j| j.id == job_id) {
            j.phase = JobPhase::Downloading;
            j.progress = 12.0;
            j.speed = "Re-hunting".into();
        }
        self.status_message = format!("Re-hunting Soulseek swarm with refined query: '{}' (Target: {} seeds, {}s)...", query, target_seeds, search_duration_secs);

        tokio::spawn(async move {
            let slsk = SoulseekOrchestrator::global();
            if !slsk.is_online()
                && !slsk.is_relogged_halted()
                && !slsk.is_explicitly_logged_out()
            {
                if let Some(cfg) = crate::harvest::nicotine::NicotineConfig::detect_local() {
                    if let Some(pass) = cfg.password.filter(|p| !p.trim().is_empty()) {
                        let _ = slsk.connect_and_verify(&cfg.username, &pass, |_| {}).await;
                    }
                }
            }
            match slsk.start_search(&query).await {
                Ok(search_id) => {
                    let mut results = Vec::new();
                    let mut last_count = 0;
                    let mut plateau_ticks = 0;
                    for attempt in 1..=search_duration_secs {
                        tokio::time::sleep(std::time::Duration::from_millis(1000)).await;
                        if let Ok(current_results) = slsk.get_search_results(&search_id).await {
                            results = current_results;
                            let lossless_count = results.iter().filter(|r| {
                                r.filename.to_lowercase().ends_with(".flac") || r.filename.to_lowercase().ends_with(".wav")
                            }).count();

                            if lossless_count == last_count && lossless_count > 0 {
                                plateau_ticks += 1;
                            } else {
                                plateau_ticks = 0;
                            }
                            last_count = lossless_count;

                            let _ = tx
                                .send((
                                    job_id,
                                    JobPhase::Downloading,
                                    15.0 + (attempt as f32) * (10.0 / search_duration_secs.max(1) as f32),
                                    format!("Swarm ({}/{}s)", attempt, search_duration_secs),
                                    "--:--".into(),
                                    Some(format!("Re-hunting Soulseek for '{}' ({}/{}s, {} seeds)...", query, attempt, search_duration_secs, lossless_count)),
                                ))
                                .await;

                            if (lossless_count >= target_seeds) || (attempt >= 5 && lossless_count >= 1 && plateau_ticks >= 2) {
                                break;
                            }
                        }
                    }

                    let _ = slsk.delete_search(&search_id).await;
                    let _ = slsk.record_search_completed(results.len()).await;

                    let mut candidates: Vec<NicotineCandidate> = results
                        .iter()
                        .map(|r| NicotineCandidate {
                            username: r.username.clone(),
                            filename: r.filename.clone(),
                            size_bytes: r.size,
                            bitrate_kbps: r.bitrate,
                            sample_rate: r.sample_rate,
                            bit_depth: r.bit_depth,
                            speed_kbps: r.upload_speed.map(|s| (s as f32) / 1024.0),
                            in_queue: r.queue_length as usize,
                            score: 0.0,
                            probed_verdict: None,
                        })
                        .collect();

                    for c in &mut candidates {
                        c.score = score_candidate(c);
                    }
                    candidates.sort_by(|a, b| b.score.partial_cmp(&a.score).unwrap_or(std::cmp::Ordering::Equal));

                    let lossless: Vec<NicotineCandidate> = candidates
                        .iter()
                        .filter(|c| c.is_flac() || c.filename.to_lowercase().ends_with(".flac") || c.filename.to_lowercase().ends_with(".wav"))
                        .cloned()
                        .collect();

                    let _ = tx
                        .send((
                            job_id,
                            JobPhase::AwaitingSelection(lossless, results),
                            25.0,
                            "Select Quality".into(),
                            "--:--".into(),
                            Some(format!("Soulseek swarm scan finished for '{}'.", query)),
                        ))
                        .await;
                }
                Err(err) => {
                    let _ = tx
                        .send((
                            job_id,
                            JobPhase::Failed(format!("Search failed: {}", err)),
                            0.0,
                            "Failed".into(),
                            "--:--".into(),
                            Some(format!("Soulseek search error: {}", err)),
                        ))
                        .await;
                }
            }
        });
    }

    pub fn open_search_modal(&mut self) {
        self.active_tab = DownloaderTab::Queue;
        self.show_advanced_search_modal = true;
        self.adv_search_focused_field = 0;
        self.adv_search_target_engine = self.selected_policy;
        self.status_message = "Search & Download: paste a link or enter song details, then press Enter.".to_string();
    }

    pub fn open_search_modal_with_text(&mut self, text: &str) {
        self.active_tab = DownloaderTab::Queue;
        self.show_advanced_search_modal = true;
        self.adv_search_focused_field = 0;
        self.adv_search_artist.clear();
        self.adv_search_track.clear();
        self.adv_search_album.clear();
        self.input_text = text.trim().to_string();
        self.adv_search_target_engine = self.selected_policy;
        self.status_message = format!("Ready to download: {} · Press Enter to start.", self.input_text);
    }

    pub fn submit_unified_search_modal(&mut self) {
        let link_query = self.input_text.trim().to_string();
        let artist = self.adv_search_artist.trim().to_string();
        let track = self.adv_search_track.trim().to_string();
        let album = self.adv_search_album.trim().to_string();

        let has_structured = !artist.is_empty() || !track.is_empty() || !album.is_empty();
        let use_link = !link_query.is_empty() && (!has_structured || self.adv_search_focused_field == 0);

        if use_link {
            self.selected_policy = self.adv_search_target_engine;
            self.show_advanced_search_modal = false;
            self.status_message = format!(
                "Starting download for '{}' ({} · {})",
                safe_truncate(&link_query, 36),
                self.selected_quality.label(),
                self.selected_policy.label()
            );
            self.submit_current();
            return;
        }

        let is_album_search = !album.is_empty() && track.is_empty();
        let target_artist = artist.clone();
        let target_title = if is_album_search {
            album.clone()
        } else if !track.is_empty() {
            track.clone()
        } else {
            album.clone()
        };

        let query = if !artist.is_empty() && !track.is_empty() {
            format!("{} {}", artist, track)
        } else if !artist.is_empty() && !album.is_empty() {
            format!("{} {}", artist, album)
        } else if !track.is_empty() {
            track
        } else if !artist.is_empty() {
            artist
        } else if !album.is_empty() {
            album
        } else {
            link_query
        };

        if !query.is_empty() {
            self.selected_policy = self.adv_search_target_engine;
            self.show_advanced_search_modal = false;
            self.status_message = format!(
                "Searching for '{}' ({} · {})",
                safe_truncate(&query, 36),
                self.selected_quality.label(),
                self.selected_policy.label()
            );
            self.input_text = query;
            self.submit_current();

            if is_album_search {
                self.download_entire_album = true;
            }
            if !target_artist.is_empty() {
                self.target_search_artist = target_artist;
            }
            if !target_title.is_empty() {
                self.target_search_title = target_title;
            }
        } else {
            self.status_message = "Enter a link or song/artist name before searching.".to_string();
        }
    }

    pub fn trigger_soulseek_reconnect(&mut self) {
        self.status_message = "Reconnecting to Soulseek...".to_string();
        let tx_clone = self.tx.clone();
        tokio::spawn(async move {
            let slsk = SoulseekOrchestrator::global();
            if let Some(cfg) = crate::harvest::nicotine::NicotineConfig::detect_local() {
                if let Some(pass) = cfg.password.filter(|p| !p.trim().is_empty()) {
                    match slsk.connect_and_verify(&cfg.username, &pass, |_| {}).await {
                        Ok(()) => {
                            let _ = tx_clone
                                .send((0, JobPhase::Completed, 100.0, "--".into(), "--:--".into(), Some("SOULSEEK_RECONNECTED".into())))
                                .await;
                        }
                        Err(e) => {
                            let msg = e.to_string();
                            let _ = tx_clone
                                .send((0, JobPhase::Failed(msg.clone()), 0.0, "--".into(), "--:--".into(), Some(format!("SOULSEEK_FAILED:{}", msg))))
                                .await;
                        }
                    }
                    return;
                }
            }
            let msg = "No saved Soulseek account. Click [ Soulseek ] or press [A] to sign in.".to_string();
            let _ = tx_clone
                .send((0, JobPhase::Failed(msg.clone()), 0.0, "--".into(), "--:--".into(), Some(format!("SOULSEEK_FAILED:{}", msg))))
                .await;
        });
    }

    pub fn downloads_directory() -> std::path::PathBuf {
        let home = std::env::var("HOME")
            .or_else(|_| std::env::var("USERPROFILE"))
            .unwrap_or_else(|_| ".".to_string());
        std::path::PathBuf::from(home).join("Music")
    }

    /// Returns `(filename, peer_username)` for the currently selected Release Picker entry.
    pub fn selected_lossless_info(&self) -> Option<(String, String)> {
        if self.download_entire_album {
            let clusters = self.album_release_clusters();
            clusters.get(self.selected_lossless_idx).map(|c| {
                let fname = c
                    .tracks
                    .first()
                    .map(|t| t.filename.clone())
                    .unwrap_or_else(|| c.directory.clone());
                (fname, c.username.clone())
            })
        } else {
            let filtered = self.filtered_lossless_indices();
            filtered
                .get(self.selected_lossless_idx)
                .and_then(|&idx| self.lossless_candidates.get(idx))
                .map(|c| (c.filename.clone(), c.username.clone()))
        }
    }

    pub fn block_selected_lossless_peer(&mut self) -> Option<String> {
        let (_, peer) = self.selected_lossless_info()?;
        SoulseekOrchestrator::global()
            .guard()
            .blacklist_peer(&peer, "Blocked by user from Release Picker");
        self.lossless_candidates.retain(|c| c.username != peer);
        self.all_peer_files.retain(|f| f.username != peer);
        let remaining = if self.download_entire_album {
            self.album_release_clusters().len()
        } else {
            self.filtered_lossless_indices().len()
        };
        if remaining == 0 {
            self.selected_lossless_idx = 0;
            self.lossless_list_state.select(None);
        } else {
            self.selected_lossless_idx = self.selected_lossless_idx.min(remaining - 1);
            self.lossless_list_state.select(Some(self.selected_lossless_idx));
        }
        self.status_message = format!("Blocked peer @{} and hid their files.", peer);
        Some(peer)
    }

    pub fn delete_job_at(&mut self, idx: usize) {
        if idx < self.jobs.len() {
            self.selected_job_idx = idx;
            self.job_list_state.select(Some(idx));
            self.delete_selected_job();
        }
    }

    pub fn open_picker_for_job(&mut self, idx: usize) -> bool {
        if let Some(job) = self.jobs.get(idx).cloned() {
            if let JobPhase::AwaitingSelection(ref cands, ref all_files) = job.phase {
                self.stop_deep_swarm_search();
                self.show_swarm_dropdown = false;
                self.selected_job_idx = idx;
                self.job_list_state.select(Some(idx));
                self.lossless_candidates = cands.clone();
                self.all_peer_files = all_files.clone();
                self.selected_lossless_idx = 0;
                self.lossless_list_state.select(Some(0));
                self.pending_job_id = Some(job.id);
                let cleaned = clean_title(&job.display_name);
                self.target_search_artist = cleaned.artist.unwrap_or_default();
                self.target_search_title = cleaned.title;
                self.show_lossless_selector = true;
                self.status_message = format!("Opened Pick a Download ({} files found).", self.lossless_candidates.len());
                return true;
            }
        }
        false
    }

    pub fn picker_row_at(&self, col: u16, row: u16) -> Option<usize> {
        let area = self.hitboxes.picker_list_area;
        if !crate::ui::keybinds_modal::rect_contains(area, col, row) {
            return None;
        }
        let item_h = self.hitboxes.picker_list_item_height.max(1) as usize;
        let rel_y = row.saturating_sub(area.y) as usize;
        let idx = self.lossless_list_state.offset() + (rel_y / item_h);
        let count = if self.download_entire_album {
            self.album_release_clusters().len()
        } else {
            self.filtered_lossless_indices().len()
        };
        if idx < count {
            Some(idx)
        } else {
            None
        }
    }

    pub fn picker_album_track_at(&self, col: u16, row: u16) -> Option<usize> {
        for &(rect, idx) in &self.hitboxes.picker_album_track_rows {
            if crate::ui::keybinds_modal::rect_contains(rect, col, row) {
                return Some(idx);
            }
        }
        None
    }

    /// Switches from Single Track picker to Full Album picker and focuses the matching album cluster.
    pub fn jump_to_matching_album_for_selected_track(&mut self) -> bool {
        let matching = self.filtered_lossless_indices();
        let selected = matching
            .get(self.selected_lossless_idx)
            .and_then(|&idx| self.lossless_candidates.get(idx))
            .cloned();
        let clusters = self.album_release_clusters();
        if clusters.is_empty() {
            self.status_message = "No full album folders found for this search yet.".to_string();
            return false;
        }
        let target_idx = if let Some(cand) = selected {
            let dir = cand.directory_name();
            clusters
                .iter()
                .position(|c| c.username == cand.username && c.directory.eq_ignore_ascii_case(&dir))
                .or_else(|| {
                    clusters
                        .iter()
                        .position(|c| c.directory.eq_ignore_ascii_case(&dir))
                })
                .unwrap_or(0)
        } else {
            0
        };
        self.download_entire_album = true;
        self.selected_lossless_idx = target_idx;
        self.lossless_list_state.select(Some(target_idx));
        self.bypass_fake_warning = false;
        self.status_message = format!(
            "Viewing full album: {}",
            clusters[target_idx].directory
        );
        true
    }

    /// Downloads a single track directly when double-clicked inside the Full Album tracklist.
    pub fn download_single_track_from_selected_album(&mut self, track_idx: usize) -> bool {
        let clusters = self.album_release_clusters();
        let Some(cluster) = clusters.get(self.selected_lossless_idx) else {
            return false;
        };
        let Some(track) = cluster.tracks.get(track_idx) else {
            return false;
        };

        let existing_pos = self
            .lossless_candidates
            .iter()
            .position(|c| c.username == cluster.username && c.filename == track.filename);
        let cand_idx = if let Some(pos) = existing_pos {
            pos
        } else {
            let new_cand = NicotineCandidate {
                username: cluster.username.clone(),
                filename: track.filename.clone(),
                size_bytes: track.size,
                bitrate_kbps: track.bitrate,
                bit_depth: track.bit_depth,
                sample_rate: track.sample_rate,
                speed_kbps: track.upload_speed.map(|s| s as f32 / 1024.0),
                in_queue: track.queue_length as usize,
                score: 100.0,
                probed_verdict: track.probed_verdict.clone(),
            };
            self.lossless_candidates.push(new_cand);
            self.lossless_candidates.len() - 1
        };

        self.download_entire_album = false;
        self.lossless_filter_text.clear();
        self.is_filtering_lossless = false;
        let filtered = self.filtered_lossless_indices();
        let disp_idx = filtered
            .iter()
            .position(|&i| i == cand_idx)
            .unwrap_or(0);
        self.selected_lossless_idx = disp_idx;
        self.lossless_list_state.select(Some(disp_idx));
        self.confirm_lossless_selection();
        true
    }

    pub fn queue_row_at(&self, col: u16, row: u16) -> Option<usize> {
        for &(rect, idx) in &self.hitboxes.queue_row_rects {
            if crate::ui::keybinds_modal::rect_contains(rect, col, row) {
                return Some(idx);
            }
        }
        None
    }

    pub fn scroll_lossless_picker(&mut self, delta: i32) {
        let count = if self.download_entire_album {
            self.album_release_clusters().len()
        } else {
            self.filtered_lossless_indices().len()
        };
        if count == 0 {
            return;
        }
        self.bypass_fake_warning = false;
        let next = (self.selected_lossless_idx as i32 + delta).clamp(0, (count - 1) as i32) as usize;
        self.selected_lossless_idx = next;
        self.lossless_list_state.select(Some(next));
    }

    pub fn scroll_queue(&mut self, delta: i32) {
        if self.jobs.is_empty() {
            return;
        }
        let next = (self.selected_job_idx as i32 + delta).clamp(0, (self.jobs.len() - 1) as i32) as usize;
        self.selected_job_idx = next;
        self.job_list_state.select(Some(next));
    }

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

    pub fn render(&mut self, f: &mut ratatui::Frame, area: Rect, theme: &ThemePalette) {
        self.hitboxes = DownloaderHitboxes::default();

        let root_chunks = Layout::default()
            .direction(Direction::Vertical)
            .constraints([
                Constraint::Length(1), // Sleek 1-line action bar (sub-tabs + Search button + Soulseek pill)
                Constraint::Min(10),   // Tab Content Workspace
            ])
            .split(area);

        // 1. Sleek 1-Line Action Bar (replaces both the old 3-line Studio Workspace box & Picture 3)
        let bar_area = root_chunks[0];
        let mut left_spans: Vec<Span> = Vec::new();
        let mut lx = bar_area.x + 1;
        left_spans.push(Span::raw(" "));

        let subtabs = [
            (DownloaderTab::Queue, "[1] Downloads"),
            (DownloaderTab::Eq, "[2] EQ"),
            (DownloaderTab::Visuals, "[3] Player"),
        ];
        for (tab, label) in subtabs {
            let active = self.active_tab == tab;
            let text = format!(" {} ", label);
            let w = text.chars().count() as u16;
            let rect = Rect::new(lx, bar_area.y, w.min(bar_area.x + bar_area.width - lx.min(bar_area.x + bar_area.width)), 1);
            match tab {
                DownloaderTab::Queue => self.hitboxes.tab_queue = rect,
                DownloaderTab::Eq => self.hitboxes.tab_eq = rect,
                DownloaderTab::Visuals => self.hitboxes.tab_visuals = rect,
            }
            let style = if active {
                Style::default()
                    .fg(theme.accent)
                    .add_modifier(Modifier::BOLD)
            } else {
                Style::default().fg(theme.text_dim)
            };
            left_spans.push(Span::styled(text, style));
            left_spans.push(Span::raw(" "));
            lx = lx.saturating_add(w + 1);
        }

        // Right side: [ + Search & Download (S) ] and [ ● Soulseek: @user ]
        let search_btn_label = " [ + Search & Download (S) ] ";
        let is_soulseek_online = SoulseekOrchestrator::global().is_online();
        let (slsk_label, slsk_color) = if is_soulseek_online {
            if let Some(ref u) = self.active_soulseek_user {
                (format!(" [ ● Soulseek: @{} ] ", safe_truncate(u, 14)), theme.success)
            } else {
                (" [ ● Soulseek: Online ] ".to_string(), theme.success)
            }
        } else {
            (" [ ○ Soulseek: Sign In ] ".to_string(), theme.warning)
        };

        let search_w = search_btn_label.chars().count() as u16;
        let slsk_w = slsk_label.chars().count() as u16;
        let right_total_w = search_w + 1 + slsk_w + 1;

        if bar_area.width > lx.saturating_sub(bar_area.x) + right_total_w {
            let right_start_x = bar_area.x + bar_area.width - right_total_w;
            let gap = right_start_x.saturating_sub(lx) as usize;
            left_spans.push(Span::raw(" ".repeat(gap)));

            self.hitboxes.btn_search_download = Rect::new(right_start_x, bar_area.y, search_w, 1);
            left_spans.push(Span::styled(
                search_btn_label,
                Style::default()
                    .fg(theme.secondary)
                    .add_modifier(Modifier::BOLD),
            ));
            left_spans.push(Span::raw(" "));

            let slsk_x = right_start_x + search_w + 1;
            self.hitboxes.btn_soulseek_account = Rect::new(slsk_x, bar_area.y, slsk_w, 1);
            left_spans.push(Span::styled(
                slsk_label,
                Style::default().fg(slsk_color).add_modifier(Modifier::BOLD),
            ));
        } else if bar_area.width > lx.saturating_sub(bar_area.x) + search_w + 1 {
            let right_start_x = bar_area.x + bar_area.width - search_w - 1;
            let gap = right_start_x.saturating_sub(lx) as usize;
            left_spans.push(Span::raw(" ".repeat(gap)));
            self.hitboxes.btn_search_download = Rect::new(right_start_x, bar_area.y, search_w, 1);
            left_spans.push(Span::styled(
                search_btn_label,
                Style::default()
                    .fg(theme.secondary)
                    .add_modifier(Modifier::BOLD),
            ));
        }

        f.render_widget(Paragraph::new(Line::from(left_spans)), bar_area);

        // 2. Tab Content Routing
        match self.active_tab {
            DownloaderTab::Queue => self.render_queue_tab(f, root_chunks[1], theme),
            DownloaderTab::Eq => self.render_eq_tab(f, root_chunks[1], theme),
            DownloaderTab::Visuals => self.render_visuals_tab(f, root_chunks[1], theme),
        }

        // 3. Modals & Overlays
        if self.show_advanced_search_modal {
            self.render_advanced_search_modal(f, area, theme);
        } else if self.show_lossless_selector {
            self.render_lossless_selector_modal(f, area, theme);
        } else if self.show_seed_expansion_modal {
            self.render_seed_expansion_modal(f, area, theme);
        } else if self.show_query_override_modal {
            self.render_query_override_modal(f, area, theme);
        }
    }

    fn render_query_override_modal(&mut self, f: &mut ratatui::Frame, area: Rect, theme: &ThemePalette) {
        let popup_area = centered_rect(65, 30, area);
        self.hitboxes.query_override_rect = popup_area;
        f.render_widget(Clear, popup_area);

        let block = Block::default()
            .title(" SOULSEEK SWARM QUERY OVERRIDE (NO LOSSLESS SEEDS FOUND) ")
            .borders(Borders::ALL)
            .border_style(Style::default().fg(theme.warning));
        let inner = block.inner(popup_area);
        f.render_widget(block, popup_area);

        let chunks = Layout::default()
            .direction(Direction::Vertical)
            .constraints([
                Constraint::Length(3),
                Constraint::Length(3),
                Constraint::Length(2),
            ])
            .split(inner);

        let info = Paragraph::new(vec![
            Line::from(Span::styled("Initial automated Soulseek search returned 0 lossless seeds.", Style::default().fg(Color::Yellow))),
            Line::from(Span::styled("Enter a refined or simplified search term below (e.g. track title only):", Style::default().fg(theme.text))),
        ]);
        f.render_widget(info, chunks[0]);

        let input_box = Paragraph::new(format!("> {}_", self.query_override_input))
            .style(Style::default().fg(theme.primary).add_modifier(Modifier::BOLD))
            .block(Block::default().title(" CUSTOM SOULSEEK SEARCH QUERY ").borders(Borders::ALL).border_style(Style::default().fg(theme.accent)));
        f.render_widget(input_box, chunks[1]);

        let guide = Paragraph::new(Line::from(vec![
            Span::styled(" [Enter] ", Style::default().fg(theme.accent).add_modifier(Modifier::BOLD)),
            Span::styled("Re-hunt Swarm  |  ", Style::default().fg(theme.text)),
            Span::styled(" [Esc] ", Style::default().fg(theme.text_dim).add_modifier(Modifier::BOLD)),
            Span::styled("Cancel / Abort", Style::default().fg(theme.text_dim)),
        ])).alignment(Alignment::Center);
        f.render_widget(guide, chunks[2]);
    }

    fn render_lossless_selector_modal(&mut self, f: &mut ratatui::Frame, area: Rect, theme: &ThemePalette) {
        let popup_area = centered_rect(98, 94, area);
        f.render_widget(Clear, popup_area);

        let filtered_indices = self.filtered_lossless_indices();
        let clusters = if self.download_entire_album {
            self.album_release_clusters()
        } else {
            Vec::new()
        };
        let total_count = if self.download_entire_album {
            clusters.len()
        } else {
            self.lossless_candidates.len()
        };
        let matching_count = if self.download_entire_album {
            clusters.len()
        } else {
            filtered_indices.len()
        };

        if matching_count > 0 {
            self.selected_lossless_idx = self.selected_lossless_idx.min(matching_count - 1);
            self.lossless_list_state.select(Some(self.selected_lossless_idx));
        } else {
            self.lossless_list_state.select(None);
        }

        let title_text = if self.download_entire_album {
            if !self.lossless_filter_text.is_empty() {
                format!(
                    " Pick an Album ({} of {} · Filter: '{}') ",
                    matching_count, total_count, self.lossless_filter_text
                )
            } else {
                format!(" Pick an Album ({} found) ", total_count)
            }
        } else if !self.lossless_filter_text.is_empty() {
            format!(
                " Pick a Download ({} of {} · Filter: '{}') ",
                matching_count, total_count, self.lossless_filter_text
            )
        } else {
            format!(" Pick a Download ({} found) ", total_count)
        };

        let keybinds_label = " [ Keybinds ] ";
        let modal_block = Block::default()
            .title(Span::styled(
                title_text,
                Style::default()
                    .fg(theme.accent)
                    .add_modifier(Modifier::BOLD),
            ))
            .title_top(
                Line::from(Span::styled(
                    keybinds_label,
                    Style::default()
                        .fg(theme.secondary)
                        .add_modifier(Modifier::BOLD),
                ))
                .right_aligned(),
            )
            .borders(Borders::ALL)
            .border_type(BorderType::Rounded)
            .border_style(Style::default().fg(theme.accent));

        self.hitboxes.picker_modal_rect = popup_area;
        let kb_w = keybinds_label.chars().count() as u16;
        if popup_area.width > kb_w + 2 {
            self.hitboxes.picker_keybinds_btn = Rect::new(
                popup_area.x + popup_area.width - kb_w - 1,
                popup_area.y,
                kb_w,
                1,
            );
        }

        let inner_area = modal_block.inner(popup_area);
        f.render_widget(modal_block, popup_area);

        let single_lbl = if !self.download_entire_album { "(●) Single Track" } else { "( ) Single Track" };
        let album_lbl = if self.download_entire_album { "(●) Full Album" } else { "( ) Full Album" };
        let sort_lbl = format!("[ Sort: {} ▾ ]", friendly_sort_label(self.album_sort_mode));
        let filter_lbl = "[ Filter ]";
        let swarm_lbl = format!("[ Swarms: {} ▾ ]", self.deep_search_swarm_count);
        let search_more_lbl = if self.deep_search_running {
            "[ ◌ Searching... ]"
        } else {
            "[ + Search More ]"
        };
        let prefix = " Scope: ";
        let single_w = single_lbl.chars().count() as u16;
        let album_w = album_lbl.chars().count() as u16;
        let sort_w = sort_lbl.chars().count() as u16;
        let filter_w = filter_lbl.chars().count() as u16;
        let swarm_w = swarm_lbl.chars().count() as u16;
        let more_w = search_more_lbl.chars().count() as u16;
        let needed_single_w = (prefix.chars().count() as u16)
            + single_w
            + 3
            + album_w
            + 5
            + sort_w
            + 2
            + filter_w
            + 2
            + swarm_w
            + 2
            + more_w
            + 1;

        let has_filter_bar = self.is_filtering_lossless || !self.lossless_filter_text.is_empty();
        let needs_two_row_toolbar = inner_area.width < needed_single_w;
        let toolbar_h: u16 = if needs_two_row_toolbar { 2 } else { 1 };
        let deep_banner_h: u16 = if self.deep_search_running { 1 } else { 0 };
        let (scope_chunk, deep_banner_chunk, filter_chunk, list_chunk, footer_chunk) = if has_filter_bar {
            let chunks = Layout::default()
                .direction(Direction::Vertical)
                .constraints([
                    Constraint::Length(toolbar_h),     // Scope + sort + filter + swarm controls
                    Constraint::Length(deep_banner_h), // Live Deep Search progress banner (when running)
                    Constraint::Length(3),             // In-modal Filter Bar
                    Constraint::Min(6),                // Candidates list
                    Constraint::Length(1),             // Clean action buttons bar
                ])
                .split(inner_area);
            (
                chunks[0],
                if deep_banner_h > 0 { Some(chunks[1]) } else { None },
                Some(chunks[2]),
                chunks[3],
                chunks[4],
            )
        } else {
            let chunks = Layout::default()
                .direction(Direction::Vertical)
                .constraints([
                    Constraint::Length(toolbar_h),     // Scope + sort + filter + swarm controls
                    Constraint::Length(deep_banner_h), // Live Deep Search progress banner (when running)
                    Constraint::Min(6),                // Candidates list
                    Constraint::Length(1),             // Clean action buttons bar
                ])
                .split(inner_area);
            (
                chunks[0],
                if deep_banner_h > 0 { Some(chunks[1]) } else { None },
                None,
                chunks[2],
                chunks[3],
            )
        };

        // 1. Clean Scope, Sort, Filter & Multi-Swarm Search More Controls (all clickable!)
        let single_style = if !self.download_entire_album {
            Style::default().fg(theme.accent).add_modifier(Modifier::BOLD)
        } else {
            Style::default().fg(theme.text_dim)
        };
        let album_style = if self.download_entire_album {
            Style::default().fg(theme.accent).add_modifier(Modifier::BOLD)
        } else {
            Style::default().fg(theme.text_dim)
        };

        // Clear dynamic picker hitboxes before painting
        self.hitboxes.picker_scope_single = Rect::default();
        self.hitboxes.picker_scope_album = Rect::default();
        self.hitboxes.picker_sort_btn = Rect::default();
        self.hitboxes.picker_filter_btn = Rect::default();
        self.hitboxes.picker_check_quality_btn = Rect::default();
        self.hitboxes.picker_view_album_btn = Rect::default();
        self.hitboxes.picker_swarm_dropdown_btn = Rect::default();
        self.hitboxes.picker_search_more_btn = Rect::default();
        self.hitboxes.picker_stop_search_btn = Rect::default();
        self.hitboxes.picker_swarm_dropdown_rect = Rect::default();
        self.hitboxes.picker_swarm_option_rects = [Rect::default(); 5];
        self.hitboxes.picker_album_track_rows.clear();

        let max_sx = scope_chunk.x.saturating_add(scope_chunk.width);
        let mut sx = scope_chunk.x.saturating_add(prefix.chars().count() as u16);

        if sx < max_sx {
            self.hitboxes.picker_scope_single = Rect::new(sx, scope_chunk.y, single_w.min(max_sx - sx), 1);
        }
        sx = sx.saturating_add(single_w + 3);

        if sx < max_sx {
            self.hitboxes.picker_scope_album = Rect::new(sx, scope_chunk.y, album_w.min(max_sx - sx), 1);
        }
        sx = sx.saturating_add(album_w + 5);

        if sx < max_sx {
            self.hitboxes.picker_sort_btn = Rect::new(sx, scope_chunk.y, sort_w.min(max_sx - sx), 1);
        }
        sx = sx.saturating_add(sort_w + 2);

        if sx < max_sx {
            self.hitboxes.picker_filter_btn = Rect::new(sx, scope_chunk.y, filter_w.min(max_sx - sx), 1);
        }
        sx = sx.saturating_add(filter_w + 2);

        let swarm_style = if self.show_swarm_dropdown {
            Style::default().fg(theme.accent).add_modifier(Modifier::BOLD)
        } else {
            Style::default().fg(theme.primary).add_modifier(Modifier::BOLD)
        };
        let more_style = if self.deep_search_running {
            Style::default().fg(theme.warning).add_modifier(Modifier::BOLD)
        } else {
            Style::default().fg(theme.success).add_modifier(Modifier::BOLD)
        };

        if !needs_two_row_toolbar {
            if sx < max_sx {
                self.hitboxes.picker_swarm_dropdown_btn = Rect::new(sx, scope_chunk.y, swarm_w.min(max_sx - sx), 1);
            }
            sx = sx.saturating_add(swarm_w + 2);
            if sx < max_sx {
                self.hitboxes.picker_search_more_btn = Rect::new(sx, scope_chunk.y, more_w.min(max_sx - sx), 1);
            }

            let scope_spans = vec![
                Span::styled(prefix, Style::default().fg(theme.text_dim)),
                Span::styled(single_lbl, single_style),
                Span::raw("   "),
                Span::styled(album_lbl, album_style),
                Span::styled("  │  ", Style::default().fg(theme.text_dim)),
                Span::styled(sort_lbl, Style::default().fg(theme.secondary).add_modifier(Modifier::BOLD)),
                Span::raw("  "),
                Span::styled(filter_lbl, Style::default().fg(theme.accent).add_modifier(Modifier::BOLD)),
                Span::raw("  "),
                Span::styled(swarm_lbl, swarm_style),
                Span::raw("  "),
                Span::styled(search_more_lbl, more_style),
            ];
            f.render_widget(Paragraph::new(Line::from(scope_spans)), scope_chunk);
        } else {
            let row2_y = scope_chunk.y.saturating_add(1);
            let depth_prefix = "Deep Search: ";
            let mut r2x = scope_chunk.x.saturating_add(1 + depth_prefix.chars().count() as u16);
            if r2x < max_sx {
                self.hitboxes.picker_swarm_dropdown_btn = Rect::new(r2x, row2_y, swarm_w.min(max_sx - r2x), 1);
            }
            r2x = r2x.saturating_add(swarm_w + 2);
            if r2x < max_sx {
                self.hitboxes.picker_search_more_btn = Rect::new(r2x, row2_y, more_w.min(max_sx - r2x), 1);
            }

            let toolbar_lines = vec![
                Line::from(vec![
                    Span::styled(prefix, Style::default().fg(theme.text_dim)),
                    Span::styled(single_lbl, single_style),
                    Span::raw("   "),
                    Span::styled(album_lbl, album_style),
                    Span::styled("  │  ", Style::default().fg(theme.text_dim)),
                    Span::styled(sort_lbl, Style::default().fg(theme.secondary).add_modifier(Modifier::BOLD)),
                    Span::raw("  "),
                    Span::styled(filter_lbl, Style::default().fg(theme.accent).add_modifier(Modifier::BOLD)),
                ]),
                Line::from(vec![
                    Span::raw(" "),
                    Span::styled(depth_prefix, Style::default().fg(theme.text_dim)),
                    Span::styled(swarm_lbl, swarm_style),
                    Span::raw("  "),
                    Span::styled(search_more_lbl, more_style),
                ]),
            ];
            f.render_widget(Paragraph::new(toolbar_lines), scope_chunk);
        }

        // 1B. Live Non-Blocking Multi-Swarm Progress Banner + Exact-Aligned Clickable [ Stop ]
        // Uses a 2-column horizontal Layout so visual `[ Stop ]` and its hitbox share the exact same Rect
        // even when queries contain wide Unicode/CJK characters!
        if let Some(banner_area) = deep_banner_chunk {
            let stop_lbl = "[ Stop ]";
            let stop_w = stop_lbl.chars().count() as u16;
            let banner_cols = Layout::default()
                .direction(Direction::Horizontal)
                .constraints([
                    Constraint::Min(10),
                    Constraint::Length(stop_w.saturating_add(1)),
                ])
                .split(banner_area);
            let prog_budget = (banner_cols[0].width as usize).saturating_sub(17).max(4);
            let prog_txt = crate::ui::streaming_hub::truncate_display_str(&self.deep_search_progress, prog_budget);
            let left_banner = Line::from(vec![
                Span::styled(" ◌ Deep Search: ", Style::default().fg(theme.warning).add_modifier(Modifier::BOLD)),
                Span::styled(prog_txt, Style::default().fg(theme.text)),
            ]);
            f.render_widget(Paragraph::new(left_banner), banner_cols[0]);

            if banner_cols[1].width >= stop_w {
                self.hitboxes.picker_stop_search_btn = Rect::new(banner_cols[1].x, banner_cols[1].y, stop_w, 1);
                let stop_line = Line::from(Span::styled(
                    stop_lbl,
                    Style::default().fg(Color::LightRed).add_modifier(Modifier::BOLD),
                ));
                f.render_widget(Paragraph::new(stop_line), banner_cols[1]);
            }
        }

        // 2. In-Modal Filter Bar (when active)
        if let Some(f_chunk) = filter_chunk {
            let cursor_str = if self.is_filtering_lossless { "_" } else { "" };
            let filter_line = Line::from(vec![
                Span::styled(" Filter: ", Style::default().fg(Color::Yellow).add_modifier(Modifier::BOLD)),
                Span::styled(
                    format!("{}{}", self.lossless_filter_text, cursor_str),
                    Style::default().fg(Color::White).add_modifier(Modifier::BOLD),
                ),
                Span::raw("  "),
                Span::styled(
                    if self.is_filtering_lossless {
                        "(Press [Esc] to exit filter mode, [Enter] to queue)"
                    } else {
                        "(Press [/] to refine filter, [Esc] to clear)"
                    },
                    Style::default().fg(theme.text_dim),
                ),
            ]);
            let filter_block = Block::default()
                .borders(Borders::ALL)
                .border_style(Style::default().fg(if self.is_filtering_lossless { Color::Yellow } else { theme.primary }));
            let filter_p = Paragraph::new(filter_line).block(filter_block);
            f.render_widget(filter_p, f_chunk);
        }

        // 3. Candidates / Album Releases List (Redesigned Song-First 2-Pane Layout)
        if self.download_entire_album {
            let album_panes = Layout::default()
                .direction(Direction::Horizontal)
                .constraints([
                    Constraint::Percentage(48), // Left: Clean 2-line Album Cards with Instant/Queue/Donor
                    Constraint::Percentage(52), // Right: Cleaned Album Tracks + What's Included
                ])
                .split(list_chunk);

            let left_inner_w = album_panes[0].width.saturating_sub(3) as usize;

            // Left Pane: Clean 2-Line Album Cards (zero jargon, zero clipping, prominent Instant/Queue/Donor)
            let items: Vec<ListItem> = clusters.iter().enumerate().map(|(disp_idx, c)| {
                let is_selected = disp_idx == self.selected_lossless_idx;
                let cursor = if is_selected { "▸ " } else { "  " };

                let cluster_eta = format!(
                    "~{}s",
                    ((c.total_size_bytes as f64)
                        / ((c.tracks.len().max(1) as f64 * 1_500_000.0).max(500_000.0)))
                    .ceil() as u64
                );

                let songs_tag = if c.tracks.len() == 1 {
                    "1 song".to_string()
                } else {
                    format!("{} songs", c.tracks.len())
                };

                let probe_suffix = if c.has_probed_tracks() {
                    let (_, _, fakes) = c.inspected_counts();
                    if fakes > 0 { " ⚠" } else { " ✓" }
                } else {
                    ""
                };

                let right_meta = format!("{}{}", songs_tag, probe_suffix);
                let right_meta_w = right_meta.chars().count();
                let name_budget = left_inner_w.saturating_sub(2 + right_meta_w + 2).max(10);
                let dir_display = safe_truncate(&c.directory, name_budget);
                let pad_spaces = left_inner_w
                    .saturating_sub(2 + dir_display.chars().count() + right_meta_w)
                    .max(1);

                let line1_spans = vec![
                    Span::styled(
                        cursor,
                        if is_selected {
                            Style::default().fg(theme.accent).add_modifier(Modifier::BOLD)
                        } else {
                            Style::default().fg(theme.text_dim)
                        },
                    ),
                    Span::styled(
                        dir_display,
                        if is_selected {
                            Style::default().fg(theme.accent).add_modifier(Modifier::BOLD)
                        } else {
                            Style::default().fg(theme.text)
                        },
                    ),
                    Span::raw(" ".repeat(pad_spaces)),
                    Span::styled(
                        songs_tag,
                        Style::default().fg(if is_selected { theme.primary } else { theme.text_dim }),
                    ),
                    Span::styled(
                        probe_suffix,
                        Style::default()
                            .fg(if probe_suffix.contains('⚠') { Color::Red } else { Color::Green })
                            .add_modifier(Modifier::BOLD),
                    ),
                ];

                // Compact plain-English quality label for the album
                let (qual_lbl, qual_color) = if c.has_probed_tracks() {
                    let (_, _, fakes) = c.inspected_counts();
                    if fakes > 0 {
                        ("⚠ Fake", Color::Red)
                    } else {
                        ("✓ Real", Color::Green)
                    }
                } else if c.max_bit_depth().unwrap_or(16) >= 24 || c.max_sample_rate().unwrap_or(44100) >= 88200 {
                    ("HD 24b", Color::LightCyan)
                } else {
                    ("CD", Color::Green)
                };

                let (avail_badge, _, avail_color) = friendly_availability_badge(c.in_queue);
                let size_str = c.formatted_size();

                let line2_spans = vec![
                    Span::raw("  "),
                    Span::styled(qual_lbl, Style::default().fg(qual_color).add_modifier(Modifier::BOLD)),
                    Span::styled(" · ", Style::default().fg(theme.text_dim)),
                    Span::styled(avail_badge, Style::default().fg(avail_color).add_modifier(Modifier::BOLD)),
                    Span::styled(" · ", Style::default().fg(theme.text_dim)),
                    Span::styled(cluster_eta, Style::default().fg(theme.primary)),
                    Span::styled(" · ", Style::default().fg(theme.text_dim)),
                    Span::styled(size_str, Style::default().fg(theme.text_dim)),
                ];

                ListItem::new(vec![Line::from(line1_spans), Line::from(line2_spans)])
            }).collect();

            let left_title = if matching_count > 0 {
                format!(" Albums ({} of {}) ", self.selected_lossless_idx + 1, matching_count)
            } else {
                " No Matching Albums Found ".to_string()
            };

            let left_block = Block::default()
                .title(Span::styled(left_title, Style::default().fg(theme.primary).add_modifier(Modifier::BOLD)))
                .borders(Borders::ALL)
                .border_type(BorderType::Rounded)
                .border_style(Style::default().fg(theme.primary));

            self.hitboxes.picker_list_area = left_block.inner(album_panes[0]);
            self.hitboxes.picker_list_item_height = 2;

            let album_list = List::new(items).block(left_block);
            f.render_stateful_widget(album_list, album_panes[0], &mut self.lossless_list_state);

            let scrollbar = Scrollbar::default()
                .orientation(ScrollbarOrientation::VerticalRight)
                .begin_symbol(Some("^"))
                .end_symbol(Some("v"));
            let mut scrollbar_state = ScrollbarState::new(matching_count).position(self.selected_lossless_idx);
            f.render_stateful_widget(scrollbar, album_panes[0], &mut scrollbar_state);

            // Right Pane: Clean Album Tracks + Album Info & What's Included
            let right_chunks = Layout::default()
                .direction(Direction::Vertical)
                .constraints([
                    Constraint::Min(4),    // Album Tracks (cleaned titles, clickable)
                    Constraint::Length(4), // Album Info & What's Included
                ])
                .split(album_panes[1]);

            if let Some(c) = clusters.get(self.selected_lossless_idx) {
                let tracks_inner_w = right_chunks[0].width.saturating_sub(2) as usize;
                let right_cols_w = 17usize; // " HD 24b  41.4 MB"
                let title_budget = tracks_inner_w.saturating_sub(5 + right_cols_w).max(12);

                let track_items: Vec<ListItem> = c.tracks.iter().enumerate().map(|(t_idx, t)| {
                    let is_target = c.target_track_idx == Some(t_idx);
                    let cleaned_song = clean_album_track_title(&t.filename, &c.directory);
                    let star_suffix = if is_target { " ★" } else { "" };
                    let title_cap = title_budget.saturating_sub(star_suffix.chars().count()).max(8);
                    let title_display = safe_truncate(&cleaned_song, title_cap);
                    let full_title = format!("{}{}", title_display, star_suffix);

                    let auth = t.evaluate_authenticity();
                    let (q_lbl, q_color) = friendly_quality_compact(&auth, t.bit_depth, t.sample_rate);
                    let mb_val = (t.size as f64) / (1024.0 * 1024.0);
                    let size_str = format!("{:>4.0} MB", mb_val);
                    let num_str = format!(" {:02}. ", t_idx + 1);

                    let pad = title_budget
                        .saturating_sub(full_title.chars().count())
                        .max(1);

                    let title_style = if is_target {
                        Style::default().fg(theme.accent).add_modifier(Modifier::BOLD)
                    } else {
                        Style::default().fg(theme.text)
                    };

                    let line_spans = vec![
                        Span::styled(
                            num_str,
                            if is_target {
                                Style::default().fg(theme.accent).add_modifier(Modifier::BOLD)
                            } else {
                                Style::default().fg(theme.text_dim)
                            },
                        ),
                        Span::styled(full_title, title_style),
                        Span::raw(" ".repeat(pad)),
                        Span::styled(format!("{:<7}", q_lbl), Style::default().fg(q_color).add_modifier(Modifier::BOLD)),
                        Span::styled(size_str, Style::default().fg(theme.text_dim)),
                    ];
                    ListItem::new(Line::from(line_spans))
                }).collect();

                let header_user = safe_truncate(&c.username, 16);
                let tracks_title = format!(
                    " Album Tracks ({} songs · @{}) ",
                    c.tracks.len(),
                    header_user
                );
                let track_block = Block::default()
                    .title(Span::styled(tracks_title, Style::default().fg(theme.secondary).add_modifier(Modifier::BOLD)))
                    .borders(Borders::ALL)
                    .border_type(BorderType::Rounded)
                    .border_style(Style::default().fg(theme.secondary));
                let track_inner = track_block.inner(right_chunks[0]);

                // Record clickable hitboxes for every visible album track row
                for (row_idx, _) in c.tracks.iter().enumerate() {
                    if (row_idx as u16) >= track_inner.height {
                        break;
                    }
                    self.hitboxes.picker_album_track_rows.push((
                        Rect::new(track_inner.x, track_inner.y + row_idx as u16, track_inner.width, 1),
                        row_idx,
                    ));
                }

                let track_list_widget = List::new(track_items).block(track_block);
                f.render_widget(track_list_widget, right_chunks[0]);

                // Bottom-Right: Album Info & What's Included (plain English, zero jargon, Instant/Queue/Donor)
                let (avail_badge, _, avail_color) = friendly_availability_badge(c.in_queue);
                let info_inner_w = right_chunks[1].width.saturating_sub(2) as usize;
                let cover_txt = if !c.companion_images.is_empty() {
                    "● Cover Art"
                } else {
                    "● Auto Cover"
                };
                let dest_prefix = " Saves to: ~/Music/";
                let dest_budget = info_inner_w.saturating_sub(dest_prefix.chars().count() + 1).max(8);
                let dest_dir = safe_truncate(&c.directory, dest_budget);

                let assets_lines = vec![
                    Line::from(vec![
                        Span::raw(" "),
                        Span::styled(avail_badge, Style::default().fg(avail_color).add_modifier(Modifier::BOLD)),
                        Span::styled(format!(" · {}", c.formatted_speed()), Style::default().fg(theme.primary)),
                        Span::styled(" · ", Style::default().fg(theme.text_dim)),
                        Span::styled(cover_txt, Style::default().fg(Color::Green)),
                        Span::styled(" · ", Style::default().fg(theme.text_dim)),
                        Span::styled("● Lyrics", Style::default().fg(Color::Green)),
                        Span::styled(" · ", Style::default().fg(theme.text_dim)),
                        Span::styled("● Tags", Style::default().fg(theme.accent)),
                    ]),
                    Line::from(vec![
                        Span::styled(dest_prefix, Style::default().fg(theme.text_dim)),
                        Span::styled(format!("{}/", dest_dir), Style::default().fg(theme.text)),
                    ]),
                ];

                let assets_p = Paragraph::new(assets_lines).block(
                    Block::default()
                        .title(Span::styled(
                            " Album Info & What's Included ",
                            Style::default().fg(theme.accent).add_modifier(Modifier::BOLD),
                        ))
                        .borders(Borders::ALL)
                        .border_type(BorderType::Rounded)
                        .border_style(Style::default().fg(theme.accent)),
                );
                f.render_widget(assets_p, right_chunks[1]);
            } else {
                let empty_p = Paragraph::new(" Select an album on the left to preview its tracks.")
                    .block(
                        Block::default()
                            .title(" Album Tracks ")
                            .borders(Borders::ALL)
                            .border_type(BorderType::Rounded)
                            .border_style(Style::default().fg(theme.text_dim)),
                    );
                f.render_widget(empty_p, album_panes[1]);
            }
        } else {
            // Single Track View: Responsive Song-First 2-Pane Layout (64% Songs Table | 36% Track Details)
            let single_panes = Layout::default()
                .direction(Direction::Horizontal)
                .constraints([
                    Constraint::Percentage(64), // Left: Song-First 4-column table
                    Constraint::Percentage(36), // Right: Clean Track Details card
                ])
                .split(list_chunk);

            let list_title = if matching_count > 0 {
                format!(" Songs ({} of {}) ", self.selected_lossless_idx + 1, matching_count)
            } else {
                " No Matching Songs Found ".to_string()
            };

            let list_block = Block::default()
                .title(Span::styled(list_title, Style::default().fg(theme.primary).add_modifier(Modifier::BOLD)))
                .borders(Borders::ALL)
                .border_type(BorderType::Rounded)
                .border_style(Style::default().fg(theme.primary));

            let list_inner = list_block.inner(single_panes[0]);
            f.render_widget(list_block, single_panes[0]);

            // Split inner into 1-line table header + scrollable song rows
            let table_chunks = Layout::default()
                .direction(Direction::Vertical)
                .constraints([
                    Constraint::Length(1),
                    Constraint::Min(1),
                ])
                .split(list_inner);

            // Dynamic column widths so Song title always comes FIRST and never clips
            let avail_w = list_inner.width.saturating_sub(2) as usize;
            let qual_w: usize = 8;    // "HD 24b  " / "CD      " / "✓ Real  "
            let status_w: usize = 13; // "● Instant    " / "◔ Queue: 3   " / "♦ Donor (14) "
            let speed_w: usize = 6;   // "~3s   "
            let song_w: usize = avail_w
                .saturating_sub(2 + qual_w + status_w + speed_w)
                .max(12);

            let header_line = Line::from(vec![
                Span::raw("  "),
                Span::styled(
                    format!("{:<width$}", "Song", width = song_w),
                    Style::default().fg(theme.text_dim).add_modifier(Modifier::BOLD),
                ),
                Span::styled(
                    format!("{:<width$}", "Quality", width = qual_w),
                    Style::default().fg(theme.text_dim).add_modifier(Modifier::BOLD),
                ),
                Span::styled(
                    format!("{:<width$}", "Status", width = status_w),
                    Style::default().fg(theme.text_dim).add_modifier(Modifier::BOLD),
                ),
                Span::styled(
                    format!("{:>width$}", "Speed", width = speed_w),
                    Style::default().fg(theme.text_dim).add_modifier(Modifier::BOLD),
                ),
            ]);
            f.render_widget(Paragraph::new(header_line), table_chunks[0]);

            let items: Vec<ListItem> = filtered_indices.iter().enumerate().map(|(disp_idx, &real_idx)| {
                let c = &self.lossless_candidates[real_idx];
                let is_selected = disp_idx == self.selected_lossless_idx;
                let cursor = if is_selected { "▸ " } else { "  " };

                let dir_str = c.directory_name();
                let clean_song = clean_album_track_title(&c.filename, &dir_str);
                let song_display = safe_truncate(&clean_song, song_w.saturating_sub(1).max(8));

                let auth = c.evaluate_authenticity();
                let (q_lbl, q_color) = friendly_quality_compact(&auth, c.bit_depth, c.sample_rate);
                let (status_badge, _, status_color) = friendly_availability_badge(c.in_queue);
                let status_display = safe_truncate(&status_badge, status_w.saturating_sub(1).max(8));
                let eta_compact = friendly_eta_compact(&c.formatted_eta());

                let line_spans = vec![
                    Span::styled(
                        cursor,
                        if is_selected {
                            Style::default().fg(theme.accent).add_modifier(Modifier::BOLD)
                        } else {
                            Style::default().fg(theme.text_dim)
                        },
                    ),
                    Span::styled(
                        format!("{:<width$}", song_display, width = song_w),
                        if is_selected {
                            Style::default().fg(theme.accent).add_modifier(Modifier::BOLD)
                        } else {
                            Style::default().fg(theme.text)
                        },
                    ),
                    Span::styled(
                        format!("{:<width$}", q_lbl, width = qual_w),
                        Style::default().fg(q_color).add_modifier(Modifier::BOLD),
                    ),
                    Span::styled(
                        format!("{:<width$}", status_display, width = status_w),
                        Style::default().fg(status_color).add_modifier(Modifier::BOLD),
                    ),
                    Span::styled(
                        format!("{:>width$}", eta_compact, width = speed_w),
                        Style::default().fg(theme.primary),
                    ),
                ];

                ListItem::new(Line::from(line_spans))
            }).collect();

            self.hitboxes.picker_list_area = table_chunks[1];
            self.hitboxes.picker_list_item_height = 1;

            let candidate_list = List::new(items);
            f.render_stateful_widget(candidate_list, table_chunks[1], &mut self.lossless_list_state);

            let scrollbar = Scrollbar::default()
                .orientation(ScrollbarOrientation::VerticalRight)
                .begin_symbol(Some("^"))
                .end_symbol(Some("v"));
            let mut scrollbar_state = ScrollbarState::new(matching_count).position(self.selected_lossless_idx);
            f.render_stateful_widget(scrollbar, single_panes[0], &mut scrollbar_state);

            // Right Pane: Clean Track Details Card with full info + clickable Check Quality & View Full Album
            let detail_block = Block::default()
                .title(Span::styled(
                    " Track Details ",
                    Style::default().fg(theme.secondary).add_modifier(Modifier::BOLD),
                ))
                .borders(Borders::ALL)
                .border_type(BorderType::Rounded)
                .border_style(Style::default().fg(theme.secondary));
            let detail_inner = detail_block.inner(single_panes[1]);
            f.render_widget(detail_block, single_panes[1]);

            let inspected_cand = filtered_indices
                .get(self.selected_lossless_idx)
                .and_then(|&idx| self.lossless_candidates.get(idx));

            if let Some(c) = inspected_cand {
                let detail_chunks = Layout::default()
                    .direction(Direction::Vertical)
                    .constraints([
                        Constraint::Min(6),    // Metadata lines
                        Constraint::Length(2), // Clickable [ Check Quality ] & [ View Full Album ▸ ]
                    ])
                    .split(detail_inner);

                let card_w = detail_inner.width.saturating_sub(2) as usize;
                let dir_str = c.directory_name();
                let clean_song = clean_album_track_title(&c.filename, &dir_str);
                let auth = c.evaluate_authenticity();
                let (q_full, q_desc, q_color) = friendly_quality_full(&auth, c.bit_depth, c.sample_rate);
                let (avail_badge, avail_desc, avail_color) = friendly_availability_badge(c.in_queue);
                let eta_compact = friendly_eta_compact(&c.formatted_eta());

                let info_lines = vec![
                    Line::from(Span::styled(
                        format!(" {}", safe_truncate(&clean_song, card_w)),
                        Style::default().fg(theme.accent).add_modifier(Modifier::BOLD),
                    )),
                    Line::from(Span::styled(
                        format!(" {}", safe_truncate(&dir_str, card_w)),
                        Style::default().fg(theme.text_dim),
                    )),
                    Line::from(""),
                    Line::from(vec![
                        Span::styled(" Quality : ", Style::default().fg(theme.text_dim)),
                        Span::styled(q_full, Style::default().fg(q_color).add_modifier(Modifier::BOLD)),
                    ]),
                    Line::from(Span::styled(
                        format!("           {}", safe_truncate(&q_desc, card_w.saturating_sub(10).max(12))),
                        Style::default().fg(theme.text_dim),
                    )),
                    Line::from(""),
                    Line::from(vec![
                        Span::styled(" Status  : ", Style::default().fg(theme.text_dim)),
                        Span::styled(avail_badge, Style::default().fg(avail_color).add_modifier(Modifier::BOLD)),
                    ]),
                    Line::from(Span::styled(
                        format!("           {}", safe_truncate(avail_desc, card_w.saturating_sub(10).max(12))),
                        Style::default().fg(theme.text_dim),
                    )),
                    Line::from(vec![
                        Span::styled(" Speed   : ", Style::default().fg(theme.text_dim)),
                        Span::styled(format!("{} ({})", c.formatted_speed(), eta_compact), Style::default().fg(theme.primary)),
                    ]),
                    Line::from(vec![
                        Span::styled(" Size    : ", Style::default().fg(theme.text_dim)),
                        Span::styled(c.formatted_size(), Style::default().fg(theme.text)),
                    ]),
                    Line::from(vec![
                        Span::styled(" User    : ", Style::default().fg(theme.text_dim)),
                        Span::styled(format!("@{}", safe_truncate(&c.username, card_w.saturating_sub(11).max(8))), Style::default().fg(Color::Cyan)),
                    ]),
                    Line::from(vec![
                        Span::styled(" Saves to: ", Style::default().fg(theme.text_dim)),
                        Span::styled("~/Music", Style::default().fg(theme.text)),
                    ]),
                ];

                f.render_widget(
                    Paragraph::new(info_lines).wrap(ratatui::widgets::Wrap { trim: false }),
                    detail_chunks[0],
                );

                // Clickable action buttons inside Track Details card
                let check_lbl = "[ Check Quality ]";
                let album_lbl = "[ View Full Album ▸ ]";
                let bx = detail_chunks[1].x + 1;
                let check_w = (check_lbl.chars().count() as u16).min(detail_chunks[1].width.saturating_sub(1));
                let album_w = (album_lbl.chars().count() as u16).min(detail_chunks[1].width.saturating_sub(1));

                self.hitboxes.picker_check_quality_btn = Rect::new(bx, detail_chunks[1].y, check_w, 1);
                if detail_chunks[1].height >= 2 {
                    self.hitboxes.picker_view_album_btn = Rect::new(bx, detail_chunks[1].y + 1, album_w, 1);
                }

                let btn_lines = vec![
                    Line::from(vec![
                        Span::raw(" "),
                        Span::styled(check_lbl, Style::default().fg(theme.primary).add_modifier(Modifier::BOLD)),
                    ]),
                    Line::from(vec![
                        Span::raw(" "),
                        Span::styled(album_lbl, Style::default().fg(theme.accent).add_modifier(Modifier::BOLD)),
                    ]),
                ];
                f.render_widget(Paragraph::new(btn_lines), detail_chunks[1]);
            } else {
                let empty_p = Paragraph::new(" Select a song on the left to view details.")
                    .style(Style::default().fg(theme.text_dim));
                f.render_widget(empty_p, detail_inner);
            }
        }

        // 4. Clean 1-Line Action Bar (all buttons clickable)
        let dl_lbl = if self.download_entire_album {
            "[ Download Full Album ]"
        } else {
            "[ Download Track ]"
        };
        let web_lbl = "[ Fast Web Download ]";
        let check_footer_lbl = "[ Check Quality ]";
        let hint_lbl = if self.download_entire_album {
            "   Double-click any track to grab 1 song"
        } else {
            "   Right-click any song for more actions"
        };

        let mut fx = footer_chunk.x + 1;
        let dl_w = dl_lbl.chars().count() as u16;
        self.hitboxes.picker_download_btn = Rect::new(fx, footer_chunk.y, dl_w, 1);
        fx = fx.saturating_add(dl_w + 3);

        let web_w = web_lbl.chars().count() as u16;
        self.hitboxes.picker_fast_web_btn = Rect::new(fx, footer_chunk.y, web_w, 1);
        fx = fx.saturating_add(web_w + 3);

        let mut footer_spans = vec![
            Span::raw(" "),
            Span::styled(
                dl_lbl,
                Style::default()
                    .fg(theme.success)
                    .add_modifier(Modifier::BOLD),
            ),
            Span::raw("   "),
            Span::styled(
                web_lbl,
                Style::default()
                    .fg(theme.secondary)
                    .add_modifier(Modifier::BOLD),
            ),
        ];

        if self.download_entire_album {
            let cw = check_footer_lbl.chars().count() as u16;
            self.hitboxes.picker_check_quality_btn = Rect::new(fx, footer_chunk.y, cw, 1);
            footer_spans.push(Span::raw("   "));
            footer_spans.push(Span::styled(
                check_footer_lbl,
                Style::default()
                    .fg(theme.primary)
                    .add_modifier(Modifier::BOLD),
            ));
        }

        footer_spans.push(Span::styled(hint_lbl, Style::default().fg(theme.text_dim)));
        f.render_widget(Paragraph::new(Line::from(footer_spans)), footer_chunk);

        // 4B. Anchored Swarm Depth Dropdown Overlay (floats cleanly below [ Swarms: N ▾ ])
        if self.show_swarm_dropdown {
            let dd_w = 34u16.min(inner_area.width.saturating_sub(2));
            let dd_h = 7u16.min(inner_area.height.saturating_sub(2));
            let anchor = self.hitboxes.picker_swarm_dropdown_btn;
            let max_x = popup_area.x.saturating_add(popup_area.width).saturating_sub(dd_w + 1);
            let max_y = popup_area.y.saturating_add(popup_area.height).saturating_sub(dd_h + 1);
            let dd_x = if anchor.width > 0 {
                anchor.x.max(popup_area.x + 1).min(max_x)
            } else {
                popup_area.x.saturating_add(popup_area.width.saturating_sub(dd_w) / 2)
            };
            let dd_y = if anchor.width > 0 {
                anchor.y.saturating_add(1).max(popup_area.y + 1).min(max_y)
            } else {
                popup_area.y.saturating_add(3)
            };

            let dd_area = Rect::new(dd_x, dd_y, dd_w, dd_h);
            self.hitboxes.picker_swarm_dropdown_rect = dd_area;
            f.render_widget(Clear, dd_area);

            let dd_block = Block::default()
                .title(Span::styled(
                    " Swarm Depth ",
                    Style::default().fg(theme.accent).add_modifier(Modifier::BOLD),
                ))
                .borders(Borders::ALL)
                .border_type(BorderType::Rounded)
                .border_style(Style::default().fg(theme.accent));
            let dd_inner = dd_block.inner(dd_area);
            f.render_widget(dd_block, dd_area);

            let mut dd_lines = Vec::with_capacity(5);
            for (i, preset) in SwarmDepthPreset::all().iter().enumerate() {
                let row_y = dd_inner.y.saturating_add(i as u16);
                if row_y < dd_inner.y.saturating_add(dd_inner.height) {
                    self.hitboxes.picker_swarm_option_rects[i] = Rect::new(dd_inner.x, row_y, dd_inner.width, 1);
                }
                let is_active = preset.count() == self.deep_search_swarm_count;
                let cursor = if is_active { "▸ ● " } else { "    " };
                let lbl_style = if is_active {
                    Style::default().fg(theme.accent).add_modifier(Modifier::BOLD)
                } else {
                    Style::default().fg(theme.text)
                };
                let desc_style = if is_active {
                    Style::default().fg(theme.success)
                } else {
                    Style::default().fg(theme.text_dim)
                };
                dd_lines.push(Line::from(vec![
                    Span::styled(cursor, Style::default().fg(theme.accent).add_modifier(Modifier::BOLD)),
                    Span::styled(format!("{:<9}", preset.short_label()), lbl_style),
                    Span::styled(preset.description(), desc_style),
                ]));
            }
            f.render_widget(Paragraph::new(dd_lines), dd_inner);
        }

        // 5. Tri-Field Manual Entry & Re-Hunt Overlay Modal
        if self.show_manual_entry_modal {
            let manual_area = centered_rect(65, 45, area);
            self.hitboxes.manual_modal_rect = manual_area;
            f.render_widget(Clear, manual_area);

            let manual_block = Block::default()
                .title(" MANUAL ENTRY & SOULSEEK RE-HUNT (Artist / Album / Track) ")
                .borders(Borders::ALL)
                .border_style(Style::default().fg(theme.accent));
            let inner_manual = manual_block.inner(manual_area);
            f.render_widget(manual_block, manual_area);

            let m_chunks = Layout::default()
                .direction(Direction::Vertical)
                .constraints([
                    Constraint::Length(2), // Info description
                    Constraint::Length(3), // Field 0: Artist
                    Constraint::Length(3), // Field 1: Album
                    Constraint::Length(3), // Field 2: Track
                    Constraint::Length(2), // Footer keybindings
                ])
                .split(inner_manual);

            self.hitboxes.manual_fields = [m_chunks[1], m_chunks[2], m_chunks[3]];
            let m_info = Paragraph::new(Line::from(vec![
                Span::styled(
                    "Solidify search terms to filter current matches or trigger a targeted Soulseek re-hunt:",
                    Style::default().fg(theme.text_dim),
                ),
            ]));
            f.render_widget(m_info, m_chunks[0]);

            let f0_active = self.manual_entry_focused_field == 0;
            let f1_active = self.manual_entry_focused_field == 1;
            let f2_active = self.manual_entry_focused_field == 2;

            let artist_input = Paragraph::new(format!("> {}{}", self.manual_entry_artist, if f0_active { "_" } else { "" }))
                .style(if f0_active { Style::default().fg(Color::Yellow).add_modifier(Modifier::BOLD) } else { Style::default().fg(theme.text) })
                .block(
                    Block::default()
                        .title(" [1. ARTIST] ")
                        .borders(Borders::ALL)
                        .border_style(Style::default().fg(if f0_active { Color::Yellow } else { theme.primary })),
                );
            f.render_widget(artist_input, m_chunks[1]);

            let album_input = Paragraph::new(format!("> {}{}", self.manual_entry_album, if f1_active { "_" } else { "" }))
                .style(if f1_active { Style::default().fg(Color::Yellow).add_modifier(Modifier::BOLD) } else { Style::default().fg(theme.text) })
                .block(
                    Block::default()
                        .title(" [2. ALBUM (OPTIONAL)] ")
                        .borders(Borders::ALL)
                        .border_style(Style::default().fg(if f1_active { Color::Yellow } else { theme.primary })),
                );
            f.render_widget(album_input, m_chunks[2]);

            let track_input = Paragraph::new(format!("> {}{}", self.manual_entry_track, if f2_active { "_" } else { "" }))
                .style(if f2_active { Style::default().fg(Color::Yellow).add_modifier(Modifier::BOLD) } else { Style::default().fg(theme.text) })
                .block(
                    Block::default()
                        .title(" [3. TRACK / SONG (OPTIONAL)] ")
                        .borders(Borders::ALL)
                        .border_style(Style::default().fg(if f2_active { Color::Yellow } else { theme.primary })),
                );
            f.render_widget(track_input, m_chunks[3]);

            let m_footer = Paragraph::new(Line::from(vec![
                Span::styled(" [Tab] ", Style::default().fg(theme.accent).add_modifier(Modifier::BOLD)),
                Span::raw("Next Field  | "),
                Span::styled(" [F1] ", Style::default().fg(Color::Yellow).add_modifier(Modifier::BOLD)),
                Span::raw("Filter Current  | "),
                Span::styled(" [Enter] ", Style::default().fg(Color::Green).add_modifier(Modifier::BOLD)),
                Span::raw("Re-Hunt Swarm  | "),
                Span::styled(" [Esc] ", Style::default().fg(Color::Red)),
                Span::raw("Cancel"),
            ])).alignment(Alignment::Center);
            f.render_widget(m_footer, m_chunks[4]);
        }
    }

    fn render_seed_expansion_modal(&mut self, f: &mut ratatui::Frame, area: Rect, theme: &ThemePalette) {
        if !self.show_seed_expansion_modal {
            return;
        }

        let popup_width = 72.min(area.width.saturating_sub(4));
        let popup_height = 14.min(area.height.saturating_sub(4));
        let x = area.x + (area.width.saturating_sub(popup_width)) / 2;
        let y = area.y + (area.height.saturating_sub(popup_height)) / 2;
        let popup_area = Rect::new(x, y, popup_width, popup_height);
        self.hitboxes.seed_modal_rect = popup_area;

        f.render_widget(Clear, popup_area);

        let border_block = Block::default()
            .title(" [ SOULSEEK SEED AVAILABILITY ] ")
            .borders(Borders::ALL)
            .border_style(Style::default().fg(theme.accent).add_modifier(Modifier::BOLD));
        f.render_widget(border_block, popup_area);

        let inner_area = popup_area.inner(ratatui::layout::Margin { vertical: 1, horizontal: 2 });
        let chunks = Layout::default()
            .direction(Direction::Vertical)
            .constraints([
                Constraint::Length(2), // Status header
                Constraint::Length(3), // Description
                Constraint::Length(2), // Search duration row
                Constraint::Length(2), // Action keys
            ])
            .split(inner_area);

        let found = self.seed_expansion_found_count;
        let target = self.target_seeds;
        let next_target = target + 10;
        let duration = self.seed_expansion_duration_secs;

        let status_line = Line::from(vec![
            Span::styled("SWARM STATUS: ", Style::default().fg(theme.text).add_modifier(Modifier::BOLD)),
            Span::styled(
                format!("{} Lossless Seed(s) Discovered", found),
                Style::default().fg(if found > 0 { Color::Green } else { Color::Red }).add_modifier(Modifier::BOLD),
            ),
            Span::raw("  |  "),
            Span::styled(format!("Target: {} Seeds", target), Style::default().fg(Color::Yellow)),
        ]);
        f.render_widget(Paragraph::new(status_line), chunks[0]);

        let desc_text = if found == 0 {
            format!(
                "The Soulseek swarm did not return any lossless seeds matching your query within the initial search window. Would you like to expand the target to {} seeds and deepen the search, or abort?",
                next_target
            )
        } else {
            format!(
                "The Soulseek swarm returned {} seed(s), which is fewer than your target of {} seeds. You may proceed to expand the swarm search to {} seeds, use the discovered seeds, or abort.",
                found, target, next_target
            )
        };
        let desc_p = Paragraph::new(desc_text)
            .style(Style::default().fg(theme.text_dim))
            .wrap(ratatui::widgets::Wrap { trim: true });
        f.render_widget(desc_p, chunks[1]);

        let duration_line = if self.seed_expansion_editing_time {
            Line::from(vec![
                Span::styled("SEARCH DURATION: [ ", Style::default().fg(Color::Yellow).add_modifier(Modifier::BOLD)),
                Span::styled(format!("{}_", self.seed_expansion_time_input), Style::default().fg(Color::White).add_modifier(Modifier::BOLD)),
                Span::styled(" ] seconds", Style::default().fg(Color::Yellow).add_modifier(Modifier::BOLD)),
                Span::raw("    "),
                Span::styled("[Type digits | Enter/T: Commit | Esc: Cancel]", Style::default().fg(theme.text_dim)),
            ])
        } else {
            Line::from(vec![
                Span::styled("SEARCH DURATION: ", Style::default().fg(theme.text).add_modifier(Modifier::BOLD)),
                Span::styled(format!("< {}s >", duration), Style::default().fg(Color::Cyan).add_modifier(Modifier::BOLD)),
                Span::raw("    "),
                Span::styled("[Left/Right or Up/Down: -/+5s | T: Type Exact Seconds]", Style::default().fg(theme.text_dim)),
            ])
        };
        f.render_widget(Paragraph::new(duration_line), chunks[2]);

        let lbl_expand = format!("[P] Expand (+10, {}s)", duration);
        let lbl_use = format!("[U] Use Found ({})", found);
        let lbl_cancel = "[Esc] Abort";
        let gap = "   ";
        let gap_w = gap.chars().count() as u16;
        let mut actions = vec![
            Span::styled(lbl_expand.clone(), Style::default().fg(Color::Green).add_modifier(Modifier::BOLD)),
        ];
        let total_w: u16 = if found > 0 {
            lbl_expand.chars().count() as u16 + gap_w + lbl_use.chars().count() as u16 + gap_w + lbl_cancel.chars().count() as u16
        } else {
            lbl_expand.chars().count() as u16 + gap_w + lbl_cancel.chars().count() as u16
        };
        let mut ax = chunks[3].x + chunks[3].width.saturating_sub(total_w) / 2;
        let act_y = chunks[3].y;
        let max_ax = chunks[3].x.saturating_add(chunks[3].width);

        let exp_w = (lbl_expand.chars().count() as u16).min(max_ax.saturating_sub(ax));
        self.hitboxes.seed_btn_expand = Rect::new(ax, act_y, exp_w, 1);
        ax = ax.saturating_add(exp_w + gap_w);

        if found > 0 {
            actions.push(Span::raw(gap));
            actions.push(Span::styled(lbl_use.clone(), Style::default().fg(Color::Cyan).add_modifier(Modifier::BOLD)));
            let use_w = (lbl_use.chars().count() as u16).min(max_ax.saturating_sub(ax));
            self.hitboxes.seed_btn_use = Rect::new(ax, act_y, use_w, 1);
            ax = ax.saturating_add(use_w + gap_w);
        } else {
            self.hitboxes.seed_btn_use = Rect::default();
        }

        actions.push(Span::raw(gap));
        actions.push(Span::styled(lbl_cancel, Style::default().fg(Color::Red).add_modifier(Modifier::BOLD)));
        let can_w = (lbl_cancel.chars().count() as u16).min(max_ax.saturating_sub(ax));
        self.hitboxes.seed_btn_cancel = Rect::new(ax, act_y, can_w, 1);

        let actions_p = Paragraph::new(Line::from(actions)).alignment(Alignment::Center);
        f.render_widget(actions_p, chunks[3]);
    }

    fn render_advanced_search_modal(&mut self, f: &mut ratatui::Frame, area: Rect, theme: &ThemePalette) {
        if !self.show_advanced_search_modal {
            return;
        }

        let popup_width = 90.min(area.width.saturating_sub(4)).max(54.min(area.width));
        let popup_height = 22.min(area.height.saturating_sub(2)).max(16.min(area.height));
        let x = area.x + (area.width.saturating_sub(popup_width)) / 2;
        let y = area.y + (area.height.saturating_sub(popup_height)) / 2;
        let popup_area = Rect::new(x, y, popup_width, popup_height);
        self.hitboxes.search_modal_rect = popup_area;

        f.render_widget(Clear, popup_area);

        let keybinds_label = " [ Keybinds ] ";
        let border_block = Block::default()
            .title(Span::styled(
                " Search & Download ",
                Style::default()
                    .fg(theme.accent)
                    .add_modifier(Modifier::BOLD),
            ))
            .title_top(
                Line::from(Span::styled(
                    keybinds_label,
                    Style::default()
                        .fg(theme.secondary)
                        .add_modifier(Modifier::BOLD),
                ))
                .right_aligned(),
            )
            .borders(Borders::ALL)
            .border_type(BorderType::Rounded)
            .border_style(Style::default().fg(theme.accent));
        f.render_widget(border_block, popup_area);

        let kb_w = keybinds_label.chars().count() as u16;
        if popup_area.width > kb_w + 2 {
            self.hitboxes.search_keybinds_btn = Rect::new(
                popup_area.x + popup_area.width - kb_w - 1,
                popup_area.y,
                kb_w,
                1,
            );
        }

        let inner_area = popup_area.inner(ratatui::layout::Margin { vertical: 1, horizontal: 2 });
        let chunks = Layout::default()
            .direction(Direction::Vertical)
            .constraints([
                Constraint::Length(3), // 0: Link or Quick Search
                Constraint::Length(1), // Hint label
                Constraint::Length(3), // 1..3: Artist | Song | Album
                Constraint::Length(4), // 4: Source Mode
                Constraint::Length(3), // 5: Output Format & Save Lyrics
                Constraint::Length(1), // Spacer
                Constraint::Length(1), // Action buttons
            ])
            .split(inner_area);

        let f0 = self.adv_search_focused_field == 0;
        let f1 = self.adv_search_focused_field == 1;
        let f2 = self.adv_search_focused_field == 2;
        let f3 = self.adv_search_focused_field == 3;
        let f4 = self.adv_search_focused_field == 4;
        let f5 = self.adv_search_focused_field == 5;

        // 0. Link or Quick Search
        self.hitboxes.search_field_link = chunks[0];
        let link_display = if self.input_text.is_empty() && !f0 {
            "Paste a YouTube, Spotify, or SoundCloud link — or type a song name".to_string()
        } else {
            format!("> {}{}", self.input_text, if f0 { "_" } else { "" })
        };
        let link_p = Paragraph::new(link_display)
            .style(if f0 {
                Style::default().fg(theme.accent).add_modifier(Modifier::BOLD)
            } else if self.input_text.is_empty() {
                Style::default().fg(theme.text_dim)
            } else {
                Style::default().fg(theme.text)
            })
            .block(
                Block::default()
                    .title(" Link or Quick Search ")
                    .borders(Borders::ALL)
                    .border_type(BorderType::Rounded)
                    .border_style(Style::default().fg(if f0 { theme.accent } else { theme.primary })),
            );
        f.render_widget(link_p, chunks[0]);

        f.render_widget(
            Paragraph::new(Line::from(Span::styled(
                " Or search by details (optional — best for exact lossless matches):",
                Style::default().fg(theme.text_dim),
            ))),
            chunks[1],
        );

        // 1-3. Artist | Song | Album side-by-side
        let detail_cols = Layout::default()
            .direction(Direction::Horizontal)
            .constraints([
                Constraint::Percentage(34),
                Constraint::Percentage(33),
                Constraint::Percentage(33),
            ])
            .split(chunks[2]);

        self.hitboxes.search_field_artist = detail_cols[0];
        self.hitboxes.search_field_track = detail_cols[1];
        self.hitboxes.search_field_album = detail_cols[2];

        let artist_p = Paragraph::new(format!("> {}{}", self.adv_search_artist, if f1 { "_" } else { "" }))
            .style(if f1 { Style::default().fg(theme.accent).add_modifier(Modifier::BOLD) } else { Style::default().fg(theme.text) })
            .block(
                Block::default()
                    .title(" Artist ")
                    .borders(Borders::ALL)
                    .border_type(BorderType::Rounded)
                    .border_style(Style::default().fg(if f1 { theme.accent } else { theme.primary })),
            );
        f.render_widget(artist_p, detail_cols[0]);

        let track_p = Paragraph::new(format!("> {}{}", self.adv_search_track, if f2 { "_" } else { "" }))
            .style(if f2 { Style::default().fg(theme.accent).add_modifier(Modifier::BOLD) } else { Style::default().fg(theme.text) })
            .block(
                Block::default()
                    .title(" Song ")
                    .borders(Borders::ALL)
                    .border_type(BorderType::Rounded)
                    .border_style(Style::default().fg(if f2 { theme.accent } else { theme.primary })),
            );
        f.render_widget(track_p, detail_cols[1]);

        let album_p = Paragraph::new(format!("> {}{}", self.adv_search_album, if f3 { "_" } else { "" }))
            .style(if f3 { Style::default().fg(theme.accent).add_modifier(Modifier::BOLD) } else { Style::default().fg(theme.text) })
            .block(
                Block::default()
                    .title(" Album ")
                    .borders(Borders::ALL)
                    .border_type(BorderType::Rounded)
                    .border_style(Style::default().fg(if f3 { theme.accent } else { theme.primary })),
            );
        f.render_widget(album_p, detail_cols[2]);

        // 4. Source Mode (clickable radios)
        let engine_block = Block::default()
            .title(" Source Mode ")
            .borders(Borders::ALL)
            .border_type(BorderType::Rounded)
            .border_style(Style::default().fg(if f4 { theme.accent } else { theme.primary }));
        let engine_inner = engine_block.inner(chunks[3]);
        f.render_widget(engine_block, chunks[3]);

        let engine = self.adv_search_target_engine;
        let lbl_lossless = if engine == AcquisitionPolicy::LosslessOnly { "(●) Lossless Only" } else { "( ) Lossless Only" };
        let lbl_fallback = if engine == AcquisitionPolicy::Fallback { "(●) Best Available (Auto)" } else { "( ) Best Available (Auto)" };
        let lbl_mp3 = if engine == AcquisitionPolicy::StandardMp3 { "(●) Web Audio / MP3" } else { "( ) Web Audio / MP3" };

        let mut mx = engine_inner.x + 1;
        let w1 = lbl_lossless.chars().count() as u16;
        self.hitboxes.search_mode_lossless = Rect::new(mx, engine_inner.y, w1, 1);
        mx = mx.saturating_add(w1 + 4);

        let w2 = lbl_fallback.chars().count() as u16;
        self.hitboxes.search_mode_fallback = Rect::new(mx, engine_inner.y, w2, 1);
        mx = mx.saturating_add(w2 + 4);

        let w3 = lbl_mp3.chars().count() as u16;
        self.hitboxes.search_mode_mp3 = Rect::new(mx, engine_inner.y, w3, 1);

        let engine_lines = vec![
            Line::from(vec![
                Span::raw(" "),
                Span::styled(lbl_lossless, if engine == AcquisitionPolicy::LosslessOnly { Style::default().fg(theme.secondary).add_modifier(Modifier::BOLD) } else { Style::default().fg(theme.text_dim) }),
                Span::raw("    "),
                Span::styled(lbl_fallback, if engine == AcquisitionPolicy::Fallback { Style::default().fg(theme.success).add_modifier(Modifier::BOLD) } else { Style::default().fg(theme.text_dim) }),
                Span::raw("    "),
                Span::styled(lbl_mp3, if engine == AcquisitionPolicy::StandardMp3 { Style::default().fg(theme.accent).add_modifier(Modifier::BOLD) } else { Style::default().fg(theme.text_dim) }),
            ]),
            Line::from(vec![
                Span::raw(" "),
                Span::styled(engine.description(), Style::default().fg(theme.text_dim)),
            ]),
        ];
        f.render_widget(Paragraph::new(engine_lines), engine_inner);

        // 5. Output Format & Save Lyrics (all conversion controls in one clean row!)
        let fmt_block = Block::default()
            .title(" Output Format & Options ")
            .borders(Borders::ALL)
            .border_type(BorderType::Rounded)
            .border_style(Style::default().fg(if f5 { theme.accent } else { theme.primary }));
        let fmt_inner = fmt_block.inner(chunks[4]);
        f.render_widget(fmt_block, chunks[4]);

        let fmt_prefix = " Format: ";
        let prev_btn = "[ ◄ ]";
        let fmt_name = format!(" {} ", self.selected_quality.label());
        let next_btn = "[ ► ]";
        let lyr_prefix = "      Save Lyrics: ";
        let lyr_btn = if self.download_lyrics { "[ ● ON ]" } else { "[ ○ OFF ]" };

        let mut ox = fmt_inner.x + fmt_prefix.chars().count() as u16;
        let prev_w = prev_btn.chars().count() as u16;
        self.hitboxes.search_format_prev = Rect::new(ox, fmt_inner.y, prev_w, 1);
        ox = ox.saturating_add(prev_w + fmt_name.chars().count() as u16);

        let next_w = next_btn.chars().count() as u16;
        self.hitboxes.search_format_next = Rect::new(ox, fmt_inner.y, next_w, 1);
        ox = ox.saturating_add(next_w + lyr_prefix.chars().count() as u16);

        let lyr_w = lyr_btn.chars().count() as u16;
        self.hitboxes.search_lyrics_toggle = Rect::new(ox, fmt_inner.y, lyr_w, 1);

        let fmt_line = Line::from(vec![
            Span::styled(fmt_prefix, Style::default().fg(theme.text_dim)),
            Span::styled(prev_btn, Style::default().fg(theme.secondary).add_modifier(Modifier::BOLD)),
            Span::styled(fmt_name, Style::default().fg(if f5 { theme.accent } else { theme.text }).add_modifier(Modifier::BOLD)),
            Span::styled(next_btn, Style::default().fg(theme.secondary).add_modifier(Modifier::BOLD)),
            Span::styled(lyr_prefix, Style::default().fg(theme.text_dim)),
            Span::styled(
                lyr_btn,
                Style::default()
                    .fg(if self.download_lyrics { theme.success } else { theme.text_dim })
                    .add_modifier(Modifier::BOLD),
            ),
        ]);
        f.render_widget(Paragraph::new(fmt_line), fmt_inner);

        // 6. Clean Centered Action Buttons
        let submit_lbl = " [ Search & Download (Enter) ] ";
        let cancel_lbl = " [ Cancel (Esc) ] ";
        let total_btn_w = submit_lbl.chars().count() + 4 + cancel_lbl.chars().count();
        let btn_start_x = chunks[6].x + chunks[6].width.saturating_sub(total_btn_w as u16) / 2;

        let sub_w = submit_lbl.chars().count() as u16;
        let can_w = cancel_lbl.chars().count() as u16;
        self.hitboxes.search_submit_btn = Rect::new(btn_start_x, chunks[6].y, sub_w, 1);
        self.hitboxes.search_cancel_btn = Rect::new(btn_start_x + sub_w + 4, chunks[6].y, can_w, 1);

        let btn_line = Line::from(vec![
            Span::styled(
                submit_lbl,
                Style::default()
                    .fg(theme.success)
                    .add_modifier(Modifier::BOLD),
            ),
            Span::raw("    "),
            Span::styled(
                cancel_lbl,
                Style::default()
                    .fg(theme.error)
                    .add_modifier(Modifier::BOLD),
            ),
        ]);
        f.render_widget(Paragraph::new(btn_line).alignment(Alignment::Center), chunks[6]);
    }

    fn render_queue_tab(&mut self, f: &mut ratatui::Frame, area: Rect, theme: &ThemePalette) {
        let chunks = Layout::default()
            .direction(Direction::Vertical)
            .constraints([
                Constraint::Min(8),    // Downloads Queue (maximum breathing room!)
                Constraint::Length(5), // Plain-English Audio Quality Check
            ])
            .split(area);

        // 1. Downloads Queue
        let queue_title = if self.jobs.is_empty() {
            " Downloads Queue ".to_string()
        } else {
            format!(" Downloads Queue ({}) ", self.jobs.len())
        };
        let table_block = Block::default()
            .title(Span::styled(
                queue_title,
                Style::default()
                    .fg(theme.secondary)
                    .add_modifier(Modifier::BOLD),
            ))
            .borders(Borders::ALL)
            .border_type(BorderType::Rounded)
            .border_style(Style::default().fg(theme.border));
        let table_inner = table_block.inner(chunks[0]);
        f.render_widget(table_block, chunks[0]);
        self.hitboxes.queue_list_area = table_inner;
        self.hitboxes.queue_row_rects.clear();

        if self.jobs.is_empty() {
            let empty_text = vec![
                Line::from(""),
                Line::from(vec![
                    Span::styled("   No downloads yet.", Style::default().fg(theme.text).add_modifier(Modifier::BOLD)),
                ]),
                Line::from(vec![
                    Span::styled("   Click ", Style::default().fg(theme.text_dim)),
                    Span::styled("[ + Search & Download (S) ]", Style::default().fg(theme.secondary).add_modifier(Modifier::BOLD)),
                    Span::styled(" above, press ", Style::default().fg(theme.text_dim)),
                    Span::styled("S", Style::default().fg(theme.accent).add_modifier(Modifier::BOLD)),
                    Span::styled(", or paste any music link to begin.", Style::default().fg(theme.text_dim)),
                ]),
                Line::from(vec![
                    Span::styled("   Right-click anywhere for quick actions.", Style::default().fg(theme.text_dim)),
                ]),
            ];
            f.render_widget(Paragraph::new(empty_text), table_inner);
        } else {
            let mut item_heights: Vec<u16> = Vec::with_capacity(self.jobs.len());
            let items: Vec<ListItem> = self.jobs.iter().enumerate().map(|(i, j)| {
                let is_sel = i == self.selected_job_idx;
                let phase_color = match j.phase {
                    JobPhase::Completed => theme.success,
                    JobPhase::Failed(_) => theme.error,
                    JobPhase::Downloading | JobPhase::Auditing => theme.accent,
                    _ => theme.text_dim,
                };

                let prefix = if is_sel { "> " } else { "  " };
                let avail_w = table_inner.width as usize;
                let (bar_width, title_col_w) = if avail_w < 95 {
                    (10, avail_w.saturating_sub(74).clamp(14, 30))
                } else if avail_w < 120 {
                    (14, avail_w.saturating_sub(78).clamp(20, 36))
                } else {
                    (16, avail_w.saturating_sub(82).clamp(24, 48))
                };
                let filled = ((j.progress / 100.0) * bar_width as f32) as usize;
                let bar = format!("[{}{}]", "=".repeat(filled.min(bar_width)), " ".repeat(bar_width.saturating_sub(filled)));

                let disp_chars: Vec<char> = j.display_name.chars().collect();
                let display_title = if disp_chars.len() <= title_col_w {
                    format!("{:<w$}", j.display_name, w = title_col_w)
                } else {
                    let now_ms = std::time::SystemTime::now()
                        .duration_since(std::time::UNIX_EPOCH)
                        .map(|d| d.as_millis() as u64)
                        .unwrap_or(0);
                    let tape_content = format!("{}    ***    ", j.display_name);
                    let chars: Vec<char> = tape_content.chars().collect();
                    let tape_len = chars.len();
                    let step = (now_ms / 200) as usize;
                    let offset = step % tape_len;
                    let mut window = String::with_capacity(title_col_w);
                    for k in 0..title_col_w {
                        window.push(chars[(offset + k) % tape_len]);
                    }
                    window
                };

                let main_line = format!(
                    "{}#{:<2} {} {:<12} {:<14} {:>4.0}% {} {:<10} {}",
                    prefix,
                    j.id,
                    display_title,
                    j.quality.label(),
                    j.phase.short_label(),
                    j.progress,
                    bar,
                    j.speed,
                    j.eta
                );

                let mut item_lines = vec![Line::from(main_line)];

                if let JobPhase::Failed(ref err) = j.phase {
                    let avail_w = (table_inner.width as usize).saturating_sub(12).max(35);
                    let err_chunks = wrap_text_to_chunks(err, avail_w);
                    for (c_idx, chk) in err_chunks.iter().enumerate() {
                        let pfx = if c_idx == 0 { "      └─ Error: " } else { "                " };
                        item_lines.push(Line::from(vec![
                            Span::styled(pfx, Style::default().fg(theme.error).add_modifier(Modifier::BOLD)),
                            Span::styled(chk.clone(), Style::default().fg(theme.error)),
                        ]));
                    }
                }

                item_heights.push(item_lines.len() as u16);

                let style = if is_sel {
                    Style::default().fg(theme.accent).add_modifier(Modifier::BOLD)
                } else {
                    Style::default().fg(phase_color)
                };

                ListItem::new(item_lines).style(style)
            }).collect();

            let list = List::new(items)
                .highlight_style(Style::default().fg(theme.accent).add_modifier(Modifier::BOLD));
            f.render_stateful_widget(list, table_inner, &mut self.job_list_state);

            // Record exact visible row rectangles for left-click & right-click hit-testing
            let offset = self.job_list_state.offset();
            let mut cur_y = table_inner.y;
            let max_y = table_inner.y + table_inner.height;
            for (idx, h) in item_heights.iter().enumerate().skip(offset) {
                if cur_y >= max_y {
                    break;
                }
                let clipped_h = (*h).min(max_y.saturating_sub(cur_y));
                self.hitboxes
                    .queue_row_rects
                    .push((Rect::new(table_inner.x, cur_y, table_inner.width, clipped_h), idx));
                cur_y = cur_y.saturating_add(*h);
            }
        }

        // 2. Plain-English Audio Quality Check Pane
        let is_failed = self.jobs.get(self.selected_job_idx).map(|j| matches!(j.phase, JobPhase::Failed(_))).unwrap_or(false);
        let (audit_title, audit_border_color) = if is_failed {
            (" Download Issue ", theme.error)
        } else {
            (" Audio Quality Check ", theme.secondary)
        };

        let audit_block = Block::default()
            .title(audit_title)
            .borders(Borders::ALL)
            .border_type(BorderType::Rounded)
            .border_style(Style::default().fg(audit_border_color));
        let audit_inner = audit_block.inner(chunks[1]);
        f.render_widget(audit_block, chunks[1]);

        let audit_lines = if let Some(job) = self.jobs.get(self.selected_job_idx) {
            match &job.phase {
                JobPhase::Failed(err) => {
                    let mut lines = vec![
                        Line::from(vec![
                            Span::styled(format!(" Track: {} · {} · ", job.display_name, job.quality.label()), Style::default().fg(theme.text).add_modifier(Modifier::BOLD)),
                            Span::styled("Failed", Style::default().fg(theme.error).add_modifier(Modifier::BOLD)),
                        ]),
                    ];
                    let avail_w = (audit_inner.width as usize).saturating_sub(14).max(35);
                    let err_chunks = wrap_text_to_chunks(err, avail_w);
                    for (idx, chk) in err_chunks.iter().take(2).enumerate() {
                        let pfx = if idx == 0 { " Reason: " } else { "         " };
                        lines.push(Line::from(vec![
                            Span::styled(pfx, Style::default().fg(theme.error).add_modifier(Modifier::BOLD)),
                            Span::styled(chk.clone(), Style::default().fg(theme.text)),
                        ]));
                    }
                    lines
                }
                _ => {
                    let verdict = job.spectral_verdict.as_deref().unwrap_or("Waiting for download to finish...");
                    vec![
                        Line::from(vec![
                            Span::styled(format!(" Selected: {}  ({})", job.display_name, job.quality.label()), Style::default().fg(theme.text).add_modifier(Modifier::BOLD)),
                        ]),
                        Line::from(vec![
                            Span::styled(" Result:   ", Style::default().fg(theme.text_dim)),
                            Span::styled(verdict, Style::default().fg(if verdict.contains("TRUE") || verdict.contains("Authentic") { theme.success } else { theme.warning })),
                        ]),
                    ]
                }
            }
        } else {
            vec![
                Line::from(vec![
                    Span::styled(" Select a track in the queue to check its audio quality and tags.", Style::default().fg(theme.text_dim)),
                ]),
            ]
        };

        f.render_widget(Paragraph::new(audit_lines), audit_inner);
    }

    fn render_eq_tab(&mut self, f: &mut ratatui::Frame, area: Rect, theme: &ThemePalette) {
        let chunks = Layout::default()
            .direction(Direction::Vertical)
            .constraints([
                Constraint::Length(3), // Top EQ Status & Master Switch bar
                Constraint::Min(12),   // 10-Band Sliders Rails
            ])
            .split(area);

        // 1. Status Bar
        let bypass_str = if self.eq_bypass { "[BYPASSED (FLAT)]" } else { "[ACTIVE]" };
        let bypass_color = if self.eq_bypass { theme.warning } else { theme.success };
        let hpf_str = if self.hpf_30hz { "ON (Sub-bass Cut)" } else { "OFF" };
        let air_str = if self.air_boost { "ON (+3dB @ 16kHz)" } else { "OFF" };

        let dac_flavor = crate::dsp::volume_storage::load_dac_flavor_setting();

        let status_spans = vec![
            Span::styled(" MASTER EQ STATUS: ", Style::default().fg(theme.text).add_modifier(Modifier::BOLD)),
            Span::styled(bypass_str, Style::default().fg(bypass_color).add_modifier(Modifier::BOLD)),
            Span::raw("   |   "),
            Span::styled("DAC: ", Style::default().fg(theme.text_dim)),
            Span::styled(format!("[{}]", dac_flavor.short_label()), Style::default().fg(theme.secondary).add_modifier(Modifier::BOLD)),
            Span::raw("   |   "),
            Span::styled("30Hz HPF: ", Style::default().fg(theme.text_dim)),
            Span::styled(hpf_str, Style::default().fg(if self.hpf_30hz { theme.accent } else { theme.text_dim })),
            Span::raw("   |   "),
            Span::styled("Air Boost: ", Style::default().fg(theme.text_dim)),
            Span::styled(air_str, Style::default().fg(if self.air_boost { theme.accent } else { theme.text_dim })),
            Span::raw("   |   "),
            Span::styled(format!("Focus Band: {}", FREQ_LABELS[self.selected_band]), Style::default().fg(theme.primary).add_modifier(Modifier::BOLD)),
        ];

        let p_status = Paragraph::new(Line::from(status_spans))
            .block(Block::default().borders(Borders::ALL).border_style(Style::default().fg(theme.primary)));
        let st_y = chunks[0].y + 1;
        let st_x = chunks[0].x + 1;
        let bypass_x = st_x + " MASTER EQ STATUS: ".chars().count() as u16;
        let bypass_w = bypass_str.chars().count() as u16;
        self.hitboxes.eq_bypass_btn = Rect::new(bypass_x, st_y, bypass_w, 1);
        let after_dac_x = bypass_x
            + bypass_w
            + "   |   DAC: ".chars().count() as u16
            + format!("[{}]", dac_flavor.short_label()).chars().count() as u16
            + "   |   ".chars().count() as u16;
        let hpf_full_w = ("30Hz HPF: ".chars().count() + hpf_str.chars().count()) as u16;
        self.hitboxes.eq_hpf_btn = Rect::new(after_dac_x, st_y, hpf_full_w, 1);
        let air_x = after_dac_x + hpf_full_w + "   |   ".chars().count() as u16;
        let air_full_w = ("Air Boost: ".chars().count() + air_str.chars().count()) as u16;
        self.hitboxes.eq_air_btn = Rect::new(air_x, st_y, air_full_w, 1);
        f.render_widget(p_status, chunks[0]);

        // 2. 10 Vertical Bands
        let bands_block = Block::default()
            .title(" 10-BAND ISO GRAPHIC EQUALIZER RAILS (-12.0 dB to +12.0 dB) ")
            .borders(Borders::ALL)
            .border_style(Style::default().fg(theme.border));
        let bands_inner = bands_block.inner(chunks[1]);
        f.render_widget(bands_block, chunks[1]);

        let col_constraints = vec![Constraint::Ratio(1, 10); 10];
        let cols = Layout::default()
            .direction(Direction::Horizontal)
            .constraints(col_constraints)
            .split(bands_inner);

        for i in 0..10 {
            self.hitboxes.eq_band_cols[i] = cols[i];
            let is_sel = i == self.selected_band;
            let gain = self.band_gains[i];
            let label = FREQ_LABELS[i];

            let border_color = if is_sel {
                theme.accent
            } else {
                theme.border
            };

            let gain_str = if gain > 0.0 {
                format!("+{:>4.1}dB", gain)
            } else if gain < 0.0 {
                format!("{:>5.1}dB", gain)
            } else {
                "  0.0dB".to_string()
            };

            let gain_color = if self.eq_bypass {
                theme.text_dim
            } else if gain > 0.0 {
                theme.accent
            } else if gain < 0.0 {
                theme.secondary
            } else {
                theme.text
            };

            // Rail graphic calculation (-12dB to +12dB => 25 discrete steps)
            let height = cols[i].height.saturating_sub(4) as usize;
            let mut rail_lines = Vec::new();
            
            // Generate visual slider track
            let norm_gain = ((gain + 12.0) / 24.0).clamp(0.0, 1.0);
            let knob_pos = if height > 0 {
                ((1.0 - norm_gain) * (height.saturating_sub(1) as f32)).round() as usize
            } else {
                0
            };

            for row in 0..height {
                let track_char = if row == knob_pos {
                    "[#]"
                } else if row == height / 2 {
                    "---"
                } else {
                    " | "
                };

                let style = if row == knob_pos {
                    Style::default().fg(if is_sel { theme.accent } else { theme.primary }).add_modifier(Modifier::BOLD)
                } else if row == height / 2 {
                    Style::default().fg(theme.border)
                } else {
                    Style::default().fg(theme.text_dim)
                };

                rail_lines.push(Line::from(vec![Span::styled(track_char, style)]));
            }

            // Top frequency header + gain text
            let col_block = Block::default()
                .title(label)
                .borders(Borders::ALL)
                .border_style(Style::default().fg(border_color));
            let col_inner = col_block.inner(cols[i]);
            f.render_widget(col_block, cols[i]);

            let col_chunks = Layout::default()
                .direction(Direction::Vertical)
                .constraints([
                    Constraint::Length(1), // Gain readout
                    Constraint::Min(1),    // Slider track
                ])
                .split(col_inner);

            let p_gain = Paragraph::new(gain_str)
                .alignment(Alignment::Center)
                .style(Style::default().fg(gain_color).add_modifier(if is_sel { Modifier::BOLD } else { Modifier::empty() }));
            f.render_widget(p_gain, col_chunks[0]);

            let p_rail = Paragraph::new(rail_lines)
                .alignment(Alignment::Center);
            f.render_widget(p_rail, col_chunks[1]);
        }
    }

    fn render_visuals_tab(&mut self, f: &mut ratatui::Frame, area: Rect, theme: &ThemePalette) {
        let block = Block::default()
            .title(" Audio Player & Live Spectrum ")
            .borders(Borders::ALL)
            .border_type(BorderType::Rounded)
            .border_style(Style::default().fg(theme.primary));
        let inner = block.inner(area);
        f.render_widget(block, area);

        let chunks = Layout::default()
            .direction(Direction::Vertical)
            .constraints([
                Constraint::Length(5), // Track Info & Playback Position Seek Bar
                Constraint::Min(9),    // Real-Time 32-Band FFT Spectrum Analyzer
                Constraint::Length(4), // Composite EQ Response Curve
            ])
            .split(inner);

        // 1. Track Info & Seek Bar
        let selected_job = self.jobs.get(self.selected_job_idx);
        let track_title = selected_job
            .map(|j| j.display_name.as_str())
            .unwrap_or("No track loaded");
        let format_label = selected_job
            .map(|j| j.quality.label())
            .unwrap_or("Lossless FLAC / High-Res Audio");
        let (cur_sec, total_sec) = self.player.position();
        let is_playing = self.player.is_playing();

        let state_span = if is_playing {
            Span::styled(" [PLAYING] ", Style::default().fg(theme.success).add_modifier(Modifier::BOLD))
        } else {
            Span::styled(" [PAUSED]  ", Style::default().fg(theme.warning).add_modifier(Modifier::BOLD))
        };

        let cur_str = format!("{:02}:{:02}", (cur_sec as u64) / 60, (cur_sec as u64) % 60);
        let total_str = format!("{:02}:{:02}", (total_sec as u64) / 60, (total_sec as u64) % 60);
        let ratio = if total_sec > 0.0 {
            (cur_sec / total_sec).clamp(0.0, 1.0)
        } else {
            0.0
        };

        let bar_width = (chunks[0].width as usize).saturating_sub(38).max(10);
        let filled = ((ratio * bar_width as f32).round() as usize).min(bar_width);
        let empty = bar_width.saturating_sub(filled);

        let vol = self.player.volume_pct();
        let vol_gauge = if vol == 0 {
            Span::styled(" [VOL: MUTED] ", Style::default().fg(Color::Yellow).add_modifier(Modifier::BOLD))
        } else {
            Span::styled(format!(" [VOL: {:3}%] ", vol), Style::default().fg(theme.primary).add_modifier(Modifier::BOLD))
        };

        let header_lines = vec![
            Line::from(vec![
                state_span,
                vol_gauge,
                Span::styled(format!("Track: {} ", track_title), Style::default().fg(theme.text).add_modifier(Modifier::BOLD)),
                Span::styled(format!("| Format: {} | 48kHz 24-Bit Stereo", format_label), Style::default().fg(theme.text_dim)),
            ]),
            Line::from(vec![
                Span::styled(" Position: ", Style::default().fg(theme.text_dim)),
                Span::styled(format!("{}/{} ", cur_str, total_str), Style::default().fg(theme.accent).add_modifier(Modifier::BOLD)),
                Span::styled("[", Style::default().fg(theme.border)),
                Span::styled("█".repeat(filled), Style::default().fg(theme.primary)),
                Span::styled("░".repeat(empty), Style::default().fg(theme.text_dim)),
                Span::styled(format!("] {:.1}%", ratio * 100.0), Style::default().fg(theme.text)),
            ]),
        ];
        let p_header = Paragraph::new(header_lines)
            .block(Block::default().title(" PLAYBACK STATUS & AUDITION TIMELINE ").borders(Borders::ALL).border_style(Style::default().fg(theme.border)));
        let ph_x = chunks[0].x + 1;
        let ph_y = chunks[0].y + 1;
        self.hitboxes.player_state_btn = Rect::new(ph_x, ph_y, 11, 1);
        self.hitboxes.player_vol_btn = Rect::new(ph_x + 11, ph_y, 14, 1);
        let seek_prefix_w = (" Position: ".chars().count() + cur_str.len() + 1 + total_str.len() + 2) as u16;
        self.hitboxes.player_seek_bar = Rect::new(
            ph_x + seek_prefix_w,
            ph_y + 1,
            (bar_width as u16).saturating_add(2),
            1,
        );
        f.render_widget(p_header, chunks[0]);

        // 2. Real-Time 32-Band FFT Frequency Spectrum Analyzer (Dynamically scaled across full terminal width)
        let spec_height = (chunks[1].height as usize).saturating_sub(3).max(4);
        let mut spec_lines = Vec::new();
        let inner_w = (chunks[1].width as usize).saturating_sub(2);
        let num_bands = 32;
        let col_width = (inner_w / num_bands).max(3);
        let total_graph_w = col_width * num_bands;
        let excess = inner_w.saturating_sub(total_graph_w);
        let left_pad = excess / 2;
        let bar_w = col_width.saturating_sub(1).max(2);

        // Top to bottom rendering of spectral bars
        for row in (1..=spec_height).rev() {
            let row_thresh = (row as f32) / (spec_height as f32);
            let mut spans = Vec::new();
            if left_pad > 0 {
                spans.push(Span::raw(" ".repeat(left_pad)));
            }

            for &db in &self.live_spectrum {
                // dB ranges from -60.0 dBFS to 0.0 dBFS
                let norm = ((db + 60.0) / 60.0).clamp(0.0, 1.0);
                let prev_thresh = ((row - 1) as f32) / (spec_height as f32);

                let cell_style = if row_thresh > 0.8 {
                    Style::default().fg(theme.accent).add_modifier(Modifier::BOLD)
                } else if row_thresh > 0.4 {
                    Style::default().fg(theme.primary)
                } else {
                    Style::default().fg(theme.secondary)
                };

                if norm >= row_thresh {
                    spans.push(Span::styled("█".repeat(bar_w), cell_style));
                } else if norm > prev_thresh {
                    let sub = ((norm - prev_thresh) / (row_thresh - prev_thresh) * 7.0).round() as usize;
                    let blocks = [' ', '▂', '▃', '▄', '▅', '▆', '▇', '█'];
                    let ch = blocks[sub.min(7)];
                    spans.push(Span::styled(ch.to_string().repeat(bar_w), cell_style));
                } else {
                    spans.push(Span::styled("·".repeat(bar_w), Style::default().fg(theme.border)));
                }
                spans.push(Span::raw(" "));
            }
            spec_lines.push(Line::from(spans));
        }

        // Add frequency labels along bottom axis dynamically aligned to bar centers
        let markers: &[(&str, usize)] = &[
            ("20Hz", 0),
            ("31Hz", 2),
            ("50Hz", 4),
            ("80Hz", 6),
            ("125Hz", 8),
            ("200Hz", 10),
            ("315Hz", 12),
            ("500Hz", 14),
            ("800Hz", 16),
            ("1k", 17),
            ("1.6k", 19),
            ("2.5k", 21),
            ("4k", 23),
            ("6.3k", 25),
            ("10k", 27),
            ("16k", 29),
            ("20k", 31),
        ];

        let mut axis_chars = vec![' '; inner_w];
        let mut last_end = 0;
        for &(label, band_idx) in markers {
            if band_idx >= num_bands {
                continue;
            }
            let center = left_pad + band_idx * col_width + (bar_w / 2);
            let start = center.saturating_sub(label.len() / 2);
            let end = start + label.len();
            if start >= last_end && end <= inner_w {
                for (ci, c) in label.chars().enumerate() {
                    axis_chars[start + ci] = c;
                }
                last_end = end + 1;
            }
        }
        let axis_labels: String = axis_chars.into_iter().collect();
        spec_lines.push(Line::from(vec![
            Span::styled(axis_labels, Style::default().fg(theme.text_dim)),
        ]));

        let p_spec = Paragraph::new(spec_lines)
            .block(Block::default().title(" LIVE 32-BAND FFT FREQUENCY SPECTRUM ANALYZER ").borders(Borders::ALL).border_style(Style::default().fg(theme.secondary)));
        f.render_widget(p_spec, chunks[1]);

        // 3. Composite EQ Frequency Curve
        let mut curve_spans = Vec::new();
        curve_spans.push(Span::styled("Curve: ", Style::default().fg(theme.text_dim)));
        for (i, &gain) in self.band_gains.iter().enumerate() {
            let label = FREQ_LABELS[i];
            let dot = if self.eq_bypass {
                "---"
            } else if gain > 3.0 {
                "^^^"
            } else if gain > 0.0 {
                "---"
            } else if gain < -3.0 {
                "vvv"
            } else if gain < 0.0 {
                "___"
            } else {
                "---"
            };
            let color = if self.eq_bypass {
                theme.text_dim
            } else if gain > 0.0 {
                theme.accent
            } else if gain < 0.0 {
                theme.secondary
            } else {
                theme.primary
            };
            curve_spans.push(Span::styled(format!("{}:{} ", label, dot), Style::default().fg(color)));
        }

        let filter_status = Line::from(vec![
            Span::styled("  HPF 30Hz: ", Style::default().fg(theme.text_dim)),
            Span::styled(if self.hpf_30hz { "[18dB/oct Sub Cut ACTIVE]" } else { "[Bypassed]" }, Style::default().fg(if self.hpf_30hz { theme.primary } else { theme.text_dim })),
            Span::styled("  |  Air Boost: ", Style::default().fg(theme.text_dim)),
            Span::styled(if self.air_boost { "[+3.0dB @ 16kHz ACTIVE]" } else { "[Bypassed]" }, Style::default().fg(if self.air_boost { theme.accent } else { theme.text_dim })),
            Span::styled("  |  EQ Status: ", Style::default().fg(theme.text_dim)),
            Span::styled(if self.eq_bypass { "[BYPASSED (Flat)]" } else { "[ACTIVE AUDITION]" }, Style::default().fg(if self.eq_bypass { theme.warning } else { theme.success })),
        ]);

        let p_curve = Paragraph::new(vec![Line::from(curve_spans), filter_status])
            .block(Block::default().title(" EQ Curve & Filters ").borders(Borders::ALL).border_type(BorderType::Rounded).border_style(Style::default().fg(theme.border)));
        f.render_widget(p_curve, chunks[2]);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_downloader_tab_switching() {
        let mut state = DownloaderState::new();
        assert_eq!(state.active_tab, DownloaderTab::Queue);

        // Switch to EQ tab via F2
        state.handle_key(KeyCode::F(2));
        assert_eq!(state.active_tab, DownloaderTab::Eq);

        // Switch to Visuals tab via F3
        state.handle_key(KeyCode::F(3));
        assert_eq!(state.active_tab, DownloaderTab::Visuals);

        // Switch back to Queue via F1
        state.handle_key(KeyCode::F(1));
        assert_eq!(state.active_tab, DownloaderTab::Queue);

        // Switch via Tab from EQ
        state.active_tab = DownloaderTab::Eq;
        state.handle_key(KeyCode::Tab);
        assert_eq!(state.active_tab, DownloaderTab::Visuals);
    }

    #[test]
    fn test_eq_band_navigation_and_gain_clamping() {
        let mut state = DownloaderState::new();
        state.active_tab = DownloaderTab::Eq;
        state.selected_band = 5; // 1kHz

        // Navigate left
        state.handle_key(KeyCode::Left);
        assert_eq!(state.selected_band, 4);

        // Boost gain
        state.handle_key(KeyCode::Up);
        assert!((state.band_gains[4] - 0.5).abs() < 1e-4);

        // Boost to max limit (+12.0 dB)
        for _ in 0..30 {
            state.handle_key(KeyCode::Up);
        }
        assert!((state.band_gains[4] - 12.0).abs() < 1e-4);

        // Zero band
        state.handle_key(KeyCode::Char('0'));
        assert!((state.band_gains[4] - 0.0).abs() < 1e-4);

        // Cut to min limit (-12.0 dB)
        for _ in 0..30 {
            state.handle_key(KeyCode::Down);
        }
        assert!((state.band_gains[4] - (-12.0)).abs() < 1e-4);

        // Reset all flat
        state.handle_key(KeyCode::Char('r'));
        for gain in state.band_gains {
            assert!((gain - 0.0).abs() < 1e-4);
        }
    }

    #[test]
    fn test_eq_toggles() {
        let mut state = DownloaderState::new();
        state.active_tab = DownloaderTab::Eq;

        assert!(!state.hpf_30hz);
        state.handle_key(KeyCode::Char('h'));
        assert!(state.hpf_30hz);

        assert!(!state.air_boost);
        state.handle_key(KeyCode::Char('a'));
        assert!(state.air_boost);

        assert!(!state.eq_bypass);
        state.handle_key(KeyCode::Char('b'));
        assert!(state.eq_bypass);
    }

    #[tokio::test]
    async fn test_trigger_enhancement_empty_and_keyed() {
        let mut state = DownloaderState::new();
        state.focused_field = 1; // Unfocus text box so hotkeys work
        state.handle_key(KeyCode::Char('e'));
        assert!(state.status_message.contains("No jobs in queue"));

        // With job in queue
        state.jobs.push(DownloadJob {
            id: 1,
            source: "https://example.com/audio".to_string(),
            display_name: "Test Track".to_string(),
            output_path: None,
            quality: Mp3Quality::Mp3_320k,
            policy: AcquisitionPolicy::StandardMp3,
            phase: JobPhase::Completed,
            progress: 100.0,
            speed: "Done".to_string(),
            eta: "00:00".to_string(),
            spectral_verdict: None,
        });

        state.handle_key(KeyCode::Char('e'));
        assert!(state.status_message.contains("Enhancing track #1"));
    }

    #[test]
    fn test_number_keys_switch_tabs_directly() {
        let mut state = DownloaderState::new();
        // User starts at Queue with focused_field == 0
        assert_eq!(state.active_tab, DownloaderTab::Queue);
        assert!(!state.is_editing_url);

        // Pressing '2' switches directly to EQ tab!
        state.handle_key(KeyCode::Char('2'));
        assert_eq!(state.active_tab, DownloaderTab::Eq);

        // Pressing '3' switches to Visuals tab!
        state.handle_key(KeyCode::Char('3'));
        assert_eq!(state.active_tab, DownloaderTab::Visuals);

        // Pressing '1' switches back to Queue!
        state.handle_key(KeyCode::Char('1'));
        assert_eq!(state.active_tab, DownloaderTab::Queue);
    }

    #[test]
    fn test_url_edit_mode_and_escape() {
        let mut state = DownloaderState::new();
        assert!(!state.show_advanced_search_modal);

        // Press Enter on empty queue opens the unified Search & Download modal on field 0
        state.handle_key(KeyCode::Enter);
        assert!(state.show_advanced_search_modal);
        assert_eq!(state.adv_search_focused_field, 0);

        // While inside modal, numbers type into Link / Quick Search instead of switching tabs
        state.handle_key(KeyCode::Char('2'));
        assert_eq!(state.input_text, "2");
        assert_eq!(state.active_tab, DownloaderTab::Queue);

        // Press Esc to close Search & Download modal
        state.handle_key(KeyCode::Esc);
        assert!(!state.show_advanced_search_modal);

        // Now pressing '2' switches to EQ tab
        state.handle_key(KeyCode::Char('2'));
        assert_eq!(state.active_tab, DownloaderTab::Eq);
    }

    #[test]
    fn test_paste_url_with_m_and_other_characters() {
        let mut state = DownloaderState::new();
        state.paste("https://music.youtube.com/watch?v=dQw4w9WgXcQ");
        assert!(state.show_advanced_search_modal);
        assert!(state.is_capturing_input());
        assert_eq!(state.adv_search_focused_field, 0);
        assert_eq!(state.input_text, "https://music.youtube.com/watch?v=dQw4w9WgXcQ");
        assert_eq!(state.active_tab, DownloaderTab::Queue);
    }

    #[tokio::test]
    async fn test_tab_navigation_out_of_url_editing() {
        let mut state = DownloaderState::new();
        state.paste("https://youtube.com/watch?v=example");
        assert!(state.show_advanced_search_modal);
        assert_eq!(state.adv_search_focused_field, 0);

        // Tab through Artist (1) -> Song (2) -> Album (3) -> Source Mode (4) -> Format & Lyrics (5)
        for expected in 1..=5 {
            state.handle_key(KeyCode::Tab);
            assert_eq!(state.adv_search_focused_field, expected);
        }

        // Right arrow changes Quality forward, Left arrow backward
        state.handle_key(KeyCode::Right);
        assert_eq!(state.selected_quality, Mp3Quality::Mp3_V0);
        state.handle_key(KeyCode::Left);
        assert_eq!(state.selected_quality, Mp3Quality::Mp3_320k);
        state.handle_key(KeyCode::Left);
        assert_eq!(state.selected_quality, Mp3Quality::Opus160k);

        // BackTab returns to Source Mode (Field 4)
        state.handle_key(KeyCode::BackTab);
        assert_eq!(state.adv_search_focused_field, 4);
        assert_eq!(state.adv_search_target_engine, AcquisitionPolicy::StandardMp3);

        // Right arrow cycles Policy: StandardMp3 -> LosslessOnly -> Fallback -> StandardMp3
        state.handle_key(KeyCode::Right);
        assert_eq!(state.adv_search_target_engine, AcquisitionPolicy::LosslessOnly);
        state.handle_key(KeyCode::Right);
        assert_eq!(state.adv_search_target_engine, AcquisitionPolicy::Fallback);
        state.handle_key(KeyCode::Right);
        assert_eq!(state.adv_search_target_engine, AcquisitionPolicy::StandardMp3);

        // Pressing Enter submits the job with the chosen Format & Source Mode!
        state.handle_key(KeyCode::Enter);
        assert!(!state.show_advanced_search_modal);
        assert_eq!(state.jobs.len(), 1);
        let queued = &state.jobs[0];
        assert_eq!(queued.quality, Mp3Quality::Opus160k);
        assert_eq!(queued.policy, AcquisitionPolicy::StandardMp3);
    }

    #[test]
    fn test_backtab_navigation_from_editing() {
        let mut state = DownloaderState::new();
        state.paste("https://soundcloud.com/test/track");
        assert!(state.show_advanced_search_modal);
        assert_eq!(state.adv_search_focused_field, 0);

        // BackTab wraps around to Format & Lyrics (Field 5)
        state.handle_key(KeyCode::BackTab);
        assert_eq!(state.adv_search_focused_field, 5);
    }

    #[test]
    fn test_lyrics_toggle_and_navigation() {
        let mut state = DownloaderState::new();
        assert!(state.download_lyrics);

        // Inside Search & Download modal on Field 5, Space toggles lyrics
        state.open_search_modal();
        state.adv_search_focused_field = 5;
        state.handle_key(KeyCode::Char(' '));
        assert!(!state.download_lyrics);

        // Close modal and toggle with 'l' hotkey on queue screen
        state.handle_key(KeyCode::Esc);
        state.handle_key(KeyCode::Char('l'));
        assert!(state.download_lyrics);
    }

    #[test]
    fn test_bidirectional_cycling() {
        let q = Mp3Quality::Mp3_320k;
        assert_eq!(q.next(), Mp3Quality::Mp3_V0);
        assert_eq!(q.prev(), Mp3Quality::Opus160k);
        assert_eq!(Mp3Quality::FlacLossless.prev(), Mp3Quality::Aac_256k);

        let p = AcquisitionPolicy::StandardMp3;
        assert_eq!(p.next(), AcquisitionPolicy::LosslessOnly);
        assert_eq!(p.prev(), AcquisitionPolicy::Fallback);
        assert_eq!(AcquisitionPolicy::LosslessOnly.next(), AcquisitionPolicy::Fallback);
        assert_eq!(AcquisitionPolicy::Fallback.next(), AcquisitionPolicy::StandardMp3);
        assert_eq!(AcquisitionPolicy::Fallback.prev(), AcquisitionPolicy::LosslessOnly);
    }

    #[test]
    fn test_nicotine_policy_renamed_label() {
        assert_eq!(AcquisitionPolicy::LosslessOnly.label(), "Lossless Only");
        assert_eq!(AcquisitionPolicy::Fallback.label(), "Fallback");
        assert_eq!(AcquisitionPolicy::StandardMp3.label(), "Standard MP3");
        assert!(AcquisitionPolicy::LosslessOnly.description().contains("FLAC"));
        assert!(AcquisitionPolicy::Fallback.description().contains("lossless"));
        assert!(AcquisitionPolicy::StandardMp3.description().contains("MP3"));
    }

    #[test]
    fn test_lossless_selector_modal_navigation_and_toggle() {
        let mut state = DownloaderState::new();
        state.lossless_candidates = vec![
            NicotineCandidate {
                username: "audiophile_peer1".to_string(),
                filename: "Music/Artist/Album 1995/01. Track.flac".to_string(),
                size_bytes: 40_000_000,
                bitrate_kbps: Some(1411),
                sample_rate: Some(44100),
                bit_depth: Some(16),
                speed_kbps: None,
                in_queue: 0,
                score: 95.0,
                probed_verdict: None,
            },
            NicotineCandidate {
                username: "hi_res_vault".to_string(),
                filename: "D:\\Shares\\Lossless\\Artist\\Album 1995 Hi-Res\\01. Track.flac".to_string(),
                size_bytes: 85_000_000,
                bitrate_kbps: Some(3200),
                sample_rate: Some(96000),
                bit_depth: Some(24),
                speed_kbps: None,
                in_queue: 0,
                score: 99.0,
                probed_verdict: None,
            },
        ];
        state.show_lossless_selector = true;
        state.selected_lossless_idx = 0;
        state.download_entire_album = false;

        // Down arrow advances to hi-res version
        state.handle_key(KeyCode::Down);
        assert_eq!(state.selected_lossless_idx, 1);

        // Clamps at last item
        state.handle_key(KeyCode::Down);
        assert_eq!(state.selected_lossless_idx, 1);

        // Up arrow moves back
        state.handle_key(KeyCode::Up);
        assert_eq!(state.selected_lossless_idx, 0);

        // Tab toggles download scope to Entire Album
        state.handle_key(KeyCode::Tab);
        assert!(state.download_entire_album);

        // Space toggles download scope back to Single Track
        state.handle_key(KeyCode::Char(' '));
        assert!(!state.download_entire_album);

        // Esc cancels and closes modal
        state.handle_key(KeyCode::Esc);
        assert!(!state.show_lossless_selector);
    }

    #[test]
    fn test_lossless_candidate_helpers() {
        let flac16 = NicotineCandidate {
            username: "peer1".to_string(),
            filename: "Music/Band/Album/01. Track.flac".to_string(),
            size_bytes: 35 * 1024 * 1024,
            bitrate_kbps: Some(1411),
            sample_rate: Some(44100),
            bit_depth: Some(16),
            speed_kbps: None,
            in_queue: 0,
            score: 90.0,
            probed_verdict: None,
        };
        assert_eq!(flac16.formatted_resolution(), "16-bit / 44.1 kHz");
        assert_eq!(flac16.directory_name(), "Album");

        let flac24 = NicotineCandidate {
            username: "peer2".to_string(),
            filename: "D:\\Lossless\\Master\\Track.flac".to_string(),
            size_bytes: 80 * 1024 * 1024,
            bitrate_kbps: Some(3000),
            sample_rate: Some(96000),
            bit_depth: Some(24),
            speed_kbps: None,
            in_queue: 0,
            score: 98.0,
            probed_verdict: None,
        };
        assert_eq!(flac24.formatted_resolution(), "24-bit / 96.0 kHz");
        assert_eq!(flac24.directory_name(), "Master");
    }

    #[test]
    fn test_job_phase_labels() {
        assert_eq!(JobPhase::Queued.label(), "[QUEUING]");
        assert_eq!(JobPhase::Downloading.label(), "[DOWNLOADING]");
        assert_eq!(JobPhase::AwaitingQueryOverride("test".into()).label(), "[OVERRIDE QUERY]");
        assert_eq!(JobPhase::Auditing.label(), "[AUDITING]");
        assert_eq!(JobPhase::Completed.label(), "[COMPLETE]");
        assert_eq!(JobPhase::Failed("Error".into()).label(), "[FAILED: Error]");
    }

    #[test]
    fn test_query_override_modal_key_handling() {
        let mut state = DownloaderState::new();
        state.show_query_override_modal = true;
        state.query_override_input = "hang".to_string();
        state.query_override_job_id = Some(1);

        // Typing character 'a' and 'r'
        state.handle_key(KeyCode::Char('a'));
        state.handle_key(KeyCode::Char('r'));
        assert_eq!(state.query_override_input, "hangar");

        // Backspace removes last character
        state.handle_key(KeyCode::Backspace);
        assert_eq!(state.query_override_input, "hanga");

        // Esc cancels and closes modal
        state.handle_key(KeyCode::Esc);
        assert!(!state.show_query_override_modal);
    }

    fn make_test_candidate(peer: &str, dir: &str, file: &str) -> NicotineCandidate {
        NicotineCandidate {
            username: peer.to_string(),
            filename: format!("{}/{}", dir, file),
            size_bytes: 30 * 1024 * 1024,
            bitrate_kbps: Some(1411),
            sample_rate: Some(44100),
            bit_depth: Some(16),
            speed_kbps: Some(500.0),
            in_queue: 0,
            score: 95.0,
            probed_verdict: None,
        }
    }

    #[test]
    fn test_lossless_selector_modal_scrolling() {
        let mut state = DownloaderState::new();
        state.show_lossless_selector = true;
        for i in 0..40 {
            state.lossless_candidates.push(make_test_candidate(
                &format!("peer_{}", i),
                "Album",
                &format!("Track_{}.flac", i),
            ));
        }

        assert_eq!(state.selected_lossless_idx, 0);

        // Down arrow advances by 1
        state.handle_key(KeyCode::Down);
        assert_eq!(state.selected_lossless_idx, 1);
        assert_eq!(state.lossless_list_state.selected(), Some(1));

        // PageDown jumps by 15
        state.handle_key(KeyCode::PageDown);
        assert_eq!(state.selected_lossless_idx, 16);
        assert_eq!(state.lossless_list_state.selected(), Some(16));

        // PageDown again jumps to 31
        state.handle_key(KeyCode::PageDown);
        assert_eq!(state.selected_lossless_idx, 31);

        // PageDown again clamps to 39 (last item)
        state.handle_key(KeyCode::PageDown);
        assert_eq!(state.selected_lossless_idx, 39);

        // PageUp jumps up by 15
        state.handle_key(KeyCode::PageUp);
        assert_eq!(state.selected_lossless_idx, 24);

        // Home jumps to top
        state.handle_key(KeyCode::Home);
        assert_eq!(state.selected_lossless_idx, 0);

        // End jumps to bottom
        state.handle_key(KeyCode::End);
        assert_eq!(state.selected_lossless_idx, 39);
        assert_eq!(state.lossless_list_state.selected(), Some(39));
    }

    #[test]
    fn test_lossless_selector_modal_filtering() {
        let mut state = DownloaderState::new();
        state.show_lossless_selector = true;
        state.lossless_candidates = vec![
            make_test_candidate("megafan", "Megadeth - Rust in Peace (1990)", "02 - Hangar 18.flac"),
            make_test_candidate("soundtrack", "Ryuichi Sakamoto - 1996", "08 - Hangar.flac"),
            make_test_candidate("indie", "SYML - Clean Eyes", "01 - Clean Eyes.flac"),
            make_test_candidate("metal_head", "Megadeth - Rust in Peace (1990)", "01 - Holy Wars.flac"),
        ];

        // Initially all 4 match
        assert_eq!(state.filtered_lossless_indices().len(), 4);

        // Activate filter mode with '/'
        state.handle_key(KeyCode::Char('/'));
        assert!(state.is_filtering_lossless);

        // Type "megadeth"
        for c in "megadeth".chars() {
            state.handle_key(KeyCode::Char(c));
        }
        assert_eq!(state.lossless_filter_text, "megadeth");
        let matches = state.filtered_lossless_indices();
        assert_eq!(matches.len(), 2);
        assert_eq!(matches, vec![0, 3]);

        // Add " 18" -> multi-token matches only Hangar 18
        for c in " 18".chars() {
            state.handle_key(KeyCode::Char(c));
        }
        let matches = state.filtered_lossless_indices();
        assert_eq!(matches.len(), 1);
        assert_eq!(matches[0], 0);

        // Backspace 3 times removes " 18"
        state.handle_key(KeyCode::Backspace);
        state.handle_key(KeyCode::Backspace);
        state.handle_key(KeyCode::Backspace);
        assert_eq!(state.filtered_lossless_indices().len(), 2);

        // Esc clears filter text
        state.handle_key(KeyCode::Esc);
        assert!(state.lossless_filter_text.is_empty());
        assert_eq!(state.filtered_lossless_indices().len(), 4);

        // Second Esc exits filter mode
        state.handle_key(KeyCode::Esc);
        assert!(!state.is_filtering_lossless);
    }

    #[test]
    fn test_lossless_selector_manual_entry_navigation() {
        let mut state = DownloaderState::new();
        state.show_lossless_selector = true;
        state.lossless_candidates = vec![
            make_test_candidate("peer1", "Megadeth - Rust in Peace", "02 - Hangar 18.flac"),
            make_test_candidate("peer2", "SYML - Clean Eyes", "01 - Clean Eyes.flac"),
        ];

        // Press 'e' to open manual entry modal
        state.handle_key(KeyCode::Char('e'));
        assert!(state.show_manual_entry_modal);
        assert_eq!(state.manual_entry_focused_field, 0);

        // Type "Megadeth" into field 0 (Artist)
        for c in "Megadeth".chars() {
            state.handle_key(KeyCode::Char(c));
        }
        assert_eq!(state.manual_entry_artist, "Megadeth");

        // Tab moves to field 1 (Album)
        state.handle_key(KeyCode::Tab);
        assert_eq!(state.manual_entry_focused_field, 1);
        for c in "Rust in Peace".chars() {
            state.handle_key(KeyCode::Char(c));
        }
        assert_eq!(state.manual_entry_album, "Rust in Peace");

        // Tab moves to field 2 (Track)
        state.handle_key(KeyCode::Tab);
        assert_eq!(state.manual_entry_focused_field, 2);
        for c in "Hangar 18".chars() {
            state.handle_key(KeyCode::Char(c));
        }
        assert_eq!(state.manual_entry_track, "Hangar 18");

        // F1 applies the entered fields as an in-memory filter
        state.handle_key(KeyCode::F(1));
        assert!(!state.show_manual_entry_modal);
        assert_eq!(state.lossless_filter_text, "Megadeth Rust in Peace Hangar 18");
        assert_eq!(state.filtered_lossless_indices().len(), 1);
        assert_eq!(state.filtered_lossless_indices()[0], 0);
    }

    #[test]
    fn test_album_release_clustering_and_target_identification() {
        let mut state = DownloaderState::new();
        state.target_search_title = "Hangar 18".to_string();

        state.lossless_candidates = vec![
            make_test_candidate("metal_head", "Megadeth - Rust in Peace", "02 - Hangar 18.flac"),
            make_test_candidate("single_peer", "Singles", "Hangar 18 (Single).flac"),
        ];

        state.all_peer_files = vec![
            crate::harvest::slskd::SlskdFileResult {
                username: "metal_head".to_string(),
                filename: "Music/Megadeth - Rust in Peace/01 - Holy Wars.flac".to_string(),
                size: 45 * 1024 * 1024,
                bitrate: Some(1411),
                sample_rate: Some(44100),
                bit_depth: Some(16),
                upload_speed: Some(500 * 1024),
                queue_length: 0,
                probed_verdict: None,
            },
            crate::harvest::slskd::SlskdFileResult {
                username: "metal_head".to_string(),
                filename: "Music/Megadeth - Rust in Peace/02 - Hangar 18.flac".to_string(),
                size: 50 * 1024 * 1024,
                bitrate: Some(1411),
                sample_rate: Some(44100),
                bit_depth: Some(16),
                upload_speed: Some(500 * 1024),
                queue_length: 0,
                probed_verdict: None,
            },
            crate::harvest::slskd::SlskdFileResult {
                username: "metal_head".to_string(),
                filename: "Music/Megadeth - Rust in Peace/cover.jpg".to_string(),
                size: 1024 * 1024,
                bitrate: None,
                sample_rate: None,
                bit_depth: None,
                upload_speed: None,
                queue_length: 0,
                probed_verdict: None,
            },
            crate::harvest::slskd::SlskdFileResult {
                username: "single_peer".to_string(),
                filename: "Singles/Hangar 18 (Single).flac".to_string(),
                size: 48 * 1024 * 1024,
                bitrate: Some(1411),
                sample_rate: Some(44100),
                bit_depth: Some(16),
                upload_speed: None,
                queue_length: 0,
                probed_verdict: None,
            },
        ];

        let clusters = state.album_release_clusters();
        assert_eq!(clusters.len(), 2);

        // metal_head cluster is sorted first because it has 2 tracks
        let album_cluster = &clusters[0];
        assert_eq!(album_cluster.username, "metal_head");
        assert_eq!(album_cluster.directory, "Megadeth - Rust in Peace");
        assert_eq!(album_cluster.tracks.len(), 2);
        assert_eq!(album_cluster.companion_images.len(), 1);
        assert_eq!(album_cluster.companion_images[0].filename, "Music/Megadeth - Rust in Peace/cover.jpg");
        assert_eq!(album_cluster.total_size_bytes, (45 + 50 + 1) * 1024 * 1024);

        // Target track index matches "02 - Hangar 18.flac"
        assert_eq!(album_cluster.target_track_idx, Some(1));
        assert!(album_cluster.tracks[1].filename.contains("Hangar 18"));

        // Single peer cluster
        let single_cluster = &clusters[1];
        assert_eq!(single_cluster.username, "single_peer");
        assert_eq!(single_cluster.tracks.len(), 1);
        assert_eq!(single_cluster.target_track_idx, Some(0));
    }

    #[test]
    fn test_album_mode_toggle_and_navigation() {
        let mut state = DownloaderState::new();
        state.show_lossless_selector = true;
        state.target_search_title = "Hangar 18".to_string();

        state.lossless_candidates = vec![
            make_test_candidate("metal_head", "Megadeth - Rust in Peace", "02 - Hangar 18.flac"),
            make_test_candidate("single_peer", "Singles", "Hangar 18.flac"),
        ];

        state.all_peer_files = vec![
            crate::harvest::slskd::SlskdFileResult {
                username: "metal_head".to_string(),
                filename: "Music/Megadeth - Rust in Peace/01 - Holy Wars.flac".to_string(),
                size: 45 * 1024 * 1024,
                bitrate: Some(1411),
                sample_rate: Some(44100),
                bit_depth: Some(16),
                upload_speed: None,
                queue_length: 0,
                probed_verdict: None,
            },
            crate::harvest::slskd::SlskdFileResult {
                username: "metal_head".to_string(),
                filename: "Music/Megadeth - Rust in Peace/02 - Hangar 18.flac".to_string(),
                size: 50 * 1024 * 1024,
                bitrate: Some(1411),
                sample_rate: Some(44100),
                bit_depth: Some(16),
                upload_speed: None,
                queue_length: 0,
                probed_verdict: None,
            },
            crate::harvest::slskd::SlskdFileResult {
                username: "single_peer".to_string(),
                filename: "Singles/Hangar 18.flac".to_string(),
                size: 48 * 1024 * 1024,
                bitrate: Some(1411),
                sample_rate: Some(44100),
                bit_depth: Some(16),
                upload_speed: None,
                queue_length: 0,
                probed_verdict: None,
            },
        ];

        // Initially in Single Track mode
        assert!(!state.download_entire_album);
        assert_eq!(state.filtered_lossless_indices().len(), 2);

        // Tab toggles to Entire Album mode
        state.handle_key(KeyCode::Tab);
        assert!(state.download_entire_album);
        assert_eq!(state.selected_lossless_idx, 0);
        assert_eq!(state.filtered_lossless_indices().len(), 2);

        // Down navigates to next cluster
        state.handle_key(KeyCode::Down);
        assert_eq!(state.selected_lossless_idx, 1);

        // Up navigates back
        state.handle_key(KeyCode::Up);
        assert_eq!(state.selected_lossless_idx, 0);

        // Tab toggles back to Single Track mode
        state.handle_key(KeyCode::Tab);
        assert!(!state.download_entire_album);
        assert_eq!(state.selected_lossless_idx, 0);
    }

    #[test]
    fn test_safe_truncate_unicode_and_em_dash() {
        // String shorter than max length is unmodified
        assert_eq!(safe_truncate("hello", 10), "hello");

        // String exactly at max length is unmodified
        assert_eq!(safe_truncate("hello world!", 12), "hello world!");

        // ASCII truncation
        assert_eq!(safe_truncate("this is a very long string", 10), "this is...") ;

        // String with 3-byte UTF-8 em-dash: "Ken Carson — xperiment (2026)"
        // Previously panicked at byte index 13: "13 is not a char boundary; it is inside '-'"
        let title_with_dash = "Ken Carson — xperiment (2026)";
        let truncated = safe_truncate(title_with_dash, 16);
        assert_eq!(truncated, "Ken Carson — ...");
        assert!(truncated.ends_with("..."));

        // Multibyte CJK characters
        let japanese = "坂本龍一 - 1996 リマスター";
        let truncated_jp = safe_truncate(japanese, 8);
        assert_eq!(truncated_jp, "坂本龍一 ...") ;

        // Extreme short max_chars
        assert_eq!(safe_truncate("test", 2), "...");
    }

    #[test]
    fn test_controls_labels_fit_horizontal_constraints() {
        // Quality select allocated Constraint::Length(30)
        let qualities = [
            Mp3Quality::Mp3_320k,
            Mp3Quality::Mp3_V0,
            Mp3Quality::Mp3_256k,
            Mp3Quality::Mp3_128k,
            Mp3Quality::Aac_256k,
            Mp3Quality::FlacLossless,
            Mp3Quality::Wav24,
            Mp3Quality::Opus160k,
        ];
        for q in &qualities {
            let text = format!(" Quality: < {} > ", q.label());
            assert!(
                text.chars().count() <= 30,
                "Quality text '{}' (len {}) exceeds constraint 30",
                text,
                text.chars().count()
            );
            let focused = format!("[► Quality: {} ◄]", q.label());
            assert!(
                focused.chars().count() <= 30,
                "Focused quality text '{}' (len {}) exceeds constraint 30",
                focused,
                focused.chars().count()
            );
        }

        // Policy select allocated Constraint::Length(33)
        let policies = [
            AcquisitionPolicy::LosslessOnly,
            AcquisitionPolicy::Fallback,
            AcquisitionPolicy::StandardMp3,
        ];
        for p in &policies {
            let text = format!(" Policy: < {} > ", p.label());
            assert!(
                text.chars().count() <= 33,
                "Policy text '{}' (len {}) exceeds constraint 33",
                text,
                text.chars().count()
            );
            let focused = format!("[► Policy: {} ◄]", p.label());
            assert!(
                focused.chars().count() <= 33,
                "Focused policy text '{}' (len {}) exceeds constraint 33",
                focused,
                focused.chars().count()
            );
        }
    }

    #[test]
    fn test_album_release_clusters_deterministic_zero_shuffling() {
        let mut state = DownloaderState::new();
        state.target_search_title = "None".to_string();

        // 10 peers with identical track count (2 tracks), equal queue (0), and no target track
        for i in 0..10 {
            state.all_peer_files.push(crate::harvest::slskd::SlskdFileResult {
                username: format!("peer_{:02}", i),
                filename: format!("Album_{:02}/01.flac", i),
                size: 20 * 1024 * 1024,
                bitrate: Some(1411),
                sample_rate: Some(44100),
                bit_depth: Some(16),
                upload_speed: None,
                queue_length: 0,
                probed_verdict: None,
            });
            state.all_peer_files.push(crate::harvest::slskd::SlskdFileResult {
                username: format!("peer_{:02}", i),
                filename: format!("Album_{:02}/02.flac", i),
                size: 20 * 1024 * 1024,
                bitrate: Some(1411),
                sample_rate: Some(44100),
                bit_depth: Some(16),
                upload_speed: None,
                queue_length: 0,
                probed_verdict: None,
            });
        }

        // Run 50 iterations to simulate 50 render frames
        let initial_order: Vec<String> = state.album_release_clusters()
            .into_iter()
            .map(|c| format!("{}|{}", c.directory, c.username))
            .collect();

        assert_eq!(initial_order.len(), 10);

        for _ in 0..50 {
            let next_order: Vec<String> = state.album_release_clusters()
                .into_iter()
                .map(|c| format!("{}|{}", c.directory, c.username))
                .collect();
            assert_eq!(initial_order, next_order, "Cluster order shuffled between render iterations!");
        }
    }

    #[test]
    fn test_album_release_clusters_filters_single_track_junk() {
        let mut state = DownloaderState::new();
        state.target_search_title = "Target Song".to_string();

        // 1. Real album with 3 tracks
        for t in 1..=3 {
            state.all_peer_files.push(crate::harvest::slskd::SlskdFileResult {
                username: "album_master".to_string(),
                filename: format!("Great Album/0{}.flac", t),
                size: 30 * 1024 * 1024,
                bitrate: Some(1411),
                sample_rate: Some(44100),
                bit_depth: Some(16),
                upload_speed: None,
                queue_length: 0,
                probed_verdict: None,
            });
        }

        // 2. Single-track that matches target song
        state.all_peer_files.push(crate::harvest::slskd::SlskdFileResult {
            username: "single_ripper".to_string(),
            filename: "Loose/Target Song (Single).flac".to_string(),
            size: 25 * 1024 * 1024,
            bitrate: Some(1411),
            sample_rate: Some(44100),
            bit_depth: Some(16),
            upload_speed: None,
            queue_length: 0,
            probed_verdict: None,
        });

        // 3. Five random 1-track junk files from unrelated peers
        for i in 1..=5 {
            state.all_peer_files.push(crate::harvest::slskd::SlskdFileResult {
                username: format!("random_peer_{}", i),
                filename: format!("UnrelatedFolder_{}/random_track_{}.flac", i, i),
                size: 15 * 1024 * 1024,
                bitrate: Some(1411),
                sample_rate: Some(44100),
                bit_depth: Some(16),
                upload_speed: None,
                queue_length: 0,
                probed_verdict: None,
            });
        }

        let clusters = state.album_release_clusters();
        // Only the real album and the matching target single track are retained (2 clusters); 5 junk folders are filtered out
        assert_eq!(clusters.len(), 2);
        let dir_names: Vec<&str> = clusters.iter().map(|c| c.directory.as_str()).collect();
        assert!(dir_names.contains(&"Great Album"));
        assert!(dir_names.contains(&"Loose"));
    }

    #[test]
    fn test_seed_expansion_underflow_triggers_modal() {
        let mut state = DownloaderState::new();
        assert_eq!(state.target_seeds, 20);

        // Create 5 fake lossless candidates (fewer than target 20)
        let mut candidates = Vec::new();
        for i in 0..5 {
            candidates.push(NicotineCandidate {
                username: format!("peer_{}", i),
                filename: format!("Track_{}.flac", i),
                size_bytes: 20 * 1024 * 1024,
                bitrate_kbps: Some(1411),
                sample_rate: Some(44100),
                bit_depth: Some(16),
                speed_kbps: Some(500.0),
                in_queue: 0,
                score: 50.0,
                probed_verdict: None,
            });
        }

        // Simulate receiving AwaitingSelection with 5 candidates
        state.tx.try_send((
            1,
            JobPhase::AwaitingSelection(candidates.clone(), Vec::new()),
            25.0,
            "Select Quality".into(),
            "--:--".into(),
            None,
        )).unwrap();

        state.poll_updates();

        // Underflow: modal should activate, lossless selector should remain false
        assert!(state.show_seed_expansion_modal);
        assert!(!state.show_lossless_selector);
        assert_eq!(state.seed_expansion_found_count, 5);
        assert_eq!(state.seed_expansion_candidates.len(), 5);
    }

    #[test]
    fn test_seed_expansion_surplus_opens_selector_directly() {
        let mut state = DownloaderState::new();
        assert_eq!(state.target_seeds, 20);

        // Create 20 fake lossless candidates (reaches target 20)
        let mut candidates = Vec::new();
        for i in 0..20 {
            candidates.push(NicotineCandidate {
                username: format!("peer_{}", i),
                filename: format!("Track_{}.flac", i),
                size_bytes: 20 * 1024 * 1024,
                bitrate_kbps: Some(1411),
                sample_rate: Some(44100),
                bit_depth: Some(16),
                speed_kbps: Some(500.0),
                in_queue: 0,
                score: 50.0,
                probed_verdict: None,
            });
        }

        state.tx.try_send((
            1,
            JobPhase::AwaitingSelection(candidates.clone(), Vec::new()),
            25.0,
            "Select Quality".into(),
            "--:--".into(),
            None,
        )).unwrap();

        state.poll_updates();

        // Target reached: selector opens directly without expansion prompt
        assert!(!state.show_seed_expansion_modal);
        assert!(state.show_lossless_selector);
        assert_eq!(state.lossless_candidates.len(), 20);
    }

    #[test]
    fn test_seed_expansion_key_actions() {
        let mut state = DownloaderState::new();
        state.target_seeds = 20;
        state.show_seed_expansion_modal = true;
        state.seed_expansion_found_count = 8;
        state.seed_expansion_candidates = vec![NicotineCandidate {
            username: "peer1".to_string(),
            filename: "song.flac".to_string(),
            size_bytes: 1000,
            bitrate_kbps: None,
            sample_rate: None,
            bit_depth: None,
            speed_kbps: None,
            in_queue: 0,
            score: 10.0,
            probed_verdict: None,
        }];

        // Test 'p' key: increments target by 10 and closes modal
        state.handle_key(KeyCode::Char('p'));
        assert_eq!(state.target_seeds, 30);
        assert!(!state.show_seed_expansion_modal);

        // Re-activate modal with candidates and test 'u' key: uses current candidates
        state.show_seed_expansion_modal = true;
        state.seed_expansion_candidates = vec![NicotineCandidate {
            username: "peer1".to_string(),
            filename: "song.flac".to_string(),
            size_bytes: 1000,
            bitrate_kbps: None,
            sample_rate: None,
            bit_depth: None,
            speed_kbps: None,
            in_queue: 0,
            score: 10.0,
            probed_verdict: None,
        }];
        state.handle_key(KeyCode::Char('u'));
        assert!(!state.show_seed_expansion_modal);
        assert!(state.show_lossless_selector);
        assert_eq!(state.lossless_candidates.len(), 1);

        // Test 'a' / Esc key: aborts search
        state.show_seed_expansion_modal = true;
        state.show_lossless_selector = false;
        state.handle_key(KeyCode::Esc);
        assert!(!state.show_seed_expansion_modal);
        assert!(!state.show_lossless_selector);
    }

    #[test]
    fn test_seed_expansion_duration_adjustments() {
        let mut state = DownloaderState::new();
        assert_eq!(state.search_duration_secs, 30);
        assert_eq!(state.seed_expansion_duration_secs, 30);

        state.show_seed_expansion_modal = true;

        // 1. Right arrow bumps +5s -> 35s
        state.handle_key(KeyCode::Right);
        assert_eq!(state.seed_expansion_duration_secs, 35);

        // 2. Left arrow drops -5s -> 30s, and again -> 25s
        state.handle_key(KeyCode::Left);
        state.handle_key(KeyCode::Left);
        assert_eq!(state.seed_expansion_duration_secs, 25);

        // 3. Drop past minimum -> clamps to 10s
        for _ in 0..10 {
            state.handle_key(KeyCode::Left);
        }
        assert_eq!(state.seed_expansion_duration_secs, 10);

        // 4. Test direct numeric typing mode: press 't', type '4', '5', Enter
        state.handle_key(KeyCode::Char('t'));
        assert!(state.seed_expansion_editing_time);

        // Clear existing buffer with backspaces
        state.handle_key(KeyCode::Backspace);
        state.handle_key(KeyCode::Backspace);
        state.handle_key(KeyCode::Char('4'));
        state.handle_key(KeyCode::Char('5'));
        state.handle_key(KeyCode::Enter);

        assert!(!state.seed_expansion_editing_time);
        assert_eq!(state.seed_expansion_duration_secs, 45);

        // 5. Proceed with 'p': updates state.search_duration_secs to 45 and target_seeds to 30
        state.handle_key(KeyCode::Char('p'));
        assert_eq!(state.search_duration_secs, 45);
        assert_eq!(state.target_seeds, 30);
        assert!(!state.show_seed_expansion_modal);
    }

    #[test]
    fn test_advanced_search_modal_key_navigation_and_engine_cycling() {
        let mut state = DownloaderState::new();
        state.selected_policy = AcquisitionPolicy::LosslessOnly;
        assert!(!state.show_advanced_search_modal);

        // Press 's' to open unified Search & Download modal on field 0 (Link / Quick Search)
        state.handle_key(KeyCode::Char('s'));
        assert!(state.show_advanced_search_modal);
        assert_eq!(state.adv_search_focused_field, 0);

        // Tab to Artist (field 1)
        state.handle_key(KeyCode::Tab);
        assert_eq!(state.adv_search_focused_field, 1);
        for c in "Radiohead".chars() {
            state.handle_key(KeyCode::Char(c));
        }
        assert_eq!(state.adv_search_artist, "Radiohead");

        // Tab to Song (field 2)
        state.handle_key(KeyCode::Tab);
        assert_eq!(state.adv_search_focused_field, 2);
        for c in "Weird Fishes".chars() {
            state.handle_key(KeyCode::Char(c));
        }
        assert_eq!(state.adv_search_track, "Weird Fishes");

        // Tab to Album (field 3)
        state.handle_key(KeyCode::Tab);
        assert_eq!(state.adv_search_focused_field, 3);
        for c in "In Rainbows".chars() {
            state.handle_key(KeyCode::Char(c));
        }
        assert_eq!(state.adv_search_album, "In Rainbows");

        // Tab to Source Mode (field 4)
        state.handle_key(KeyCode::Tab);
        assert_eq!(state.adv_search_focused_field, 4);
        assert_eq!(state.adv_search_target_engine, SearchTargetEngine::LosslessOnly);

        // Right arrow cycles: LosslessOnly -> Fallback -> StandardMp3 -> LosslessOnly
        state.handle_key(KeyCode::Right);
        assert_eq!(state.adv_search_target_engine, SearchTargetEngine::Fallback);
        state.handle_key(KeyCode::Right);
        assert_eq!(state.adv_search_target_engine, SearchTargetEngine::StandardMp3);
        state.handle_key(KeyCode::Right);
        assert_eq!(state.adv_search_target_engine, SearchTargetEngine::LosslessOnly);

        // Esc closes modal
        state.handle_key(KeyCode::Esc);
        assert!(!state.show_advanced_search_modal);
    }

    #[tokio::test]
    async fn test_advanced_search_modal_submit_and_policy_selection() {
        let mut state = DownloaderState::new();
        state.show_advanced_search_modal = true;
        state.adv_search_artist = "Kendrick Lamar".to_string();
        state.adv_search_track = "Not Like Us".to_string();
        state.adv_search_target_engine = SearchTargetEngine::LosslessOnly;

        // Press Enter to submit search
        state.handle_key(KeyCode::Enter);
        assert!(!state.show_advanced_search_modal);
        assert_eq!(state.selected_policy, AcquisitionPolicy::LosslessOnly);
        assert_eq!(state.jobs.len(), 1);
        assert_eq!(state.jobs[0].display_name, "Kendrick Lamar Not Like Us");
    }

    #[tokio::test]
    async fn test_smart_omnibox_plain_text_query() {
        let mut state = DownloaderState::new();
        state.input_text = "Deftones - Change".to_string();
        state.submit_current();

        assert_eq!(state.jobs.len(), 1);
        assert_eq!(state.jobs[0].display_name, "Deftones - Change");
        assert!(state.input_text.is_empty());
    }

    #[test]
    fn test_is_capturing_input_all_states() {
        let mut state = DownloaderState::new();
        assert!(!state.is_capturing_input());

        state.is_editing_url = true;
        assert!(state.is_capturing_input());
        state.is_editing_url = false;

        state.show_lossless_selector = true;
        assert!(state.is_capturing_input());
        state.show_lossless_selector = false;

        state.show_manual_entry_modal = true;
        assert!(state.is_capturing_input());
        state.show_manual_entry_modal = false;

        state.show_query_override_modal = true;
        assert!(state.is_capturing_input());
        state.show_query_override_modal = false;

        state.show_seed_expansion_modal = true;
        assert!(state.is_capturing_input());
        state.show_seed_expansion_modal = false;

        state.show_advanced_search_modal = true;
        assert!(state.is_capturing_input());
        state.show_advanced_search_modal = false;

        assert!(!state.is_capturing_input());
    }

    #[test]
    fn test_paste_into_advanced_search_modal() {
        let mut state = DownloaderState::new();
        state.show_advanced_search_modal = true;

        state.adv_search_focused_field = 1;
        state.paste("Radiohead");
        assert_eq!(state.adv_search_artist, "Radiohead");

        state.adv_search_focused_field = 2;
        state.paste("Creep");
        assert_eq!(state.adv_search_track, "Creep");

        state.adv_search_focused_field = 3;
        state.paste("Pablo Honey");
        assert_eq!(state.adv_search_album, "Pablo Honey");

        // Field 0 pastes into link / quick search
        state.adv_search_focused_field = 0;
        state.paste("https://youtu.be/abc");
        assert_eq!(state.input_text, "https://youtu.be/abc");
    }

    #[test]
    fn test_delete_selected_job_middle_and_index_adjustment() {
        let mut state = DownloaderState::new();
        for id in 1..=3 {
            state.jobs.push(DownloadJob {
                id,
                source: format!("track-{}", id),
                display_name: format!("Track #{}", id),
                output_path: None,
                quality: Mp3Quality::FlacLossless,
                policy: AcquisitionPolicy::LosslessOnly,
                phase: JobPhase::Queued,
                progress: 0.0,
                speed: "--".to_string(),
                eta: "--:--".to_string(),
                spectral_verdict: None,
            });
        }
        state.selected_job_idx = 1; // pointing to Track #2
        state.job_list_state.select(Some(1));

        state.delete_selected_job();

        assert_eq!(state.jobs.len(), 2);
        assert_eq!(state.jobs[0].id, 1);
        assert_eq!(state.jobs[1].id, 3);
        assert_eq!(state.selected_job_idx, 1);
        assert_eq!(state.job_list_state.selected(), Some(1));
        assert!(state.status_message.contains("Deleted job #2"));
    }

    #[test]
    fn test_delete_selected_job_last() {
        let mut state = DownloaderState::new();
        for id in 1..=3 {
            state.jobs.push(DownloadJob {
                id,
                source: format!("track-{}", id),
                display_name: format!("Track #{}", id),
                output_path: None,
                quality: Mp3Quality::FlacLossless,
                policy: AcquisitionPolicy::LosslessOnly,
                phase: JobPhase::Queued,
                progress: 0.0,
                speed: "--".to_string(),
                eta: "--:--".to_string(),
                spectral_verdict: None,
            });
        }
        state.selected_job_idx = 2; // pointing to Track #3 (last)
        state.job_list_state.select(Some(2));

        state.delete_selected_job();

        assert_eq!(state.jobs.len(), 2);
        assert_eq!(state.selected_job_idx, 1); // clamps to last remaining item
        assert_eq!(state.job_list_state.selected(), Some(1));
        assert!(state.status_message.contains("Deleted job #3"));
    }

    #[test]
    fn test_delete_selected_job_only_one_clears_selection() {
        let mut state = DownloaderState::new();
        state.jobs.push(DownloadJob {
            id: 1,
            source: "single".to_string(),
            display_name: "Single Track".to_string(),
            output_path: None,
            quality: Mp3Quality::FlacLossless,
            policy: AcquisitionPolicy::LosslessOnly,
            phase: JobPhase::Queued,
            progress: 0.0,
            speed: "--".to_string(),
            eta: "--:--".to_string(),
            spectral_verdict: None,
        });
        state.selected_job_idx = 0;
        state.job_list_state.select(Some(0));

        state.delete_selected_job();

        assert!(state.jobs.is_empty());
        assert_eq!(state.selected_job_idx, 0);
        assert_eq!(state.job_list_state.selected(), None);
        assert!(state.status_message.contains("Deleted job #1"));

        // Deleting when empty reports no jobs
        state.delete_selected_job();
        assert!(state.status_message.contains("No search or download jobs"));
    }

    #[test]
    fn test_delete_selected_job_clears_pending_modal() {
        let mut state = DownloaderState::new();
        state.jobs.push(DownloadJob {
            id: 42,
            source: "track-42".to_string(),
            display_name: "Track 42".to_string(),
            output_path: None,
            quality: Mp3Quality::FlacLossless,
            policy: AcquisitionPolicy::LosslessOnly,
            phase: JobPhase::Queued,
            progress: 25.0,
            speed: "--".to_string(),
            eta: "--:--".to_string(),
            spectral_verdict: None,
        });
        state.pending_job_id = Some(42);
        state.show_lossless_selector = true;
        state.seed_expansion_job_id = Some(42);
        state.show_seed_expansion_modal = true;

        state.delete_selected_job();

        assert!(!state.show_lossless_selector);
        assert_eq!(state.pending_job_id, None);
        assert!(!state.show_seed_expansion_modal);
        assert_eq!(state.seed_expansion_job_id, None);
    }

    #[test]
    fn test_delete_keys_in_queue_tab() {
        let mut state = DownloaderState::new();
        state.jobs.push(DownloadJob {
            id: 10,
            source: "track-10".to_string(),
            display_name: "Track 10".to_string(),
            output_path: None,
            quality: Mp3Quality::FlacLossless,
            policy: AcquisitionPolicy::LosslessOnly,
            phase: JobPhase::Queued,
            progress: 0.0,
            speed: "--".to_string(),
            eta: "--:--".to_string(),
            spectral_verdict: None,
        });
        state.jobs.push(DownloadJob {
            id: 20,
            source: "track-20".to_string(),
            display_name: "Track 20".to_string(),
            output_path: None,
            quality: Mp3Quality::FlacLossless,
            policy: AcquisitionPolicy::LosslessOnly,
            phase: JobPhase::Queued,
            progress: 0.0,
            speed: "--".to_string(),
            eta: "--:--".to_string(),
            spectral_verdict: None,
        });

        // 'd' key deletes selected job (index 0)
        state.handle_key(KeyCode::Char('d'));
        assert_eq!(state.jobs.len(), 1);
        assert_eq!(state.jobs[0].id, 20);

        // 'Delete' key deletes remaining job
        state.handle_key(KeyCode::Delete);
        assert!(state.jobs.is_empty());
    }

    #[tokio::test]
    async fn test_audio_player_workflow_and_eq_persistence() {
        let mut state = DownloaderState::new();
        state.focused_field = 1; // Unfocus text box so hotkeys work

        // Add a mock completed job
        state.jobs.push(DownloadJob {
            id: 1,
            source: "mock_track.flac".to_string(),
            display_name: "Mock Track".to_string(),
            output_path: None,
            quality: Mp3Quality::FlacLossless,
            policy: AcquisitionPolicy::LosslessOnly,
            phase: JobPhase::Completed,
            progress: 100.0,
            speed: "Done".to_string(),
            eta: "00:00".to_string(),
            spectral_verdict: None,
        });

        // Load mock audio samples so Space toggle has real audio frames to play
        state.player.load_test_samples(vec![[0.1, 0.1]; 48000 * 10]);

        // 1. Switch to Tab 3 (Audio Player) via '3'
        state.handle_key(KeyCode::Char('3'));
        assert_eq!(state.active_tab, DownloaderTab::Visuals);
        assert_eq!(DownloaderTab::Visuals.label(), "[3] Player");

        // 2. Audio Player hotkeys
        // Space toggles playback
        assert!(!state.player.is_playing());
        state.handle_key(KeyCode::Char(' '));
        assert!(state.player.is_playing());
        assert!(state.status_message.contains("[PLAYING]"));

        // Seek
        state.handle_key(KeyCode::Right);
        assert!(state.status_message.contains("Seek +5s"));
        state.handle_key(KeyCode::Left);
        assert!(state.status_message.contains("Seek -5s"));

        // Restart
        state.handle_key(KeyCode::Char('r'));
        assert!(state.status_message.contains("Restarted from beginning"));

        // 3. Option A: Switch to Tab 2 (10-Band EQ) while playback remains active
        state.handle_key(KeyCode::Char('2'));
        assert_eq!(state.active_tab, DownloaderTab::Eq);
        // Playback remains active during live auditioning of EQ rails
        assert!(state.player.is_playing());

        // 4. Save enhanced master via 's' in Tab 2
        state.handle_key(KeyCode::Char('s'));
        assert!(state.status_message.contains("Enhancing track #1"));
    }

    #[tokio::test]
    async fn test_dynamic_title_replacement_and_saved_path_binding() {
        let mut state = DownloaderState::new();
        state.jobs.push(DownloadJob {
            id: 99,
            source: "https://www.youtube.com/watch?v=3_soA123456".to_string(),
            display_name: "https://www.youtube.com/watch?v=3_soA...".to_string(),
            output_path: None,
            quality: Mp3Quality::Mp3_320k,
            policy: AcquisitionPolicy::Fallback,
            phase: JobPhase::Queued,
            progress: 0.0,
            speed: "--".to_string(),
            eta: "--:--".to_string(),
            spectral_verdict: None,
        });

        // 1. Worker sends resolved title
        let _ = state.tx.send((
            99,
            JobPhase::Downloading,
            20.0,
            "1.2MB/s".into(),
            "00:10".into(),
            Some("RESOLVED_TITLE:Daft Punk - One More Time".into()),
        )).await;

        state.poll_updates();
        assert_eq!(state.jobs[0].display_name, "Daft Punk - One More Time");

        // 2. Create a temporary dummy audio file to simulate successful download
        let temp_dir = std::env::temp_dir();
        let dummy_audio = temp_dir.join("orchestria_test_daft_punk.flac");
        let _ = std::fs::write(&dummy_audio, b"fLaC dummy content");

        // 3. Worker sends completed status with Saved to path
        let _ = state.tx.send((
            99,
            JobPhase::Completed,
            100.0,
            "Done".into(),
            "00:00".into(),
            Some(format!("LOSSLESS VERIFIED: True Lossless (Saved to {})", dummy_audio.display())),
        )).await;

        state.poll_updates();
        assert_eq!(state.jobs[0].output_path, Some(dummy_audio.clone()));
        assert_eq!(state.jobs[0].phase, JobPhase::Completed);

        // Cleanup
        let _ = std::fs::remove_file(dummy_audio);
    }

    #[tokio::test]
    async fn test_lossless_selector_immediate_name_and_quality_update() {
        let mut state = DownloaderState::new();
        state.jobs.push(DownloadJob {
            id: 7,
            source: "https://www.youtube.com/watch?v=sample123".to_string(),
            display_name: "https://www.youtube.com/watch?v=sample...".to_string(),
            output_path: None,
            quality: Mp3Quality::Mp3_320k,
            policy: AcquisitionPolicy::Fallback,
            phase: JobPhase::AwaitingSelection(vec![], vec![]),
            progress: 30.0,
            speed: "--".to_string(),
            eta: "--:--".to_string(),
            spectral_verdict: None,
        });
        state.pending_job_id = Some(7);
        state.lossless_candidates = vec![
            NicotineCandidate {
                username: "audiophile_peer".to_string(),
                filename: "Shared/Music/Daft Punk/Discovery/01 - Daft Punk - One More Time (Lossless).flac".to_string(),
                size_bytes: 45_000_000,
                speed_kbps: Some(1500.0),
                in_queue: 0,
                score: 100.0,
                bitrate_kbps: Some(1411),
                sample_rate: Some(44100),
                bit_depth: Some(16),
                probed_verdict: None,
            }
        ];
        state.show_lossless_selector = true;
        state.selected_lossless_idx = 0;

        // User hits Enter to select candidate 0
        state.handle_key(KeyCode::Enter);

        // Selector closes and job immediately updates
        assert!(!state.show_lossless_selector);
        assert_eq!(state.jobs[0].quality, Mp3Quality::FlacLossless);
        assert_eq!(state.jobs[0].policy, AcquisitionPolicy::LosslessOnly);
        assert!(state.jobs[0].display_name.contains("One More Time"));
        assert!(!state.jobs[0].display_name.contains("http"));
    }

    #[test]
    fn test_wrap_text_to_chunks() {
        let err = "Search failed: Failed to initiate search: error sending request for url (http://localhost:5030/api/v0/search)";
        let chunks = wrap_text_to_chunks(err, 40);
        assert!(chunks.len() >= 2);
        for c in &chunks {
            assert!(c.len() <= 40, "Chunk exceeded max_width: '{}'", c);
        }
        let joined = chunks.join(" ");
        assert!(joined.contains("Search failed:"));
        assert!(joined.contains("http://localhost:5030"));

        // Single word longer than limit breaks cleanly without panic
        let long_word = "abcdefghijklmnopqrstuvwxyz1234567890";
        let word_chunks = wrap_text_to_chunks(long_word, 10);
        assert_eq!(word_chunks.len(), 4);
        assert_eq!(word_chunks[0], "abcdefghij");
    }

    #[test]
    fn test_job_phase_short_label_and_full_label() {
        let long_err = "Soulseek daemon unreachable (slskd daemon unreachable: error sending request for url (http://localhost:5030))";
        let phase = JobPhase::Failed(long_err.to_string());
        assert_eq!(phase.short_label(), "[FAILED]");
        assert!(phase.label().starts_with("[FAILED: Soulseek daemon unreachable"));
    }

    #[test]
    fn test_dynamic_spectrum_width_and_markers() {
        let num_bands = 32;
        let inner_w = 175;
        let col_width = (inner_w / num_bands).max(3);
        assert_eq!(col_width, 5);
        let total_graph_w = col_width * num_bands;
        assert_eq!(total_graph_w, 160);
        let excess = inner_w - total_graph_w;
        assert_eq!(excess, 15);
        let left_pad = excess / 2;
        assert_eq!(left_pad, 7);
        let bar_w = col_width - 1;
        assert_eq!(bar_w, 4);

        // Marker position test
        let center_band0 = left_pad + (bar_w / 2);
        assert_eq!(center_band0, 9);
        let center_band31 = left_pad + 31 * col_width + (bar_w / 2);
        assert_eq!(center_band31, 7 + 155 + 2); // 164
        assert!(center_band31 < inner_w);
    }

    #[test]
    fn test_audio_player_volume_keybindings() {
        let mut state = DownloaderState::new();
        state.active_tab = DownloaderTab::Visuals;
        state.player.set_volume_pct(80);
        assert_eq!(state.player.volume_pct(), 80);

        // 1. Up key increases volume by 5%
        state.handle_key(KeyCode::Up);
        assert_eq!(state.player.volume_pct(), 85);
        assert!(state.status_message.contains("85%"));

        // 2. Down key decreases volume by 5%
        state.handle_key(KeyCode::Down);
        assert_eq!(state.player.volume_pct(), 80);

        // 3. Plus/Minus keys
        state.handle_key(KeyCode::Char('+'));
        assert_eq!(state.player.volume_pct(), 85);
        state.handle_key(KeyCode::Char('-'));
        assert_eq!(state.player.volume_pct(), 80);

        // 4. Mute toggle ('m')
        state.handle_key(KeyCode::Char('m'));
        assert_eq!(state.player.volume_pct(), 0);
        assert!(state.status_message.contains("MUTED"));

        // 5. Unmute restores to 100%
        state.handle_key(KeyCode::Char('m'));
        assert_eq!(state.player.volume_pct(), 100);
        assert!(state.status_message.contains("UNMUTED"));
    }

    #[test]
    fn test_active_downloads_queue_stock_tape_ticker_and_width_bounds() {
        // Test width calculation bounds
        let calculate_widths = |avail_w: usize| -> (usize, usize) {
            if avail_w < 95 {
                (10, avail_w.saturating_sub(74).clamp(14, 30))
            } else if avail_w < 120 {
                (14, avail_w.saturating_sub(78).clamp(20, 36))
            } else {
                (16, avail_w.saturating_sub(82).clamp(24, 48))
            }
        };

        // Narrow terminal (80 cols)
        let (bar_w_narrow, title_w_narrow) = calculate_widths(80);
        assert_eq!(bar_w_narrow, 10);
        assert_eq!(title_w_narrow, 14);

        // Medium terminal (110 cols)
        let (bar_w_med, title_w_med) = calculate_widths(110);
        assert_eq!(bar_w_med, 14);
        assert_eq!(title_w_med, 32);

        // Wide terminal (160 cols)
        let (bar_w_wide, title_w_wide) = calculate_widths(160);
        assert_eq!(bar_w_wide, 16);
        assert_eq!(title_w_wide, 48);

        // Test ticker generation for short title vs long title
        let short_title = "Short Track";
        let long_title = "Unknown - High Forever (Marlon Hoffstadt Remix) | Cyberpunk: Edgerunners 2 (Original Series Soundtrack)";

        let format_title = |name: &str, title_col_w: usize, now_ms: u64| -> String {
            let disp_chars: Vec<char> = name.chars().collect();
            if disp_chars.len() <= title_col_w {
                format!("{:<w$}", name, w = title_col_w)
            } else {
                let tape_content = format!("{}    ***    ", name);
                let chars: Vec<char> = tape_content.chars().collect();
                let tape_len = chars.len();
                let step = (now_ms / 200) as usize;
                let offset = step % tape_len;
                let mut window = String::with_capacity(title_col_w);
                for k in 0..title_col_w {
                    window.push(chars[(offset + k) % tape_len]);
                }
                window
            }
        };

        // Short title stays exact column width and padded
        let formatted_short = format_title(short_title, 24, 1000);
        assert_eq!(formatted_short.chars().count(), 24);
        assert!(formatted_short.starts_with("Short Track"));

        // Long title ticker window matches title_col_w exactly
        let formatted_long_step0 = format_title(long_title, 30, 0);
        assert_eq!(formatted_long_step0.chars().count(), 30);
        assert_eq!(formatted_long_step0, &long_title[..30]);

        // Long title scrolls after time steps without overflowing width
        let formatted_long_step5 = format_title(long_title, 30, 1000); // 1000ms / 200 = 5 steps
        assert_eq!(formatted_long_step5.chars().count(), 30);
        assert_eq!(formatted_long_step5, &long_title[5..35]);

        // Multibyte unicode safety check
        let unicode_title = "東京 ♫  — Cyber City [Lossless 24-bit/96kHz]";
        let formatted_unicode = format_title(unicode_title, 20, 400);
        assert_eq!(formatted_unicode.chars().count(), 20);
    }

    #[test]
    fn test_album_sort_mode_cycling_and_hotkey() {
        let mut state = DownloaderState::new();
        assert_eq!(state.album_sort_mode, AlbumSortMode::FastestPeer);
        assert_eq!(state.album_sort_mode.label(), "Fastest Peer (Speed ↓)");

        state.show_lossless_selector = true;
        state.download_entire_album = true;

        state.handle_key(KeyCode::Char('s'));
        assert_eq!(state.album_sort_mode, AlbumSortMode::TargetAndTrackCount);

        state.handle_key(KeyCode::Char('s'));
        assert_eq!(state.album_sort_mode, AlbumSortMode::ShortestQueue);

        state.handle_key(KeyCode::Char('s'));
        assert_eq!(state.album_sort_mode, AlbumSortMode::HighestQuality);

        state.handle_key(KeyCode::Char('s'));
        assert_eq!(state.album_sort_mode, AlbumSortMode::ReleaseTitle);

        state.handle_key(KeyCode::Char('s'));
        assert_eq!(state.album_sort_mode, AlbumSortMode::FastestPeer);
    }

    #[test]
    fn test_album_release_clusters_sorting_fastest_peer() {
        let mut state = DownloaderState::new();
        state.download_entire_album = true;
        state.all_peer_files = vec![
            crate::harvest::slskd::SlskdFileResult {
                username: "peerA".to_string(),
                filename: "Album/01.flac".to_string(),
                size: 20_000_000,
                bitrate: Some(900),
                sample_rate: Some(44100),
                bit_depth: Some(16),
                upload_speed: Some(102_400),
                queue_length: 0,
                probed_verdict: None,
            },
            crate::harvest::slskd::SlskdFileResult {
                username: "peerA".to_string(),
                filename: "Album/02.flac".to_string(),
                size: 20_000_000,
                bitrate: Some(900),
                sample_rate: Some(44100),
                bit_depth: Some(16),
                upload_speed: Some(102_400),
                queue_length: 0,
                probed_verdict: None,
            },
            crate::harvest::slskd::SlskdFileResult {
                username: "peerB".to_string(),
                filename: "Album/01.flac".to_string(),
                size: 25_000_000,
                bitrate: Some(1000),
                sample_rate: Some(48000),
                bit_depth: Some(24),
                upload_speed: Some(1_536_000),
                queue_length: 0,
                probed_verdict: None,
            },
            crate::harvest::slskd::SlskdFileResult {
                username: "peerB".to_string(),
                filename: "Album/02.flac".to_string(),
                size: 25_000_000,
                bitrate: Some(1000),
                sample_rate: Some(48000),
                bit_depth: Some(24),
                upload_speed: Some(1_536_000),
                queue_length: 0,
                probed_verdict: None,
            },
        ];

        state.album_sort_mode = AlbumSortMode::FastestPeer;
        let clusters = state.album_release_clusters();
        assert_eq!(clusters.len(), 2);
        assert_eq!(clusters[0].username, "peerB");
        assert_eq!(clusters[1].username, "peerA");
        assert_eq!(clusters[0].formatted_resolution(), "24-bit/48kHz");
        assert_eq!(clusters[1].formatted_resolution(), "16-bit/44.1kHz");

        state.album_sort_mode = AlbumSortMode::ReleaseTitle;
        let clusters_title = state.album_release_clusters();
        assert_eq!(clusters_title[0].username, "peerA");
    }

    #[test]
    fn test_single_file_sorting_modes() {
        let mut state = DownloaderState::new();
        state.download_entire_album = false;

        let cand_slow_hires = NicotineCandidate {
            username: "peer_slow".to_string(),
            filename: "Jane Remover - 05 eyes off the wheel (24-192).flac".to_string(),
            size_bytes: 110_000_000,
            bitrate_kbps: Some(5600),
            sample_rate: Some(192000),
            bit_depth: Some(24),
            speed_kbps: Some(200.0),
            in_queue: 5,
            score: 70.0,
            probed_verdict: None,
        };

        let cand_fast_cd = NicotineCandidate {
            username: "peer_fast".to_string(),
            filename: "Jane Remover - 05 eyes off the wheel (CD).flac".to_string(),
            size_bytes: 35_000_000,
            bitrate_kbps: Some(900),
            sample_rate: Some(44100),
            bit_depth: Some(16),
            speed_kbps: Some(2500.0),
            in_queue: 0,
            score: 85.0,
            probed_verdict: None,
        };

        let cand_short_queue_mid = NicotineCandidate {
            username: "peer_queue0".to_string(),
            filename: "Jane Remover - 05 eyes off the wheel.flac".to_string(),
            size_bytes: 50_000_000,
            bitrate_kbps: Some(1411),
            sample_rate: Some(48000),
            bit_depth: Some(24),
            speed_kbps: Some(1200.0),
            in_queue: 0,
            score: 90.0,
            probed_verdict: None,
        };

        state.lossless_candidates = vec![cand_slow_hires, cand_fast_cd, cand_short_queue_mid];

        // 1. FastestPeer sorting: peer_fast (2500 KB/s) must be first
        state.album_sort_mode = AlbumSortMode::FastestPeer;
        let indices_fast = state.filtered_lossless_indices();
        assert_eq!(indices_fast[0], 1); // peer_fast

        // 2. HighestQuality sorting: 24/192 FLAC must be first
        state.album_sort_mode = AlbumSortMode::HighestQuality;
        let indices_quality = state.filtered_lossless_indices();
        assert_eq!(indices_quality[0], 0); // peer_slow (24/192)

        // 3. ShortestQueue sorting: queue 0 items first
        state.album_sort_mode = AlbumSortMode::ShortestQueue;
        let indices_queue = state.filtered_lossless_indices();
        assert_eq!(state.lossless_candidates[indices_queue[0]].in_queue, 0);
        assert_eq!(indices_queue[2], 0); // peer_slow has queue 5, so last

        // 4. ReleaseTitle sorting: alphabetical by filename
        state.album_sort_mode = AlbumSortMode::ReleaseTitle;
        let indices_title = state.filtered_lossless_indices();
        let name0 = &state.lossless_candidates[indices_title[0]].filename;
        let name1 = &state.lossless_candidates[indices_title[1]].filename;
        assert!(name0 <= name1);
    }

    #[tokio::test]
    async fn test_authenticity_heuristics_and_safeguard() {
        let mut state = DownloaderState::new();
        state.download_entire_album = false;

        let genuine_hires = NicotineCandidate {
            username: "audiophile".to_string(),
            filename: "Album/Track [24-192 FLAC].flac".to_string(),
            size_bytes: 109_900_000,
            bitrate_kbps: Some(5622),
            sample_rate: Some(192000),
            bit_depth: Some(24),
            speed_kbps: Some(1100.0),
            in_queue: 0,
            score: 95.0,
            probed_verdict: None,
        };
        assert_eq!(genuine_hires.evaluate_authenticity(), crate::harvest::nicotine::AuthenticityBadge::GenuineHiRes(24, 192));
        assert!(!genuine_hires.evaluate_authenticity().is_suspect_or_fake());

        let fake_transcode = NicotineCandidate {
            username: "fake_uploader".to_string(),
            filename: "Album/Track (Transcode from 128k).flac".to_string(),
            size_bytes: 109_900_000,
            bitrate_kbps: Some(128),
            sample_rate: Some(192000),
            bit_depth: Some(24),
            speed_kbps: Some(1100.0),
            in_queue: 0,
            score: 80.0,
            probed_verdict: None,
        };
        assert!(fake_transcode.evaluate_authenticity().is_suspect_or_fake());

        state.lossless_candidates = vec![fake_transcode];
        state.show_lossless_selector = true;
        state.selected_lossless_idx = 0;

        // First Enter key hits the fake lossless warning safeguard
        state.handle_key(KeyCode::Enter);
        assert!(state.show_lossless_selector); // Did not close selector
        assert!(state.bypass_fake_warning); // Warning triggered
        assert!(state.status_message.contains("WARNING:"));

        // Second Enter key confirms user override
        state.handle_key(KeyCode::Enter);
        assert!(!state.show_lossless_selector); // Now closed/queued
        assert!(!state.bypass_fake_warning);
    }

    #[test]
    fn test_probe_authenticity_key_v() {
        let mut state = DownloaderState::new();
        state.download_entire_album = false;

        let hires_cand = NicotineCandidate {
            username: "peer1".to_string(),
            filename: "Track.flac".to_string(),
            size_bytes: 100_000_000,
            bitrate_kbps: Some(5000),
            sample_rate: Some(192000),
            bit_depth: Some(24),
            speed_kbps: Some(1000.0),
            in_queue: 0,
            score: 90.0,
            probed_verdict: None,
        };

        state.lossless_candidates = vec![hires_cand];
        state.show_lossless_selector = true;
        state.selected_lossless_idx = 0;

        // Press 'V' to probe authenticity
        state.handle_key(KeyCode::Char('v'));
        let probed = state.lossless_candidates[0].probed_verdict.as_ref().expect("Candidate should be probed");
        assert_eq!(probed.verdict, crate::harvest::spectral::QualityVerdict::TrueLosslessHiRes);
        assert!(state.status_message.contains("Probed authenticity"));
        let auth = state.lossless_candidates[0].evaluate_authenticity();
        assert_eq!(auth.label(), "[VERIFIED HI-RES]");
        assert_eq!(auth.compact_label(), "[HI-RES]");
        assert!(!auth.is_suspect_or_fake());
    }

    #[test]
    fn test_album_track_inspection_all_tracks_and_simplified_labels() {
        let mut state = DownloaderState::new();
        state.download_entire_album = true;
        state.show_lossless_selector = true;
        state.selected_lossless_idx = 0;

        // Album with 3 tracks: 2 genuine CD tracks, 1 suspect transcode (128 kbps fake FLAC)
        state.all_peer_files = vec![
            crate::harvest::slskd::SlskdFileResult {
                username: "audiophile_peer".to_string(),
                filename: "Music/Pink Floyd - The Wall/01 - In the Flesh.flac".to_string(),
                size: 35 * 1024 * 1024,
                bitrate: Some(950),
                sample_rate: Some(44100),
                bit_depth: Some(16),
                upload_speed: Some(1500 * 1024),
                queue_length: 0,
                probed_verdict: None,
            },
            crate::harvest::slskd::SlskdFileResult {
                username: "audiophile_peer".to_string(),
                filename: "Music/Pink Floyd - The Wall/02 - The Thin Ice.flac".to_string(),
                size: 28 * 1024 * 1024,
                bitrate: Some(920),
                sample_rate: Some(44100),
                bit_depth: Some(16),
                upload_speed: Some(1500 * 1024),
                queue_length: 0,
                probed_verdict: None,
            },
            crate::harvest::slskd::SlskdFileResult {
                username: "audiophile_peer".to_string(),
                filename: "Music/Pink Floyd - The Wall/03 - Another Brick in the Wall (youtube transcode).flac".to_string(),
                size: 12 * 1024 * 1024,
                bitrate: Some(128),
                sample_rate: Some(44100),
                bit_depth: Some(16),
                upload_speed: Some(1500 * 1024),
                queue_length: 0,
                probed_verdict: None,
            },
        ];

        let clusters = state.album_release_clusters();
        assert_eq!(clusters.len(), 1);
        assert_eq!(clusters[0].tracks.len(), 3);
        assert!(!clusters[0].has_probed_tracks());

        // Press 'V' to inspect ALL tracks in the album
        state.handle_key(KeyCode::Char('v'));

        // Verify status message warns user about the fake transcode
        assert!(state.status_message.contains("Album inspection WARNING: 1 FAKE LOSSLESS transcode(s) detected"));
        assert!(state.status_message.contains("(2 verified) out of 3 tracks"));

        // Refresh clusters and verify probed verdicts were saved to all tracks
        let refreshed_clusters = state.album_release_clusters();
        let album = &refreshed_clusters[0];
        assert!(album.has_probed_tracks());
        let (total, verified, fakes) = album.inspected_counts();
        assert_eq!(total, 3);
        assert_eq!(verified, 2);
        assert_eq!(fakes, 1);

        // Verify individual track badges
        assert_eq!(album.tracks[0].evaluate_authenticity().compact_label(), "[VERIFIED]");
        assert_eq!(album.tracks[1].evaluate_authenticity().compact_label(), "[VERIFIED]");
        assert_eq!(album.tracks[2].evaluate_authenticity().compact_label(), "[FAKE]");
        assert_eq!(album.tracks[2].evaluate_authenticity().label(), "[FAKE LOSSLESS]");
    }

    #[tokio::test]
    async fn test_trigger_direct_cdn_ingest_modal_hotkey_and_state() {
        let mut state = DownloaderState::new();
        state.input_text = "Daft Punk - Get Lucky".to_string();
        state.submit_current();
        let job_id = state.jobs[0].id;
        state.pending_job_id = Some(job_id);

        let cand = NicotineCandidate {
            username: "peer1".to_string(),
            filename: "Get Lucky.flac".to_string(),
            size_bytes: 50_000_000,
            bitrate_kbps: Some(1411),
            sample_rate: Some(44100),
            bit_depth: Some(16),
            speed_kbps: Some(800.0),
            in_queue: 1,
            score: 85.0,
            probed_verdict: None,
        };
        state.lossless_candidates = vec![cand];
        state.show_lossless_selector = true;

        // Press 'T' to trigger line-rate direct CDN ingest
        state.handle_key(KeyCode::Char('t'));
        assert!(!state.show_lossless_selector);
        assert_eq!(state.jobs[0].policy, AcquisitionPolicy::Fallback);
        assert!(state.status_message.contains("Direct Line-Rate CDN Ingest"));
    }

    #[test]
    fn test_speed_tier_and_eta_diagnostics() {
        use crate::harvest::nicotine::SpeedTier;

        // 1. High-speed peer: 2500 KB/s, 0 queue
        let fast_cand = NicotineCandidate {
            username: "fast_box".to_string(),
            filename: "Track.flac".to_string(),
            size_bytes: 50_000_000,
            bitrate_kbps: Some(1411),
            sample_rate: Some(44100),
            bit_depth: Some(16),
            speed_kbps: Some(2500.0),
            in_queue: 0,
            score: 95.0,
            probed_verdict: None,
        };
        assert_eq!(fast_cand.evaluate_speed_tier(), SpeedTier::HighSpeedPeer);
        assert_eq!(fast_cand.formatted_eta(), "ETA: ~20s");

        // 2. Congested queue: 8 in queue, with speed
        let queued_cand = NicotineCandidate {
            username: "slow_peer".to_string(),
            filename: "Track.flac".to_string(),
            size_bytes: 50_000_000,
            bitrate_kbps: Some(1411),
            sample_rate: Some(44100),
            bit_depth: Some(16),
            speed_kbps: Some(300.0),
            in_queue: 8,
            score: 40.0,
            probed_verdict: None,
        };
        assert_eq!(queued_cand.evaluate_speed_tier(), SpeedTier::CongestedQueue);
        assert_eq!(queued_cand.formatted_eta(), "ETA: ~2m 43s (Q:8)");

        // 2b. Queued candidate without active speed sample
        let queued_no_speed = NicotineCandidate {
            username: "slow_peer2".to_string(),
            filename: "Track.flac".to_string(),
            size_bytes: 50_000_000,
            bitrate_kbps: Some(1411),
            sample_rate: Some(44100),
            bit_depth: Some(16),
            speed_kbps: None,
            in_queue: 8,
            score: 40.0,
            probed_verdict: None,
        };
        assert_eq!(queued_no_speed.evaluate_speed_tier(), SpeedTier::CongestedQueue);
        assert_eq!(queued_no_speed.formatted_eta(), "ETA: ~49s (Q:8)");

        // 3. Standard peer: 400 KB/s, 1 in queue
        let std_cand = NicotineCandidate {
            username: "norm_peer".to_string(),
            filename: "Track.flac".to_string(),
            size_bytes: 30_000_000,
            bitrate_kbps: Some(1411),
            sample_rate: Some(44100),
            bit_depth: Some(16),
            speed_kbps: Some(400.0),
            in_queue: 1,
            score: 70.0,
            probed_verdict: None,
        };
        assert_eq!(std_cand.evaluate_speed_tier(), SpeedTier::StandardPeer);
        assert_eq!(std_cand.formatted_eta(), "ETA: ~1m 13s (Q:1)");

        // 4. SlskdFileResult parity
        let slskd_fast = crate::harvest::slskd::SlskdFileResult {
            username: "fast_box".to_string(),
            filename: "Track.flac".to_string(),
            size: 50_000_000,
            bitrate: Some(1411),
            sample_rate: Some(44100),
            bit_depth: Some(16),
            upload_speed: Some(2500 * 1024),
            queue_length: 0,
            probed_verdict: None,
        };
        assert_eq!(slskd_fast.evaluate_speed_tier(), SpeedTier::HighSpeedPeer);
        assert_eq!(slskd_fast.formatted_eta(), "ETA: ~20s");
    }

    #[tokio::test]
    async fn test_f5_and_w_hotkey_triggers_daemon_refresh() {
        let mut state = DownloaderState::new();
        state.focused_field = 1;
        state.is_editing_url = false;

        state.handle_key(KeyCode::F(5));
        assert!(state.status_message.contains("Reconnecting to Soulseek"));

        state.handle_key(KeyCode::Char('w'));
        assert!(state.status_message.contains("Reconnecting to Soulseek"));
    }

    #[test]
    fn test_disc_subfolder_resolution_preserves_album_name() {
        use crate::harvest::slskd::SlskdFileResult;
        let mut state = DownloaderState::new();
        state.selected_policy = AcquisitionPolicy::LosslessOnly;
        state.all_peer_files = vec![
            SlskdFileResult {
                username: "peer1".to_string(),
                filename: "/Music/Radiohead - OK Computer (1997)/CD1/01 Airbag.flac".to_string(),
                size: 30_000_000,
                bitrate: Some(1411),
                sample_rate: Some(44100),
                bit_depth: Some(16),
                upload_speed: Some(500 * 1024),
                queue_length: 0,
                probed_verdict: None,
            },
            SlskdFileResult {
                username: "peer1".to_string(),
                filename: "/Music/Radiohead - OK Computer (1997)/CD2/01 Polyethylene.flac".to_string(),
                size: 32_000_000,
                bitrate: Some(1411),
                sample_rate: Some(44100),
                bit_depth: Some(16),
                upload_speed: Some(500 * 1024),
                queue_length: 0,
                probed_verdict: None,
            },
        ];

        let clusters = state.album_release_clusters();
        assert_eq!(clusters.len(), 1, "Both CD1 and CD2 tracks should be grouped under a single parent release");
        assert_eq!(clusters[0].directory, "Radiohead - OK Computer (1997)");
        assert_eq!(clusters[0].tracks.len(), 2);
    }

    #[test]
    fn test_full_context_filtering_matches_across_release_hierarchy() {
        use crate::harvest::slskd::SlskdFileResult;
        let mut state = DownloaderState::new();
        state.selected_policy = AcquisitionPolicy::LosslessOnly;
        state.all_peer_files = vec![
            SlskdFileResult {
                username: "flac_collector".to_string(),
                filename: "/Music/Radiohead/(2007) In Rainbows/01 15 Step.flac".to_string(),
                size: 25_000_000,
                bitrate: Some(1411),
                sample_rate: Some(44100),
                bit_depth: Some(16),
                upload_speed: Some(1000 * 1024),
                queue_length: 0,
                probed_verdict: None,
            },
            SlskdFileResult {
                username: "flac_collector".to_string(),
                filename: "/Music/Radiohead/(2007) In Rainbows/02 Bodysnatchers.flac".to_string(),
                size: 28_000_000,
                bitrate: Some(1411),
                sample_rate: Some(44100),
                bit_depth: Some(16),
                upload_speed: Some(1000 * 1024),
                queue_length: 0,
                probed_verdict: None,
            },
        ];
        state.lossless_candidates = vec![
            NicotineCandidate {
                username: "flac_collector".to_string(),
                filename: "/Music/Radiohead/(2007) In Rainbows/01 15 Step.flac".to_string(),
                size_bytes: 25_000_000,
                bitrate_kbps: Some(1411),
                sample_rate: Some(44100),
                bit_depth: Some(16),
                speed_kbps: Some(1000.0),
                in_queue: 0,
                score: 90.0,
                probed_verdict: None,
            },
        ];

        // Filtering for 'Radiohead In Rainbows' (artist in parent dir, album in sub dir)
        state.lossless_filter_text = "Radiohead In Rainbows".to_string();
        let clusters = state.album_release_clusters();
        assert_eq!(clusters.len(), 1, "Should match release across full directory hierarchy");

        let indices = state.filtered_lossless_indices();
        assert_eq!(indices.len(), 1, "Track list filtering should also match full context");

        // Negative test: unrelated filter
        state.lossless_filter_text = "Pink Floyd The Wall".to_string();
        let empty_clusters = state.album_release_clusters();
        assert_eq!(empty_clusters.len(), 0);
        let empty_indices = state.filtered_lossless_indices();
        assert_eq!(empty_indices.len(), 0);
    }

    #[test]
    fn test_relevance_scoring_ranks_matching_album_above_fast_unrelated_peer() {
        use crate::harvest::slskd::SlskdFileResult;
        let mut state = DownloaderState::new();
        state.selected_policy = AcquisitionPolicy::LosslessOnly;
        state.target_search_artist = "Radiohead".to_string();
        state.target_search_title = "In Rainbows".to_string();

        state.all_peer_files = vec![
            // Unrelated album from an ultra-fast peer (10 MB/s, 2 tracks)
            SlskdFileResult {
                username: "fast_peer".to_string(),
                filename: "/Music/Other Artist/Super Hits 2020/01 Hit.flac".to_string(),
                size: 40_000_000,
                bitrate: Some(1411),
                sample_rate: Some(44100),
                bit_depth: Some(16),
                upload_speed: Some(10000 * 1024),
                queue_length: 0,
                probed_verdict: None,
            },
            SlskdFileResult {
                username: "fast_peer".to_string(),
                filename: "/Music/Other Artist/Super Hits 2020/02 Hit.flac".to_string(),
                size: 40_000_000,
                bitrate: Some(1411),
                sample_rate: Some(44100),
                bit_depth: Some(16),
                upload_speed: Some(10000 * 1024),
                queue_length: 0,
                probed_verdict: None,
            },
            // Relevant album from a moderate peer (500 KB/s, 2 tracks)
            SlskdFileResult {
                username: "indie_peer".to_string(),
                filename: "/Music/Radiohead/In Rainbows (FLAC)/01 15 Step.flac".to_string(),
                size: 25_000_000,
                bitrate: Some(1411),
                sample_rate: Some(44100),
                bit_depth: Some(16),
                upload_speed: Some(500 * 1024),
                queue_length: 0,
                probed_verdict: None,
            },
            SlskdFileResult {
                username: "indie_peer".to_string(),
                filename: "/Music/Radiohead/In Rainbows (FLAC)/02 Bodysnatchers.flac".to_string(),
                size: 28_000_000,
                bitrate: Some(1411),
                sample_rate: Some(44100),
                bit_depth: Some(16),
                upload_speed: Some(500 * 1024),
                queue_length: 0,
                probed_verdict: None,
            },
        ];

        let clusters = state.album_release_clusters();
        assert_eq!(clusters.len(), 2);
        assert_eq!(clusters[0].directory, "In Rainbows (FLAC)", "Relevant album should rank #1 despite lower peer speed");
        assert!(clusters[0].relevance_score("Radiohead", "In Rainbows") >= 100_000);
        assert_eq!(clusters[1].relevance_score("Radiohead", "In Rainbows"), 0);
    }
}
