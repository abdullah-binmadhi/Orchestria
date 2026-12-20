//! Workstation 4: Cloud Streaming Hub & Universal Music Player
//!
//! Provides a unified music player for Spotify, Apple Music, YouTube Music,
//! and freeform search queries, streaming audio via high-bitrate Opus streams,
//! persisting user-calibrated volume levels, and routing audio through Orchestria's
//! 16-module mastering DSP rack and real-time spectrum telemetry engine.


mod input;
mod modals;
mod render;
mod worker;

#[cfg(test)]
mod tests;

use crate::dsp::player::TrackPlayer;
use crate::harvest::library_sync::{
    DividerPlatformPriority, DividerSubSort, LibrarySyncEngine, LinkedAccountsConfig,
    PlatformColorMode, TrackSortMode,
};
use crate::harvest::playlist_parser::StreamingService;
use crate::harvest::stream_resolver::AudioQualityTier;
use crate::ui::account_modal::AccountSyncModal;
use ratatui::layout::Rect;
use ratatui::widgets::ListState;
use std::path::PathBuf;
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::Arc;
use std::time::Instant;

fn char_display_width(c: char) -> usize {
    if c >= '\u{1100}' && (
        (c >= '\u{1100}' && c <= '\u{115f}') ||
        (c >= '\u{2e80}' && c <= '\u{a4cf}') ||
        (c >= '\u{ac00}' && c <= '\u{d7a3}') ||
        (c >= '\u{f900}' && c <= '\u{faff}') ||
        (c >= '\u{fe10}' && c <= '\u{fe19}') ||
        (c >= '\u{fe30}' && c <= '\u{fe6f}') ||
        (c >= '\u{ff00}' && c <= '\u{ff60}') ||
        (c >= '\u{ffe0}' && c <= '\u{ffe6}') ||
        (c >= '\u{20000}' && c <= '\u{2fffd}') ||
        (c >= '\u{30000}' && c <= '\u{3fffd}')
    ) {
        2
    } else {
        1
    }
}

pub fn unicode_display_width(s: &str) -> usize {
    s.chars().map(char_display_width).sum()
}

pub fn truncate_display_str(s: &str, max_w: usize) -> String {
    let mut total_w = 0;
    let mut out = String::new();
    for c in s.chars() {
        let cw = char_display_width(c);
        if total_w + cw > max_w {
            if max_w > 1 && !out.is_empty() {
                let mut trimmed = out.clone();
                while unicode_display_width(&trimmed) + 1 > max_w && !trimmed.is_empty() {
                    trimmed.pop();
                }
                trimmed.push('…');
                return trimmed;
            }
            break;
        }
        total_w += cw;
        out.push(c);
    }
    out
}

pub fn pad_display_str(s: &str, target_w: usize) -> String {
    let w = unicode_display_width(s);
    if w >= target_w {
        truncate_display_str(s, target_w)
    } else {
        let mut res = s.to_string();
        res.push_str(&" ".repeat(target_w - w));
        res
    }
}


#[derive(Debug, Clone, PartialEq)]
pub enum StreamItemStatus {
    Queued,
    Resolving,
    Playing,
    Paused,
    Completed,
    Failed(String),
}

impl StreamItemStatus {
    pub fn label(&self) -> String {
        match self {
            StreamItemStatus::Queued => "[QUEUED]".to_string(),
            StreamItemStatus::Resolving => "[RESOLVING STREAM]".to_string(),
            StreamItemStatus::Playing => "[PLAYING ♫]".to_string(),
            StreamItemStatus::Paused => "[PAUSED]".to_string(),
            StreamItemStatus::Completed => "[FINISHED]".to_string(),
            StreamItemStatus::Failed(err) => format!("[ERR: {}]", err),
        }
    }
}

#[derive(Debug, Clone)]
pub struct StreamQueueItem {
    pub title: String,
    pub artist: String,
    pub album: String,
    pub duration_secs: Option<u32>,
    pub quality_tier: AudioQualityTier,
    pub service: StreamingService,
    pub source_query: String,
    pub status: StreamItemStatus,
    pub audio_file_path: Option<PathBuf>,
    pub library_name: String,
    pub added_order: u64,
}

#[derive(Debug, Clone, Default)]
pub struct DspTelemetryInfo {
    pub active_preset_name: String,
    pub target_curve: String,
    pub preamp_db: f32,
    pub tube_warmth: f32,
    pub spatial_width: f32,
    pub limiter_ceiling_db: f32,
    pub filter_count: usize,
    pub active_gear_model: String,
    pub is_bypassed: bool,
    pub active_effects_summary: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum NowPlayingVizMode {
    #[default]
    Wave,
    Bars,
    Mirror,
}

impl NowPlayingVizMode {
    pub fn label(self) -> &'static str {
        match self {
            NowPlayingVizMode::Wave => "Wave",
            NowPlayingVizMode::Bars => "Bars",
            NowPlayingVizMode::Mirror => "Mirror",
        }
    }

    pub fn next(self) -> Self {
        match self {
            NowPlayingVizMode::Wave => NowPlayingVizMode::Bars,
            NowPlayingVizMode::Bars => NowPlayingVizMode::Mirror,
            NowPlayingVizMode::Mirror => NowPlayingVizMode::Wave,
        }
    }
}

pub type StreamWorkerResult = Result<(u64, usize, PathBuf, AudioQualityTier, String), (u64, usize, String)>;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LoopMode {
    Off,
    Single,
    All,
}

impl LoopMode {
    pub fn label(&self) -> &'static str {
        match self {
            LoopMode::Off => "OFF",
            LoopMode::Single => "1 (REPEAT ONE)",
            LoopMode::All => "ALL (REPEAT QUEUE)",
        }
    }

    pub fn short_label(&self) -> &'static str {
        match self {
            LoopMode::Off => "Off",
            LoopMode::Single => "One",
            LoopMode::All => "All",
        }
    }

    pub fn next(&self) -> Self {
        match self {
            LoopMode::Off => LoopMode::Single,
            LoopMode::Single => LoopMode::All,
            LoopMode::All => LoopMode::Off,
        }
    }
}

#[derive(Debug, Clone, Default)]
pub struct StreamingHubHitboxes {
    pub search_bar: Rect,
    pub btn_paste_mode: Rect,
    pub btn_import_playlist: Rect,
    pub btn_saved_playlists: Rect,
    pub viz_area: Rect,
    pub btn_prev: Rect,
    pub btn_play_pause: Rect,
    pub btn_next: Rect,
    pub btn_shuffle: Rect,
    pub btn_loop: Rect,
    pub progress_bar: Rect,
    pub btn_vol_down: Rect,
    pub vol_bar: Rect,
    pub btn_vol_up: Rect,
    pub btn_preset_prev: Rect,
    pub btn_preset_next: Rect,
    pub btn_tune_eq: Rect,
    pub btn_toggle_bypass: Rect,
    pub btn_queue_sort: Rect,
    pub sort_modal_rect: Rect,
    pub sort_mode_rows: [Rect; 9],
    pub sort_platform_pills: [Rect; 3],
    pub sort_subsort_pills: [Rect; 6],
    pub sort_color_pills: [Rect; 3],
}

pub struct StreamingHubState {
    pub search_input: String,
    pub is_editing_search: bool,
    pub queue: Vec<StreamQueueItem>,
    pub selected_idx: usize,
    pub queue_list_state: ListState,
    pub player: Option<Arc<TrackPlayer>>,
    pub status_message: String,
    pub live_spectrum: [f32; 32],
    pub stream_tx: Sender<StreamWorkerResult>,
    pub stream_rx: Receiver<StreamWorkerResult>,
    pub playlist_scrape_tx: Sender<Result<(String, StreamingService, crate::harvest::playlist_parser::ParsedPlaylist), String>>,
    pub playlist_scrape_rx: Receiver<Result<(String, StreamingService, crate::harvest::playlist_parser::ParsedPlaylist), String>>,
    pub currently_playing_idx: Option<usize>,
    pub account_modal: AccountSyncModal,
    pub saved_playlists_modal: crate::ui::saved_playlists_modal::SavedPlaylistsModal,
    pub dsp_telemetry: DspTelemetryInfo,
    pub stream_request_id: u64,
    pub jump_input: String,
    pub loop_mode: LoopMode,
    pub shuffle: bool,
    pub shuffle_history: Vec<usize>,
    pub sort_mode: TrackSortMode,
    pub sort_modal_open: bool,
    pub sort_modal_selected_idx: usize,
    pub divider_platform_priority: DividerPlatformPriority,
    pub divider_sub_sort: DividerSubSort,
    pub platform_color_mode: PlatformColorMode,
    pub viz_mode: NowPlayingVizMode,
    pub viz_phase_rad: f32,
    pub viz_last_tick: Instant,
    pub queue_list_area: Rect,
    pub queue_row_rects: Vec<(Rect, usize)>,
    pub hitboxes: StreamingHubHitboxes,
}

impl Default for StreamingHubState {
    fn default() -> Self {
        Self::new()
    }
}

impl StreamingHubState {
    pub fn new() -> Self {
        Self::new_with_config(LinkedAccountsConfig::load(), AccountSyncModal::new())
    }

    pub fn new_clean() -> Self {
        Self::new_with_config(LinkedAccountsConfig::default(), AccountSyncModal::new_clean())
    }

    pub fn new_with_config(cfg: LinkedAccountsConfig, account_modal: AccountSyncModal) -> Self {
        let (stream_tx, stream_rx) = channel();
        let (playlist_scrape_tx, playlist_scrape_rx) = channel();
        Self {
            search_input: String::new(),
            is_editing_search: false,
            queue: Vec::new(),
            selected_idx: 0,
            queue_list_state: ListState::default(),
            player: None,
            status_message: "Stream ready. Paste any Spotify, Apple Music, or YouTube playlist link — no apps needed.".to_string(),
            live_spectrum: [-60.0; 32],
            stream_tx,
            stream_rx,
            playlist_scrape_tx,
            playlist_scrape_rx,
            currently_playing_idx: None,
            account_modal,
            saved_playlists_modal: crate::ui::saved_playlists_modal::SavedPlaylistsModal::new(),
            dsp_telemetry: DspTelemetryInfo::default(),
            stream_request_id: 0,
            jump_input: String::new(),
            loop_mode: LoopMode::Off,
            shuffle: false,
            shuffle_history: Vec::new(),
            sort_mode: TrackSortMode::LatestAdded,
            sort_modal_open: false,
            sort_modal_selected_idx: 0,
            divider_platform_priority: cfg.divider_platform_priority,
            divider_sub_sort: cfg.divider_sub_sort,
            platform_color_mode: cfg.platform_color_mode,
            viz_mode: NowPlayingVizMode::Wave,
            viz_phase_rad: 0.0,
            viz_last_tick: Instant::now(),
            queue_list_area: Rect::default(),
            queue_row_rects: Vec::new(),
            hitboxes: StreamingHubHitboxes::default(),
        }
    }

    pub fn cycle_viz_mode(&mut self) {
        self.viz_mode = self.viz_mode.next();
        self.status_message = format!("Visualizer style: {}", self.viz_mode.label());
    }

    /// Advances the visualizer animation phase strictly by real wall-clock time
    /// so rapid terminal redraws (e.g. mouse movement) can never speed up the animation.
    /// Clamps `dt` to 0.25s (safely above `idle_tick_rate = 200ms` so idle cadence never halves speed)
    /// and wraps modulo `TAU * 100.0` so harmonics like `phase * 0.7` stay phase-continuous.
    pub fn advance_viz_clock(&mut self, is_playing: bool) {
        let now = Instant::now();
        let dt = now.saturating_duration_since(self.viz_last_tick).as_secs_f32().min(0.25);
        self.viz_last_tick = now;
        let speed_rad_per_sec = if is_playing { 2.8 } else { 0.9 };
        self.viz_phase_rad = (self.viz_phase_rad + dt * speed_rad_per_sec) % (std::f32::consts::TAU * 100.0);
    }

    pub fn is_actively_playing(&self) -> bool {
        self.player.as_ref().map(|p| p.is_playing()).unwrap_or(false)
            || self
                .currently_playing_idx
                .and_then(|idx| self.queue.get(idx))
                .map(|item| matches!(item.status, StreamItemStatus::Playing | StreamItemStatus::Resolving))
                .unwrap_or(false)
    }

    pub fn toggle_sort_modal(&mut self) {
        if self.sort_modal_open {
            self.sort_modal_open = false;
            return;
        }
        let modes = [
            TrackSortMode::LatestAdded,
            TrackSortMode::OldestAdded,
            TrackSortMode::TitleAZ,
            TrackSortMode::TitleZA,
            TrackSortMode::ArtistAZ,
            TrackSortMode::ArtistZA,
            TrackSortMode::DurationShortest,
            TrackSortMode::DurationLongest,
            TrackSortMode::PlatformDividers,
        ];
        self.sort_modal_open = true;
        self.sort_modal_selected_idx = modes.iter().position(|&m| m == self.sort_mode).unwrap_or(0);
    }

    pub fn queue_row_at(&self, col: u16, row: u16) -> Option<usize> {
        if self.queue.is_empty() {
            return None;
        }
        if !self.queue_row_rects.is_empty() {
            for &(rect, idx) in &self.queue_row_rects {
                if idx < self.queue.len() && crate::ui::keybinds_modal::rect_contains(rect, col, row) {
                    return Some(idx);
                }
            }
            return None;
        }
        if !crate::ui::keybinds_modal::rect_contains(self.queue_list_area, col, row) {
            return None;
        }
        let idx = self.queue_list_state.offset() + row.saturating_sub(self.queue_list_area.y) as usize;
        if idx < self.queue.len() {
            Some(idx)
        } else {
            None
        }
    }

    pub fn scroll_queue(&mut self, delta: i32) {
        if self.queue.is_empty() {
            return;
        }
        let next = (self.selected_idx as i32 + delta).clamp(0, (self.queue.len() - 1) as i32) as usize;
        self.selected_idx = next;
        self.queue_list_state.select(Some(next));
    }

    pub fn is_capturing_input(&self) -> bool {
        self.is_editing_search
            || self.account_modal.is_open
            || self.saved_playlists_modal.is_open
            || self.sort_modal_open
    }

    pub fn paste(&mut self, text: &str) {
        if self.account_modal.is_open {
            self.account_modal.paste(text);
            return;
        }
        let clean = text.trim();
        if clean.is_empty() {
            return;
        }
        if !self.is_editing_search {
            self.is_editing_search = true;
            self.search_input.clear();
        }
        self.search_input.push_str(clean);
        self.status_message = format!("Pasted {} chars. Press [Enter] to resolve & stream.", clean.len());
    }

    pub fn paste_from_clipboard(&mut self) {
        #[cfg(target_os = "macos")]
        {
            if let Ok(output) = std::process::Command::new("pbpaste").output() {
                if output.status.success() {
                    let text = String::from_utf8_lossy(&output.stdout).to_string();
                    self.paste(&text);
                }
            }
        }
    }

    /// Consolidates and deduplicates songs currently in the queue based on normalized (artist, title),
    /// preserving the first occurrence (including active playing state or cached audio) and re-indexing.
    pub fn deduplicate_queue(&mut self) -> usize {
        if self.queue.is_empty() {
            return 0;
        }
        let current_playing_key = self.currently_playing_idx.and_then(|idx| self.queue.get(idx).map(|item| (item.artist.clone(), item.title.clone())));
        let selected_key = self.queue.get(self.selected_idx).map(|item| (item.artist.clone(), item.title.clone()));

        let initial_len = self.queue.len();
        let mut seen = std::collections::HashSet::new();
        self.queue.retain(|item| {
            let key = (
                crate::harvest::title_cleaner::clean_title(&item.artist).title.to_lowercase(),
                crate::harvest::title_cleaner::clean_title(&item.title).title.to_lowercase(),
            );
            seen.insert(key)
        });

        if let Some((ref artist, ref title)) = current_playing_key {
            self.currently_playing_idx = self.queue.iter().position(|it| it.artist == *artist && it.title == *title);
        }
        if let Some((ref artist, ref title)) = selected_key {
            if let Some(pos) = self.queue.iter().position(|it| it.artist == *artist && it.title == *title) {
                self.selected_idx = pos;
                self.queue_list_state.select(Some(pos));
            } else if !self.queue.is_empty() {
                self.selected_idx = self.selected_idx.min(self.queue.len() - 1);
                self.queue_list_state.select(Some(self.selected_idx));
            }
        }

        initial_len.saturating_sub(self.queue.len())
    }

    pub fn apply_sort_mode(&mut self, mode: TrackSortMode) {
        self.sort_mode = mode;
        self.account_modal.sort_mode = mode;
        let mut cfg = LinkedAccountsConfig::load();
        if cfg.deduplicate && !self.queue.is_empty() {
            self.deduplicate_queue();
        }
        if !self.queue.is_empty() {
            let current_playing_key = self.currently_playing_idx.and_then(|idx| self.queue.get(idx).map(|item| (item.artist.clone(), item.title.clone())));
            let selected_key = self.queue.get(self.selected_idx).map(|item| (item.artist.clone(), item.title.clone()));

            LibrarySyncEngine::sort_queue_items_custom(
                &mut self.queue,
                self.sort_mode,
                self.divider_platform_priority,
                self.divider_sub_sort,
            );

            if let Some((ref artist, ref title)) = current_playing_key {
                self.currently_playing_idx = self.queue.iter().position(|it| it.artist == *artist && it.title == *title);
            }
            if let Some((ref artist, ref title)) = selected_key {
                if let Some(pos) = self.queue.iter().position(|it| it.artist == *artist && it.title == *title) {
                    self.selected_idx = pos;
                    self.queue_list_state.select(Some(pos));
                }
            }
        }
        cfg.sort_mode = self.sort_mode;
        cfg.divider_platform_priority = self.divider_platform_priority;
        cfg.divider_sub_sort = self.divider_sub_sort;
        let _ = cfg.save();

        if self.sort_mode == TrackSortMode::PlatformDividers {
            self.status_message = format!(
                "Queue partitioned by Platform & Playlist ({}, {})",
                self.divider_platform_priority.label(),
                self.divider_sub_sort.label()
            );
        } else {
            self.status_message = format!("Queue sorted by: {} ({} tracks)", self.sort_mode.label(), self.queue.len());
        }
    }

    pub fn set_divider_platform_priority(&mut self, priority: DividerPlatformPriority) {
        self.divider_platform_priority = priority;
        let mut cfg = LinkedAccountsConfig::load();
        cfg.divider_platform_priority = priority;
        let _ = cfg.save();
        self.sort_modal_selected_idx = 8;
        self.apply_sort_mode(TrackSortMode::PlatformDividers);
    }

    pub fn set_divider_sub_sort(&mut self, sub_sort: DividerSubSort) {
        self.divider_sub_sort = sub_sort;
        let mut cfg = LinkedAccountsConfig::load();
        cfg.divider_sub_sort = sub_sort;
        let _ = cfg.save();
        self.sort_modal_selected_idx = 8;
        self.apply_sort_mode(TrackSortMode::PlatformDividers);
    }

    pub fn set_platform_color_mode(&mut self, mode: PlatformColorMode) {
        self.platform_color_mode = mode;
        let mut cfg = LinkedAccountsConfig::load();
        cfg.platform_color_mode = mode;
        let _ = cfg.save();
        self.status_message = format!("Row colors set to: {}", mode.label());
    }

}
