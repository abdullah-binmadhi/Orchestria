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
use crate::harvest::stream_resolver::StreamMatchCandidate;
pub use crate::queue::{
    next_queue_entry_id, LoopMode, StreamItemStatus, StreamOperationKind, StreamQueueItem,
    StreamWorkerEvent, StreamWorkerResult,
};
use crate::ui::account_modal::AccountSyncModal;
use ratatui::layout::Rect;
use ratatui::widgets::ListState;
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, AtomicUsize};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::time::Instant;

/// Maximum concurrent background resolve / cache-lookup worker threads for active playback.
pub const MAX_RESOLVE_WORKERS: usize = 2;
/// Maximum concurrent background prefetch worker threads.
pub const MAX_PREFETCH_WORKERS: usize = 1;

#[derive(Debug, Clone)]
pub(super) struct PendingResolveRequest {
    pub op_id: u64,
    pub queue_gen: u64,
    pub entry_id: u64,
    pub query: String,
    pub artist: String,
    pub title: String,
    pub direct_url: Option<String>,
}

#[derive(Debug, Default)]
pub(super) struct ResolvePoolState {
    pub active_workers: usize,
    pub pending: Option<PendingResolveRequest>,
}

/// Playback provenance kept separate from playlist origin service (`Spotify`, `AppleMusic`, etc.).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct StreamMatchMeta {
    pub playback_source: String,
    pub matched_recording: String,
    pub from_cache: bool,
}

fn char_display_width(c: char) -> usize {
    if c >= '\u{1100}'
        && ((c >= '\u{1100}' && c <= '\u{115f}')
            || (c >= '\u{2e80}' && c <= '\u{a4cf}')
            || (c >= '\u{ac00}' && c <= '\u{d7a3}')
            || (c >= '\u{f900}' && c <= '\u{faff}')
            || (c >= '\u{fe10}' && c <= '\u{fe19}')
            || (c >= '\u{fe30}' && c <= '\u{fe6f}')
            || (c >= '\u{ff00}' && c <= '\u{ff60}')
            || (c >= '\u{ffe0}' && c <= '\u{ffe6}')
            || (c >= '\u{20000}' && c <= '\u{2fffd}')
            || (c >= '\u{30000}' && c <= '\u{3fffd}'))
    {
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

/// Formats a playback timestamp as `MM:SS`, or `H:MM:SS` for tracks >= 1 hour.
pub fn format_track_time(secs: f32) -> String {
    let total_secs = secs.max(0.0).floor() as u64;
    let hours = total_secs / 3600;
    let mins = (total_secs % 3600) / 60;
    let rem = total_secs % 60;
    if hours > 0 {
        format!("{}:{:02}:{:02}", hours, mins, rem)
    } else {
        format!("{:02}:{:02}", mins, rem)
    }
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

#[derive(Debug, Clone, Default)]
pub struct MatchPickerHitboxes {
    pub modal_rect: Rect,
    pub query_rect: Rect,
    pub btn_search: Rect,
    pub candidate_rows: Vec<(Rect, usize)>,
    pub btn_play: Rect,
    pub btn_refine: Rect,
    pub btn_retry: Rect,
    pub btn_copy_url: Rect,
    pub btn_close: Rect,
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
    pub btn_alt_match: Rect,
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
    pub playlist_scrape_tx: Sender<
        Result<
            (
                String,
                StreamingService,
                crate::harvest::playlist_parser::ParsedPlaylist,
            ),
            String,
        >,
    >,
    pub playlist_scrape_rx: Receiver<
        Result<
            (
                String,
                StreamingService,
                crate::harvest::playlist_parser::ParsedPlaylist,
            ),
            String,
        >,
    >,
    pub currently_playing_idx: Option<usize>,
    pub account_modal: AccountSyncModal,
    pub saved_playlists_modal: crate::ui::saved_playlists_modal::SavedPlaylistsModal,
    pub dsp_telemetry: DspTelemetryInfo,
    pub stream_request_id: u64,
    pub queue_generation: u64,
    pub active_play_op_id: Option<u64>,
    pub active_playback_gen: Option<u64>,
    pub active_playback_entry_id: Option<u64>,
    pub active_playback_path: Option<PathBuf>,
    pub active_playback_fmt_label: Option<String>,
    pub active_playback_from_cache: bool,
    pub(super) resolve_pool: Arc<Mutex<ResolvePoolState>>,
    pub(super) active_prefetch_workers: Arc<AtomicUsize>,
    #[cfg(test)]
    pub(crate) cache_dir_override: Option<PathBuf>,
    pub jump_input: String,
    pub loop_mode: LoopMode,
    pub shuffle: bool,
    pub shuffle_history: Vec<u64>,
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
    pub match_metadata: HashMap<u64, StreamMatchMeta>,
    pub match_picker_open: bool,
    pub match_picker_entry_id: u64,
    pub match_picker_candidates: Vec<StreamMatchCandidate>,
    pub match_picker_selected: usize,
    pub match_picker_scroll: usize,
    pub match_picker_visible_slots: usize,
    pub match_picker_query: String,
    pub match_picker_editing_query: bool,
    pub match_picker_loading: bool,
    pub match_picker_error: Option<String>,
    pub match_picker_hitboxes: MatchPickerHitboxes,
    pub(super) match_picker_search_seq: Arc<AtomicU64>,
    pub alt_match_tx: Sender<(u64, Result<Vec<StreamMatchCandidate>, String>)>,
    pub alt_match_rx: Receiver<(u64, Result<Vec<StreamMatchCandidate>, String>)>,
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
        Self::new_with_config(
            LinkedAccountsConfig::default(),
            AccountSyncModal::new_clean(),
        )
    }

    pub fn new_with_config(cfg: LinkedAccountsConfig, account_modal: AccountSyncModal) -> Self {
        let (stream_tx, stream_rx) = channel();
        let (playlist_scrape_tx, playlist_scrape_rx) = channel();
        let (alt_match_tx, alt_match_rx) = channel();
        Self {
            search_input: String::new(),
            is_editing_search: false,
            queue: Vec::new(),
            selected_idx: 0,
            queue_list_state: ListState::default(),
            player: None,
            status_message: "Stream ready. Playlist links set the track list; audio plays via yt-dlp helper & local cache (<=500 MB).".to_string(),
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
            queue_generation: 0,
            active_play_op_id: None,
            active_playback_gen: None,
            active_playback_entry_id: None,
            active_playback_path: None,
            active_playback_fmt_label: None,
            active_playback_from_cache: false,
            resolve_pool: Arc::new(Mutex::new(ResolvePoolState::default())),
            active_prefetch_workers: Arc::new(AtomicUsize::new(0)),
            #[cfg(test)]
            cache_dir_override: None,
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
            match_metadata: HashMap::new(),
            match_picker_open: false,
            match_picker_entry_id: 0,
            match_picker_candidates: Vec::new(),
            match_picker_selected: 0,
            match_picker_scroll: 0,
            match_picker_visible_slots: 5,
            match_picker_query: String::new(),
            match_picker_editing_query: false,
            match_picker_loading: false,
            match_picker_error: None,
            match_picker_hitboxes: MatchPickerHitboxes::default(),
            match_picker_search_seq: Arc::new(AtomicU64::new(0)),
            alt_match_tx,
            alt_match_rx,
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
        let dt = now
            .saturating_duration_since(self.viz_last_tick)
            .as_secs_f32()
            .min(0.25);
        self.viz_last_tick = now;
        let speed_rad_per_sec = if is_playing { 2.8 } else { 0.9 };
        self.viz_phase_rad =
            (self.viz_phase_rad + dt * speed_rad_per_sec) % (std::f32::consts::TAU * 100.0);
    }

    pub fn is_actively_playing(&self) -> bool {
        self.player
            .as_ref()
            .map(|p| p.is_playing())
            .unwrap_or(false)
            || self
                .currently_playing_idx
                .and_then(|idx| self.queue.get(idx))
                .map(|item| {
                    matches!(
                        item.status,
                        StreamItemStatus::Playing | StreamItemStatus::Resolving
                    )
                })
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
                if idx < self.queue.len()
                    && crate::ui::keybinds_modal::rect_contains(rect, col, row)
                {
                    return Some(idx);
                }
            }
            return None;
        }
        if !crate::ui::keybinds_modal::rect_contains(self.queue_list_area, col, row) {
            return None;
        }
        let idx =
            self.queue_list_state.offset() + row.saturating_sub(self.queue_list_area.y) as usize;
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
        let next =
            (self.selected_idx as i32 + delta).clamp(0, (self.queue.len() - 1) as i32) as usize;
        self.selected_idx = next;
        self.queue_list_state.select(Some(next));
    }

    pub fn is_capturing_input(&self) -> bool {
        self.is_editing_search
            || self.account_modal.is_open
            || self.saved_playlists_modal.is_open
            || self.sort_modal_open
            || self.match_picker_open
    }

    pub fn paste(&mut self, text: &str) {
        if self.match_picker_open {
            let clean: String = text
                .trim()
                .chars()
                .map(|c| if c == '\n' || c == '\r' || c == '\t' { ' ' } else { c })
                .collect();
            let clean = clean.trim();
            if clean.is_empty() {
                return;
            }
            if !self.match_picker_editing_query {
                self.match_picker_editing_query = true;
                self.match_picker_query.clear();
            }
            self.match_picker_query.push_str(clean);
            self.status_message =
                "Pasted query into Refine box. Press [Enter] to search.".to_string();
            return;
        }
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
        self.status_message = format!(
            "Pasted {} chars. Press [Enter] to resolve & stream.",
            clean.len()
        );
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

    /// Ensures every entry currently in `self.queue` has a unique, non-zero `entry_id`.
    pub fn ensure_unique_entry_ids(&mut self) {
        let mut seen = std::collections::HashSet::with_capacity(self.queue.len());
        for item in &mut self.queue {
            if item.entry_id == 0 || !seen.insert(item.entry_id) {
                let fresh = next_queue_entry_id();
                item.entry_id = fresh;
                seen.insert(fresh);
            }
        }
    }

    pub fn find_index_by_entry_id(&self, entry_id: u64) -> Option<usize> {
        if entry_id == 0 {
            return None;
        }
        self.queue.iter().position(|it| it.entry_id == entry_id)
    }

    pub fn allocate_operation_id(&mut self) -> u64 {
        self.stream_request_id = self.stream_request_id.wrapping_add(1).max(1);
        self.stream_request_id
    }

    /// Consolidates and deduplicates songs currently in the queue based on normalized (artist, title),
    /// preserving the first occurrence (including active playing state or cached audio) and re-indexing
    /// by stable `entry_id`.
    pub fn deduplicate_queue(&mut self) -> usize {
        if self.queue.is_empty() {
            return 0;
        }
        self.ensure_unique_entry_ids();
        let current_playing_id = self
            .currently_playing_idx
            .and_then(|idx| self.queue.get(idx).map(|item| item.entry_id));
        let selected_id = self.queue.get(self.selected_idx).map(|item| item.entry_id);

        let initial_len = self.queue.len();
        let mut seen = std::collections::HashSet::new();
        self.queue.retain(|item| {
            let key = (
                crate::harvest::title_cleaner::clean_title(&item.artist)
                    .title
                    .to_lowercase(),
                crate::harvest::title_cleaner::clean_title(&item.title)
                    .title
                    .to_lowercase(),
            );
            seen.insert(key)
        });

        if let Some(play_id) = current_playing_id {
            self.currently_playing_idx = self.find_index_by_entry_id(play_id);
            if self.currently_playing_idx.is_none() {
                self.active_play_op_id = None;
            }
        }
        if let Some(sel_id) = selected_id {
            if let Some(pos) = self.find_index_by_entry_id(sel_id) {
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
            self.ensure_unique_entry_ids();
            let current_playing_id = self
                .currently_playing_idx
                .and_then(|idx| self.queue.get(idx).map(|item| item.entry_id));
            let selected_id = self.queue.get(self.selected_idx).map(|item| item.entry_id);

            LibrarySyncEngine::sort_queue_items_custom(
                &mut self.queue,
                self.sort_mode,
                self.divider_platform_priority,
                self.divider_sub_sort,
            );

            if let Some(play_id) = current_playing_id {
                self.currently_playing_idx = self.find_index_by_entry_id(play_id);
            }
            if let Some(sel_id) = selected_id {
                if let Some(pos) = self.find_index_by_entry_id(sel_id) {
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
            self.status_message = format!(
                "Queue sorted by: {} ({} tracks)",
                self.sort_mode.label(),
                self.queue.len()
            );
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
