//! Workstation 4: Cloud Streaming Hub & Universal Music Player
//!
//! Provides a unified music player for Spotify, Apple Music, YouTube Music,
//! and freeform search queries, streaming audio via high-bitrate Opus streams,
//! persisting user-calibrated volume levels, and routing audio through Orchestria's
//! 16-module mastering DSP rack and real-time spectrum telemetry engine.

use crate::dsp::player::TrackPlayer;
use crate::harvest::library_sync::{
    DividerPlatformPriority, DividerSubSort, LibrarySyncEngine, LinkedAccountsConfig,
    PlatformColorMode, TrackSortMode,
};
use crate::harvest::playlist_parser::{PlaylistParser, StreamingService};
use crate::harvest::stream_resolver::{AudioQualityTier, StreamResolver};
use crate::ui::account_modal::{AccountModalAction, AccountSyncModal};
use crate::ui::theme::ThemePalette;
use crossterm::event::KeyCode;
use ratatui::layout::{Alignment, Constraint, Direction, Layout, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, BorderType, Borders, Clear, List, ListItem, ListState, Paragraph};
use std::path::PathBuf;
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::Arc;
use std::thread;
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
        self.is_editing_search || self.account_modal.is_open || self.sort_modal_open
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

    pub fn handle_key(&mut self, code: KeyCode) {
        if self.account_modal.is_open {
            if let Some(action) = self.account_modal.handle_key(code) {
                self.apply_account_modal_action(action);
            }
            return;
        }

        if self.sort_modal_open {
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
            match code {
                KeyCode::Esc => {
                    self.sort_modal_open = false;
                    self.status_message = "Closed Queue Sort menu.".to_string();
                }
                KeyCode::Char(c @ '1'..='9') => {
                    let idx = (c as usize) - ('1' as usize);
                    if let Some(&m) = modes.get(idx) {
                        self.sort_modal_selected_idx = idx;
                        self.apply_sort_mode(m);
                        self.sort_modal_open = false;
                    }
                }
                KeyCode::Char('0') => {
                    self.divider_platform_priority = DividerPlatformPriority::AppleMusicFirst;
                    self.sort_modal_selected_idx = 8;
                    self.apply_sort_mode(TrackSortMode::PlatformDividers);
                    self.sort_modal_open = false;
                }
                KeyCode::Char('-') => {
                    self.divider_platform_priority = DividerPlatformPriority::YouTubeFirst;
                    self.sort_modal_selected_idx = 8;
                    self.apply_sort_mode(TrackSortMode::PlatformDividers);
                    self.sort_modal_open = false;
                }
                KeyCode::Char('p') | KeyCode::Char('P') => {
                    self.divider_platform_priority = self.divider_platform_priority.next();
                    let mut cfg = LinkedAccountsConfig::load();
                    cfg.divider_platform_priority = self.divider_platform_priority;
                    let _ = cfg.save();
                    if self.sort_mode == TrackSortMode::PlatformDividers {
                        self.apply_sort_mode(TrackSortMode::PlatformDividers);
                    } else {
                        self.status_message = format!("Lead Platform set to: {}", self.divider_platform_priority.label());
                    }
                }
                KeyCode::Char('s') | KeyCode::Char('S') => {
                    self.divider_sub_sort = self.divider_sub_sort.next();
                    let mut cfg = LinkedAccountsConfig::load();
                    cfg.divider_sub_sort = self.divider_sub_sort;
                    let _ = cfg.save();
                    if self.sort_mode == TrackSortMode::PlatformDividers {
                        self.apply_sort_mode(TrackSortMode::PlatformDividers);
                    } else {
                        self.status_message = format!("Divider Section Sub-Sort set to: {}", self.divider_sub_sort.label());
                    }
                }
                KeyCode::Char('c') | KeyCode::Char('C') => {
                    self.platform_color_mode = self.platform_color_mode.cycle();
                    let mut cfg = LinkedAccountsConfig::load();
                    cfg.platform_color_mode = self.platform_color_mode;
                    let _ = cfg.save();
                    self.status_message = format!("Platform Color Coding set to: {}", self.platform_color_mode.label());
                }
                KeyCode::Up | KeyCode::Char('k') => {
                    self.sort_modal_selected_idx = if self.sort_modal_selected_idx == 0 { modes.len() - 1 } else { self.sort_modal_selected_idx - 1 };
                }
                KeyCode::Down | KeyCode::Char('j') => {
                    self.sort_modal_selected_idx = (self.sort_modal_selected_idx + 1) % modes.len();
                }
                KeyCode::Enter | KeyCode::Char(' ') => {
                    if let Some(&m) = modes.get(self.sort_modal_selected_idx) {
                        self.apply_sort_mode(m);
                        self.sort_modal_open = false;
                    }
                }
                KeyCode::Char('o') | KeyCode::Char('O') => {
                    self.sort_modal_selected_idx = (self.sort_modal_selected_idx + 1) % modes.len();
                    if let Some(&m) = modes.get(self.sort_modal_selected_idx) {
                        self.apply_sort_mode(m);
                    }
                }
                _ => {}
            }
            return;
        }

        if self.is_editing_search {
            match code {
                KeyCode::Enter => {
                    self.is_editing_search = false;
                    let query = self.search_input.trim().to_string();
                    if !query.is_empty() {
                        self.submit_search_or_url(query);
                    }
                }
                KeyCode::Esc => {
                    self.is_editing_search = false;
                }
                KeyCode::Backspace => {
                    self.search_input.pop();
                }
                KeyCode::Char(c) => {
                    self.search_input.push(c);
                }
                _ => {}
            }
            return;
        }

        match code {
            KeyCode::Char('s') | KeyCode::Char('S') | KeyCode::Char('/') => {
                self.jump_input.clear();
                self.is_editing_search = true;
                self.search_input.clear();
                self.status_message = "Enter song name (Artist - Title) or paste Spotify/Apple/YouTube URL:".to_string();
            }
            KeyCode::Char(c @ '0'..='9') => {
                self.jump_input.push(c);
                self.status_message = format!("Jump to track #{}: Press [Enter] to play or [Esc] to cancel", self.jump_input);
            }
            KeyCode::Esc => {
                self.jump_input.clear();
                self.status_message = "Cancelled track jump.".to_string();
            }
            KeyCode::Up | KeyCode::Char('k') => {
                self.jump_input.clear();
                if !self.queue.is_empty() && self.selected_idx > 0 {
                    self.selected_idx -= 1;
                }
                while let Ok(true) = crossterm::event::poll(std::time::Duration::from_millis(0)) {
                    if let Ok(crossterm::event::Event::Key(k)) = crossterm::event::read() {
                        if k.kind == crossterm::event::KeyEventKind::Press && (k.code == KeyCode::Up || k.code == KeyCode::Char('k')) {
                            if !self.queue.is_empty() && self.selected_idx > 0 {
                                self.selected_idx -= 1;
                            }
                        } else {
                            self.queue_list_state.select(Some(self.selected_idx));
                            self.handle_key(k.code);
                            return;
                        }
                    } else {
                        break;
                    }
                }
                self.queue_list_state.select(Some(self.selected_idx));
            }
            KeyCode::Down | KeyCode::Char('j') => {
                self.jump_input.clear();
                if !self.queue.is_empty() && self.selected_idx + 1 < self.queue.len() {
                    self.selected_idx += 1;
                }
                while let Ok(true) = crossterm::event::poll(std::time::Duration::from_millis(0)) {
                    if let Ok(crossterm::event::Event::Key(k)) = crossterm::event::read() {
                        if k.kind == crossterm::event::KeyEventKind::Press && (k.code == KeyCode::Down || k.code == KeyCode::Char('j')) {
                            if !self.queue.is_empty() && self.selected_idx + 1 < self.queue.len() {
                                self.selected_idx += 1;
                            }
                        } else {
                            self.queue_list_state.select(Some(self.selected_idx));
                            self.handle_key(k.code);
                            return;
                        }
                    } else {
                        break;
                    }
                }
                self.queue_list_state.select(Some(self.selected_idx));
            }
            KeyCode::PageDown | KeyCode::Char('J') => {
                self.jump_input.clear();
                if !self.queue.is_empty() {
                    self.selected_idx = (self.selected_idx + 10).min(self.queue.len() - 1);
                    while let Ok(true) = crossterm::event::poll(std::time::Duration::from_millis(0)) {
                        if let Ok(crossterm::event::Event::Key(k)) = crossterm::event::read() {
                            if k.kind == crossterm::event::KeyEventKind::Press && (k.code == KeyCode::PageDown || k.code == KeyCode::Char('J')) {
                                self.selected_idx = (self.selected_idx + 10).min(self.queue.len() - 1);
                            } else {
                                self.queue_list_state.select(Some(self.selected_idx));
                                self.status_message = format!("Jumped to track #{}/{}", self.selected_idx + 1, self.queue.len());
                                self.handle_key(k.code);
                                return;
                            }
                        } else {
                            break;
                        }
                    }
                    self.queue_list_state.select(Some(self.selected_idx));
                    self.status_message = format!("Jumped to track #{}/{}", self.selected_idx + 1, self.queue.len());
                }
            }
            KeyCode::PageUp | KeyCode::Char('K') => {
                self.jump_input.clear();
                if !self.queue.is_empty() {
                    self.selected_idx = self.selected_idx.saturating_sub(10);
                    while let Ok(true) = crossterm::event::poll(std::time::Duration::from_millis(0)) {
                        if let Ok(crossterm::event::Event::Key(k)) = crossterm::event::read() {
                            if k.kind == crossterm::event::KeyEventKind::Press && (k.code == KeyCode::PageUp || k.code == KeyCode::Char('K')) {
                                self.selected_idx = self.selected_idx.saturating_sub(10);
                            } else {
                                self.queue_list_state.select(Some(self.selected_idx));
                                self.status_message = format!("Jumped to track #{}/{}", self.selected_idx + 1, self.queue.len());
                                self.handle_key(k.code);
                                return;
                            }
                        } else {
                            break;
                        }
                    }
                    self.queue_list_state.select(Some(self.selected_idx));
                    self.status_message = format!("Jumped to track #{}/{}", self.selected_idx + 1, self.queue.len());
                }
            }
            KeyCode::Home | KeyCode::Char('g') => {
                self.jump_input.clear();
                if !self.queue.is_empty() {
                    self.selected_idx = 0;
                    self.queue_list_state.select(Some(0));
                    self.status_message = format!("Jumped to top track #1/{}", self.queue.len());
                }
            }
            KeyCode::End | KeyCode::Char('G') => {
                self.jump_input.clear();
                if !self.queue.is_empty() {
                    self.selected_idx = self.queue.len() - 1;
                    self.queue_list_state.select(Some(self.selected_idx));
                    self.status_message = format!("Jumped to end track #{}/{}", self.selected_idx + 1, self.queue.len());
                }
            }
            KeyCode::Enter => {
                if !self.jump_input.is_empty() {
                    let num_str = std::mem::take(&mut self.jump_input);
                    if let Ok(num) = num_str.parse::<usize>() {
                        if num >= 1 && num <= self.queue.len() {
                            let target = num - 1;
                            self.play_track_at_index(target);
                            return;
                        } else {
                            self.status_message = format!("Track #{} is out of range (1 - {}).", num, self.queue.len());
                            return;
                        }
                    }
                }
                if !self.queue.is_empty() {
                    self.play_track_at_index(self.selected_idx);
                }
            }
            KeyCode::Char(' ') => {
                if self.queue.is_empty() {
                    self.status_message = "Play Queue is empty. Add or import a playlist first.".to_string();
                    return;
                }
                if let Some(idx) = self.currently_playing_idx {
                    if let Some(item) = self.queue.get(idx) {
                        if item.status == StreamItemStatus::Resolving {
                            self.status_message = "Stream resolving... Please wait.".to_string();
                            return;
                        }
                    }
                }
                let has_loaded_audio = self.player.as_ref().map(|p| p.has_loaded_audio()).unwrap_or(false);
                let needs_resolve = match self.currently_playing_idx.and_then(|i| self.queue.get(i)) {
                    None => true,
                    Some(item) => matches!(item.status, StreamItemStatus::Failed(_) | StreamItemStatus::Queued) || !has_loaded_audio,
                };
                if needs_resolve {
                    let target_idx = self.currently_playing_idx.unwrap_or(self.selected_idx).min(self.queue.len().saturating_sub(1));
                    self.play_track_at_index(target_idx);
                    return;
                }
                if let Some(ref p) = self.player {
                    let is_active = p.toggle();
                    if let Some(idx) = self.currently_playing_idx {
                        if let Some(item) = self.queue.get_mut(idx) {
                            item.status = if is_active {
                                StreamItemStatus::Playing
                            } else {
                                StreamItemStatus::Paused
                            };
                        }
                    }
                    self.status_message = format!("Universal Player: {}", if is_active { "PLAYING [Active DSP]" } else { "PAUSED" });
                }
            }
            KeyCode::Left => {
                if let Some(ref p) = self.player {
                    p.seek_by(-5.0);
                    let (cur, total) = p.position();
                    self.status_message = format!("Seek -5s [{:.0}s / {:.0}s]", cur, total);
                }
            }
            KeyCode::Right => {
                if let Some(ref p) = self.player {
                    p.seek_by(5.0);
                    let (cur, total) = p.position();
                    self.status_message = format!("Seek +5s [{:.0}s / {:.0}s]", cur, total);
                }
            }
            KeyCode::Char('+') | KeyCode::Char('=') => {
                if let Some(ref p) = self.player {
                    let new_vol = p.adjust_volume_pct(5);
                    self.status_message = format!("Universal Audio Player Volume: {}% (Persisted)", new_vol);
                }
            }
            KeyCode::Char('-') | KeyCode::Char('_') => {
                if let Some(ref p) = self.player {
                    let new_vol = p.adjust_volume_pct(-5);
                    self.status_message = format!("Universal Audio Player Volume: {}% (Persisted)", new_vol);
                }
            }
            KeyCode::Char('n') | KeyCode::Char('N') => {
                self.play_next();
            }
            KeyCode::Char('p') | KeyCode::Char('P') => {
                self.play_previous();
            }
            KeyCode::Char('r') | KeyCode::Char('R') => {
                self.loop_mode = self.loop_mode.next();
                self.status_message = format!("Playback Loop Mode: {} ([R] cycles Off -> 1 -> All)", self.loop_mode.label());
            }
            KeyCode::Char('z') | KeyCode::Char('Z') => {
                self.shuffle = !self.shuffle;
                self.shuffle_history.clear();
                self.status_message = format!("Playback Shuffle: {} ([Z] toggles)", if self.shuffle { "ON (Randomized Order)" } else { "OFF (Sequential Order)" });
            }
            KeyCode::Char('v') | KeyCode::Char('V') => {
                self.cycle_viz_mode();
            }
            KeyCode::Char('o') | KeyCode::Char('O') => {
                self.sort_modal_open = false;
                self.toggle_sort_modal();
                self.status_message = format!("Sort & Partition Queue (Current: {})", self.sort_mode.label());
            }
            KeyCode::Char('d') | KeyCode::Delete => {
                if !self.queue.is_empty() && self.selected_idx < self.queue.len() {
                    let removed = self.queue.remove(self.selected_idx);
                    if self.currently_playing_idx == Some(self.selected_idx) {
                        if let Some(ref p) = self.player {
                            p.stop();
                        }
                        self.currently_playing_idx = None;
                    } else if let Some(curr) = self.currently_playing_idx {
                        if curr > self.selected_idx {
                            self.currently_playing_idx = Some(curr - 1);
                        }
                    }
                    if self.selected_idx >= self.queue.len() && !self.queue.is_empty() {
                        self.selected_idx = self.queue.len() - 1;
                    }
                    self.queue_list_state.select(if self.queue.is_empty() { None } else { Some(self.selected_idx) });
                    self.status_message = format!("Removed '{} - {}' from streaming queue.", removed.artist, removed.title);
                }
            }
            KeyCode::Char('c') | KeyCode::Char('C') => {
                if let Some(ref p) = self.player {
                    p.stop();
                }
                self.queue.clear();
                self.currently_playing_idx = None;
                self.selected_idx = 0;
                self.queue_list_state.select(None);
                self.status_message = "Cleared streaming queue.".to_string();
            }
            KeyCode::Char('l') | KeyCode::Char('L') => {
                self.account_modal.toggle();
            }
            _ => {}
        }
    }

    /// Shared handler for actions emitted by the Import & Saved Playlists modal (keyboard or mouse).
    pub fn apply_account_modal_action(&mut self, action: AccountModalAction) {
        match action {
            AccountModalAction::ImportCollections(collections, deduplicate, sort_mode) => {
                let browser = self.account_modal.selected_browser();
                self.status_message = format!("Importing tracks from {} saved playlists...", collections.len());
                let mut all_items = Vec::new();
                for col in &collections {
                    if let Ok(tracks) = LibrarySyncEngine::fetch_tracks_for_collection(col, &browser) {
                        let n = tracks.len();
                        for (idx, t) in tracks.into_iter().enumerate() {
                            let query = if let Some(ref url) = t.source_url {
                                if url.starts_with("http://") || url.starts_with("https://") {
                                    url.clone()
                                } else {
                                    format!("{} - {}", t.artist, t.title)
                                }
                            } else {
                                format!("{} - {}", t.artist, t.title)
                            };
                            all_items.push(StreamQueueItem {
                                title: t.title.clone(),
                                artist: t.artist.clone(),
                                album: t.album,
                                duration_secs: t.duration_secs.map(|d| d as u32),
                                quality_tier: AudioQualityTier::CloudOpus160,
                                service: col.service,
                                source_query: query,
                                status: StreamItemStatus::Queued,
                                audio_file_path: None,
                                library_name: col.title.clone(),
                                added_order: if n > 0 { ((idx as u64 + 1) * 1_000_000) / (n as u64) } else { 0 },
                            });
                        }
                    }
                }

                let organized = LibrarySyncEngine::deduplicate_and_organize_tracks(all_items, deduplicate, sort_mode);
                self.merge_items_into_queue(organized, deduplicate, sort_mode, false);
            }
            AccountModalAction::ImportTracks(tracks, deduplicate, sort_mode) => {
                let all_items = Self::discovered_tracks_to_queue_items(tracks);
                let organized = LibrarySyncEngine::deduplicate_and_organize_tracks(all_items, deduplicate, sort_mode);
                self.merge_items_into_queue(organized, deduplicate, sort_mode, false);
            }
            AccountModalAction::PlayTracksNow(tracks, deduplicate, sort_mode) => {
                let all_items = Self::discovered_tracks_to_queue_items(tracks);
                let organized = LibrarySyncEngine::deduplicate_and_organize_tracks(all_items, deduplicate, sort_mode);
                self.merge_items_into_queue(organized, deduplicate, sort_mode, true);
            }
            AccountModalAction::Close => {
                self.status_message = "Closed Saved Playlists.".to_string();
            }
        }
    }

    fn discovered_tracks_to_queue_items(
        tracks: Vec<crate::harvest::library_sync::DiscoveredTrackItem>,
    ) -> Vec<StreamQueueItem> {
        tracks
            .into_iter()
            .map(|t| {
                let query = if t.id.starts_with("http://") || t.id.starts_with("https://") {
                    t.id.clone()
                } else {
                    format!("{} - {}", t.artist, t.title)
                };
                StreamQueueItem {
                    title: t.title,
                    artist: t.artist,
                    album: t.album,
                    duration_secs: t.duration_secs,
                    quality_tier: AudioQualityTier::CloudOpus160,
                    service: t.service,
                    source_query: query,
                    status: StreamItemStatus::Queued,
                    audio_file_path: None,
                    library_name: t.library_name,
                    added_order: t.added_order,
                }
            })
            .collect()
    }

    fn merge_items_into_queue(
        &mut self,
        organized: Vec<StreamQueueItem>,
        deduplicate: bool,
        sort_mode: TrackSortMode,
        replace_and_play: bool,
    ) {
        if replace_and_play {
            if let Some(ref p) = self.player {
                p.pause();
            }
            self.queue = organized;
            self.currently_playing_idx = None;
            self.selected_idx = 0;
            self.apply_sort_mode(sort_mode);
            if !self.queue.is_empty() {
                self.queue_list_state.select(Some(0));
                self.play_track_at_index(0);
                self.status_message = format!(
                    "Playing playlist ({} songs loaded into queue).",
                    self.queue.len()
                );
            }
            return;
        }

        let mut added_new = 0;
        let mut skipped_duplicates = 0;

        if deduplicate {
            self.deduplicate_queue();
            let mut existing_keys: std::collections::HashSet<(String, String)> = std::collections::HashSet::new();
            for item in &self.queue {
                let key = (
                    crate::harvest::title_cleaner::clean_title(&item.artist).title.to_lowercase(),
                    crate::harvest::title_cleaner::clean_title(&item.title).title.to_lowercase(),
                );
                existing_keys.insert(key);
            }
            for item in organized {
                let key = (
                    crate::harvest::title_cleaner::clean_title(&item.artist).title.to_lowercase(),
                    crate::harvest::title_cleaner::clean_title(&item.title).title.to_lowercase(),
                );
                if existing_keys.contains(&key) {
                    skipped_duplicates += 1;
                } else {
                    existing_keys.insert(key);
                    self.queue.push(item);
                    added_new += 1;
                }
            }
        } else {
            for item in organized {
                self.queue.push(item);
                added_new += 1;
            }
        }

        self.apply_sort_mode(sort_mode);
        if self.currently_playing_idx.is_none() && !self.queue.is_empty() {
            self.play_track_at_index(0);
        }
        if skipped_duplicates > 0 {
            self.status_message = format!(
                "Added {} new song(s) (skipped {} duplicate(s)) · Queue: {} tracks.",
                added_new,
                skipped_duplicates,
                self.queue.len()
            );
        } else {
            self.status_message = format!(
                "Added {} song(s) to Play Queue · Total: {} tracks.",
                added_new,
                self.queue.len()
            );
        }
    }

    pub fn submit_search_or_url(&mut self, query: String) {
        let trimmed = query.trim().to_string();
        if trimmed.is_empty() {
            return;
        }
        let service = StreamingService::detect(&trimmed);
        if StreamingService::is_playlist_url(&trimmed) {
            match self.account_modal.playlist_paste_mode {
                crate::harvest::library_sync::PlaylistPasteMode::PreviewFirst => {
                    // Middle Ground Default (Option B + 1-click Play): save, open preview modal, scrape in background!
                    self.account_modal.open_and_scrape_url(&trimmed);
                    self.status_message = format!(
                        "Scraping {} playlist for preview...",
                        service.label()
                    );
                }
                crate::harvest::library_sync::PlaylistPasteMode::AutoPlay => {
                    // Option A on demand: save to Saved Playlists & scrape asynchronously straight into Play Queue!
                    self.account_modal.link_bank_modal.store.add_link(&trimmed, None, None);
                    let _ = self.account_modal.link_bank_modal.store.save();
                    self.status_message = format!(
                        "Scraping {} playlist in background (Auto-Play)...",
                        service.label()
                    );
                    let tx = self.playlist_scrape_tx.clone();
                    let url_clone = trimmed.clone();
                    thread::spawn(move || {
                        let parser = PlaylistParser::new();
                        let res = match tokio::runtime::Builder::new_current_thread().enable_all().build() {
                            Ok(rt) => rt.block_on(async move {
                                parser.parse_url_or_path(&url_clone).await
                            }),
                            Err(e) => Err(format!("Runtime build error: {}", e)),
                        };
                        match res {
                            Ok(pl) if !pl.tracks.is_empty() => {
                                let mut bank = crate::harvest::link_bank::LinkBankStore::load();
                                bank.update_metadata(&trimmed, &pl.name, pl.tracks.len());
                                let _ = tx.send(Ok((trimmed, service, pl)));
                            }
                            Ok(_) => {
                                let _ = tx.send(Err("No tracks found in playlist. Make sure it is Public or Unlisted.".to_string()));
                            }
                            Err(e) => {
                                let _ = tx.send(Err(e));
                            }
                        }
                    });
                }
            }
        } else {
            self.enqueue_plain_query(&trimmed, service);
        }
    }

    fn enqueue_plain_query(&mut self, query: &str, service: StreamingService) {
        let (artist, title) = if let Some((a, t)) = query.split_once(" - ") {
            (a.trim().to_string(), t.trim().to_string())
        } else {
            ("Search Query".to_string(), query.trim().to_string())
        };

        let next_order = self.queue.iter().map(|q| q.added_order).max().unwrap_or(0) + 1;
        self.queue.push(StreamQueueItem {
            title: title.clone(),
            artist: artist.clone(),
            album: "Single Stream".to_string(),
            duration_secs: None,
            quality_tier: AudioQualityTier::CloudOpus160,
            service,
            source_query: query.to_string(),
            status: StreamItemStatus::Queued,
            audio_file_path: None,
            library_name: "Manual Search".to_string(),
            added_order: next_order,
        });

        let new_idx = self.queue.len() - 1;
        self.selected_idx = new_idx;
        self.queue_list_state.select(Some(new_idx));
        self.status_message = format!("Added '{} - {}' to streaming queue.", artist, title);

        if self.currently_playing_idx.is_none() {
            self.play_track_at_index(new_idx);
        }
    }

    pub fn compute_next_index(&self) -> Option<usize> {
        if self.queue.is_empty() {
            return None;
        }
        if self.shuffle {
            let total = self.queue.len();
            if total == 1 {
                return Some(0);
            }
            use std::time::{SystemTime, UNIX_EPOCH};
            let seed = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().subsec_nanos() as usize;
            let mut candidates: Vec<usize> = (0..total)
                .filter(|&i| Some(i) != self.currently_playing_idx && !self.shuffle_history.contains(&i))
                .collect();
            if candidates.is_empty() {
                candidates = (0..total).filter(|&i| Some(i) != self.currently_playing_idx).collect();
            }
            if !candidates.is_empty() {
                let chosen = candidates[seed % candidates.len()];
                Some(chosen)
            } else {
                Some(0)
            }
        } else {
            match self.currently_playing_idx {
                Some(curr) => {
                    if curr + 1 < self.queue.len() {
                        Some(curr + 1)
                    } else if self.loop_mode == LoopMode::All {
                        Some(0)
                    } else {
                        None
                    }
                }
                None => Some(0),
            }
        }
    }

    pub fn prefetch_next_track(&mut self) {
        if self.queue.is_empty() {
            return;
        }
        if let Some(next_idx) = self.compute_next_index() {
            if next_idx < self.queue.len() {
                let (artist, title, query, existing_path) = {
                    let item = &self.queue[next_idx];
                    (item.artist.clone(), item.title.clone(), item.source_query.clone(), item.audio_file_path.clone())
                };

                // If already cached on disk, skip background fetch
                if existing_path.as_ref().map(|p| p.exists()).unwrap_or(false)
                    || StreamResolver::find_cached_audio_file(&query, &artist, &title).is_some()
                {
                    return;
                }

                let tx = self.stream_tx.clone();
                // req_id = 0 signifies background prefetch without interrupting active playback
                thread::spawn(move || {
                    if let Ok((file_path, tier, fmt_label)) = StreamResolver::resolve_and_fetch_audio(&query, &artist, &title) {
                        let _ = tx.send(Ok((0, next_idx, file_path, tier, fmt_label)));
                    }
                });
            }
        }
    }

    pub fn play_track_at_index(&mut self, idx: usize) {
        if idx >= self.queue.len() {
            return;
        }

        // 1. Immediately silence old audio and flush sample buffers so track change is instant and silent
        if let Some(ref p) = self.player {
            p.clear();
        }

        // 2. Update status of previous track
        if let Some(prev) = self.currently_playing_idx {
            if prev != idx {
                if let Some(item) = self.queue.get_mut(prev) {
                    if item.status == StreamItemStatus::Playing {
                        item.status = StreamItemStatus::Paused;
                    } else if item.status == StreamItemStatus::Resolving {
                        item.status = StreamItemStatus::Queued;
                    }
                }
            }
        }

        // 3. Immediately mark current track as active in UI state
        self.currently_playing_idx = Some(idx);
        self.selected_idx = idx;
        self.queue_list_state.select(Some(idx));

        let (artist, title, query, existing_path) = {
            let item = &self.queue[idx];
            (item.artist.clone(), item.title.clone(), item.source_query.clone(), item.audio_file_path.clone())
        };

        // Instant Cache Fast-Path: Check if audio is already present on disk in temporary directory
        let cached_hit = existing_path.filter(|p| p.exists()).map(|p| {
            let tier = self.queue[idx].quality_tier;
            (p, tier, format!("{} (Instant Cache)", tier.label()))
        }).or_else(|| {
            StreamResolver::find_cached_audio_file(&query, &artist, &title).map(|(p, tier, label)| {
                if let Some(item) = self.queue.get_mut(idx) {
                    item.audio_file_path = Some(p.clone());
                    item.quality_tier = tier;
                }
                (p, tier, label)
            })
        });

        if let Some((path, _, fmt_label)) = cached_hit {
            if let Some(ref p) = self.player {
                if p.load_file(&path).is_ok() {
                    p.play();
                    if let Some(item) = self.queue.get_mut(idx) {
                        item.status = StreamItemStatus::Playing;
                    }
                    self.status_message = format!("Instant Playback: {} - {} [{} | Active DSP]", artist, title, fmt_label);
                    self.prefetch_next_track();
                    return;
                }
            }
        }

        if let Some(item) = self.queue.get_mut(idx) {
            item.status = StreamItemStatus::Resolving;
        }
        self.status_message = format!("Resolving cloud audio stream for '{} - {}'...", artist, title);

        self.stream_request_id += 1;
        let req_id = self.stream_request_id;
        let tx = self.stream_tx.clone();

        thread::spawn(move || {
            match StreamResolver::resolve_and_fetch_audio(&query, &artist, &title) {
                Ok((file_path, tier, fmt_label)) => {
                    let _ = tx.send(Ok((req_id, idx, file_path, tier, fmt_label)));
                }
                Err(err) => {
                    let _ = tx.send(Err((req_id, idx, err)));
                }
            }
        });
    }

    pub fn play_next(&mut self) {
        if self.queue.is_empty() {
            return;
        }
        if let Some(next_idx) = self.compute_next_index() {
            if self.shuffle {
                if let Some(curr) = self.currently_playing_idx {
                    self.shuffle_history.push(curr);
                    if self.shuffle_history.len() > self.queue.len() {
                        self.shuffle_history.remove(0);
                    }
                }
            }
            self.selected_idx = next_idx;
            self.queue_list_state.select(Some(next_idx));
            self.play_track_at_index(next_idx);
        } else if self.loop_mode == LoopMode::All {
            self.selected_idx = 0;
            self.queue_list_state.select(Some(0));
            self.play_track_at_index(0);
        } else {
            self.status_message = "Reached end of streaming queue. [R] Loop or [Z] Shuffle to replay.".to_string();
        }
    }

    pub fn play_previous(&mut self) {
        if self.queue.is_empty() {
            return;
        }
        if self.shuffle && !self.shuffle_history.is_empty() {
            let prev_idx = self.shuffle_history.pop().unwrap_or(0);
            self.selected_idx = prev_idx;
            self.queue_list_state.select(Some(prev_idx));
            self.play_track_at_index(prev_idx);
            return;
        }
        let prev_idx = match self.currently_playing_idx {
            Some(curr) if curr > 0 => curr - 1,
            _ => self.queue.len().saturating_sub(1),
        };
        self.selected_idx = prev_idx;
        self.queue_list_state.select(Some(prev_idx));
        self.play_track_at_index(prev_idx);
    }

    pub fn poll_stream_worker(&mut self) {
        if let Some(action) = self.account_modal.poll_background_sync_action() {
            self.apply_account_modal_action(action);
        }

        // Drain non-blocking Auto-Play playlist scrape results
        while let Ok(scrape_res) = self.playlist_scrape_rx.try_recv() {
            match scrape_res {
                Ok((_url, service, playlist)) => {
                    let count = playlist.tracks.len();
                    let pl_name = playlist.name.clone();
                    let base_order = self.queue.iter().map(|q| q.added_order).max().unwrap_or(0);
                    for (idx, t) in playlist.tracks.into_iter().enumerate() {
                        let track_query = if let Some(ref url) = t.source_url {
                            if (url.starts_with("http://") || url.starts_with("https://"))
                                && !url.contains("/playlist")
                                && !url.contains("list=")
                            {
                                url.clone()
                            } else {
                                format!("{} - {}", t.artist, t.title)
                            }
                        } else {
                            format!("{} - {}", t.artist, t.title)
                        };
                        self.queue.push(StreamQueueItem {
                            title: t.title,
                            artist: t.artist,
                            album: t.album,
                            duration_secs: t.duration_secs.map(|d| d as u32),
                            quality_tier: AudioQualityTier::CloudOpus160,
                            service,
                            source_query: track_query,
                            status: StreamItemStatus::Queued,
                            audio_file_path: None,
                            library_name: pl_name.clone(),
                            added_order: base_order + 1 + idx as u64,
                        });
                    }
                    self.account_modal.link_bank_modal.store.reload();
                    if !self.account_modal.discovered_collections.is_empty() {
                        if let Some(existing) = self
                            .account_modal
                            .discovered_collections
                            .iter_mut()
                            .find(|c| c.url.trim().eq_ignore_ascii_case(_url.trim()))
                        {
                            existing.title = pl_name.clone();
                            existing.track_count = count;
                        } else {
                            self.account_modal.discovered_collections =
                                LibrarySyncEngine::load_saved_playlists();
                        }
                    }
                    self.status_message = format!(
                        "Loaded {} songs from {} playlist '{}' (saved to Saved Playlists).",
                        count,
                        service.label(),
                        pl_name
                    );
                    if self.currently_playing_idx.is_none() && !self.queue.is_empty() {
                        self.play_track_at_index(0);
                    }
                }
                Err(err) => {
                    self.status_message = format!("Playlist scrape failed: {}", err);
                }
            }
        }

        while let Ok(result) = self.stream_rx.try_recv() {
            match result {
                Ok((req_id, idx, path, tier, fmt_label)) => {
                    if let Some(item) = self.queue.get_mut(idx) {
                        item.audio_file_path = Some(path.clone());
                        item.quality_tier = tier;
                        if item.status == StreamItemStatus::Resolving && req_id != self.stream_request_id {
                            item.status = StreamItemStatus::Queued;
                        }
                    }
                    // Only load and start playback if this response matches the active request
                    if req_id != 0 && req_id == self.stream_request_id {
                        if let Some(ref p) = self.player {
                            match p.load_file(&path) {
                                Ok(_) => {
                                    p.play();
                                    self.currently_playing_idx = Some(idx);
                                    if let Some(item) = self.queue.get_mut(idx) {
                                        item.status = StreamItemStatus::Playing;
                                        self.status_message = format!("Now Streaming: {} - {} [{} | DSP Rack Active]", item.artist, item.title, fmt_label);
                                    }
                                    self.prefetch_next_track();
                                }
                                Err(err) => {
                                    if let Some(item) = self.queue.get_mut(idx) {
                                        item.status = StreamItemStatus::Failed(err.clone());
                                    }
                                    self.status_message = format!("Playback error: {}", err);
                                    // Remove corrupt file so retry works
                                    let _ = std::fs::remove_file(&path);
                                }
                            }
                        }
                    }
                }
                Err((req_id, idx, err)) => {
                    if let Some(item) = self.queue.get_mut(idx) {
                        if item.status == StreamItemStatus::Resolving {
                            item.status = if req_id == self.stream_request_id {
                                StreamItemStatus::Failed(err.clone())
                            } else {
                                StreamItemStatus::Queued
                            };
                        }
                    }
                    if req_id == self.stream_request_id {
                        self.status_message = format!("Stream resolution failed: {}", err);
                    }
                }
            }
        }

        // Autoplay & Loop handling: When current track finishes playing
        if let Some(ref p) = self.player {
            if p.consume_finished() {
                if let Some(curr) = self.currently_playing_idx {
                    if self.loop_mode == LoopMode::Single {
                        // Rewind directly in memory with zero network delay and replay
                        p.restart();
                        if let Some(item) = self.queue.get(curr) {
                            self.status_message = format!("Looping Track: {} - {} [Single Repeat Active]", item.artist, item.title);
                        }
                    } else {
                        if let Some(item) = self.queue.get_mut(curr) {
                            item.status = StreamItemStatus::Completed;
                        }
                        if self.shuffle || curr + 1 < self.queue.len() || self.loop_mode == LoopMode::All {
                            self.play_next();
                        } else {
                            p.stop();
                            self.status_message = "Queue finished. Autoplay idle. Press [R] to Loop or [Z] to Shuffle.".to_string();
                        }
                    }
                }
            }
        }
    }

    pub fn render(&mut self, f: &mut ratatui::Frame, area: Rect, theme: &ThemePalette) {
        let v_chunks = Layout::default()
            .direction(Direction::Vertical)
            .constraints([
                Constraint::Length(4), // Search Bar & Platform Status
                Constraint::Min(10),   // Split Queue / Player (full height — no bottom keybind wall!)
            ])
            .split(area);

        // 1. Search Bar
        self.render_search_bar(f, v_chunks[0], theme);

        // 2. Main area: Split horizontally (Queue Left, Now Playing Right)
        let mid_chunks = Layout::default()
            .direction(Direction::Horizontal)
            .constraints([
                Constraint::Percentage(58),
                Constraint::Percentage(42),
            ])
            .split(v_chunks[1]);

        self.render_queue_panel(f, mid_chunks[0], theme);
        self.render_now_playing_panel(f, mid_chunks[1], theme);

        // 3. Account Linking & Library Sync Modal (Overlay)
        self.account_modal.render(f, area, theme);

        // 4. Interactive Queue Sort Modal (Overlay)
        if self.sort_modal_open {
            self.render_sort_modal(f, area, theme);
        }
    }

    fn render_search_bar(&mut self, f: &mut ratatui::Frame, area: Rect, theme: &ThemePalette) {
        self.hitboxes = StreamingHubHitboxes::default();
        self.hitboxes.search_bar = area;

        let mode_lbl = format!("[ Paste: {} ▾ ]", self.account_modal.playlist_paste_mode.short_label());
        let import_lbl = "[ + Import Playlist ]";
        let saved_count = self.account_modal.saved_playlists_count();
        let saved_lbl = format!("[ Saved ({}) ]", saved_count);

        let right_title = Line::from(vec![
            Span::raw(" "),
            Span::styled(
                mode_lbl.clone(),
                Style::default().fg(theme.secondary).add_modifier(Modifier::BOLD),
            ),
            Span::raw("  "),
            Span::styled(
                import_lbl,
                Style::default().fg(theme.success).add_modifier(Modifier::BOLD),
            ),
            Span::raw("  "),
            Span::styled(
                saved_lbl.clone(),
                Style::default().fg(theme.accent).add_modifier(Modifier::BOLD),
            ),
            Span::raw(" "),
        ])
        .right_aligned();

        // Compute exact top-border hitboxes for the 3 right-aligned Stream playlist buttons
        let saved_w = saved_lbl.chars().count() as u16;
        let import_w = import_lbl.chars().count() as u16;
        let mode_w = mode_lbl.chars().count() as u16;
        let right_edge = area.x.saturating_add(area.width).saturating_sub(2);
        let min_left = area.x.saturating_add(16);
        if right_edge > min_left.saturating_add(saved_w) {
            let saved_x = right_edge.saturating_sub(saved_w);
            self.hitboxes.btn_saved_playlists = Rect::new(saved_x, area.y, saved_w, 1);
            if saved_x > min_left.saturating_add(2 + import_w) {
                let import_x = saved_x.saturating_sub(2 + import_w);
                self.hitboxes.btn_import_playlist = Rect::new(import_x, area.y, import_w, 1);
                if import_x > min_left.saturating_add(2 + mode_w) {
                    let mode_x = import_x.saturating_sub(2 + mode_w);
                    self.hitboxes.btn_paste_mode = Rect::new(mode_x, area.y, mode_w, 1);
                }
            }
        }

        let block = Block::default()
            .title(Span::styled(
                " Search & Stream ",
                Style::default().fg(theme.primary).add_modifier(Modifier::BOLD),
            ))
            .title_top(right_title)
            .borders(Borders::ALL)
            .border_type(ratatui::widgets::BorderType::Rounded)
            .border_style(Style::default().fg(theme.primary));
        let inner = block.inner(area);
        f.render_widget(block, area);

        let input_text = if self.is_editing_search {
            format!("{}_", self.search_input)
        } else if self.search_input.is_empty() {
            "Click here or press [S] to search a song or paste any playlist URL...".to_string()
        } else {
            self.search_input.clone()
        };

        let style = if self.is_editing_search {
            Style::default().fg(Color::Yellow).add_modifier(Modifier::BOLD)
        } else {
            Style::default().fg(theme.text)
        };

        let lines = vec![
            Line::from(vec![
                Span::styled(" [S] Search or Paste Link: ", Style::default().fg(theme.accent).add_modifier(Modifier::BOLD)),
                Span::styled(input_text, style),
            ]),
            Line::from(vec![
                Span::styled(
                    " Supports Spotify, Apple Music, YouTube & YouTube Music — no apps or logins needed",
                    Style::default().fg(theme.text_dim),
                ),
            ]),
        ];

        let p = Paragraph::new(lines);
        f.render_widget(p, inner);
    }

    fn render_queue_panel(&mut self, f: &mut ratatui::Frame, area: Rect, theme: &ThemePalette) {
        self.queue_row_rects.clear();
        let left_title = format!(" Play Queue ({} tracks) ", self.queue.len());
        let short_sort = match self.sort_mode {
            TrackSortMode::PlatformDividers => "Partitioned",
            TrackSortMode::LatestAdded => "Latest",
            TrackSortMode::OldestAdded => "Oldest",
            TrackSortMode::TitleAZ => "Title A-Z",
            TrackSortMode::TitleZA => "Title Z-A",
            TrackSortMode::ArtistAZ => "Artist A-Z",
            TrackSortMode::ArtistZA => "Artist Z-A",
            TrackSortMode::DurationShortest => "Shortest",
            TrackSortMode::DurationLongest => "Longest",
        };
        let sort_btn_text = format!("[ Sort: {} ▾ ]", short_sort);
        let sort_btn_style = if self.sort_modal_open || self.sort_mode == TrackSortMode::PlatformDividers {
            Style::default().fg(theme.accent).add_modifier(Modifier::BOLD)
        } else {
            Style::default().fg(theme.primary).add_modifier(Modifier::BOLD)
        };
        let right_title = Line::from(vec![
            Span::raw(" "),
            Span::styled(sort_btn_text.clone(), sort_btn_style),
            Span::raw(" "),
        ])
        .right_aligned();

        // Compute exact hitbox for the clickable top-border [ Sort: ... ▾ ] button
        let btn_w = sort_btn_text.chars().count() as u16;
        let right_edge = area.x.saturating_add(area.width).saturating_sub(2);
        let min_left = area.x.saturating_add((left_title.chars().count() as u16).min(24) + 1);
        if right_edge > min_left.saturating_add(btn_w) {
            let btn_x = right_edge.saturating_sub(btn_w);
            self.hitboxes.btn_queue_sort = Rect::new(btn_x, area.y, btn_w, 1);
        } else {
            self.hitboxes.btn_queue_sort = Rect::default();
        }

        let block = Block::default()
            .title(Span::styled(
                left_title,
                Style::default().fg(theme.secondary).add_modifier(Modifier::BOLD),
            ))
            .title(right_title)
            .borders(Borders::ALL)
            .border_type(BorderType::Rounded)
            .border_style(Style::default().fg(theme.secondary));
        let inner = block.inner(area);
        f.render_widget(block, area);
        self.queue_list_area = inner;

        if self.queue.is_empty() {
            let empty_p = Paragraph::new("Queue is empty. Press [S] to search any song or paste a playlist link.")
                .alignment(Alignment::Center)
                .style(Style::default().fg(theme.text_dim));
            f.render_widget(empty_p, inner);
            return;
        }

        let total_w = inner.width as usize;
        let idx_w = if self.queue.len() >= 1000 { 6 } else if self.queue.len() >= 100 { 5 } else { 4 };
        let overhead = 2 + idx_w + 9 + 6; // Cursor(2) + Index(idx_w) + 3 * " | "(9) + Duration(6)
        let status_w = 12.min(total_w.saturating_sub(overhead));
        let content_w = total_w.saturating_sub(overhead + status_w);
        let title_w = (content_w * 58 / 100).min(content_w);
        let artist_w = content_w.saturating_sub(title_w);

        let is_divider_mode = self.sort_mode == TrackSortMode::PlatformDividers;

        let mut section_counts = std::collections::HashMap::new();
        if is_divider_mode {
            for item in &self.queue {
                *section_counts.entry((item.service, item.library_name.as_str())).or_insert(0usize) += 1;
            }
        }

        let items: Vec<ListItem> = self
            .queue
            .iter()
            .enumerate()
            .map(|(idx, item)| {
                let is_selected = idx == self.selected_idx;
                let is_current = self.currently_playing_idx == Some(idx);
                let cursor = if is_selected { "> " } else { "  " };

                let dur_str = item
                    .duration_secs
                    .map(|d| format!("{:02}:{:02}", (d / 60).min(99), d % 60))
                    .unwrap_or_else(|| "--:--".to_string());
                let dur_field = format!("{} ", dur_str);

                let raw_status = match &item.status {
                    StreamItemStatus::Playing => "[PLAYING ♫]".to_string(),
                    StreamItemStatus::Paused => "[PAUSED]".to_string(),
                    StreamItemStatus::Resolving => "[RESOLVING]".to_string(),
                    StreamItemStatus::Failed(_) => "[FAILED]".to_string(),
                    _ => item.status.label(),
                };
                let disp_status = pad_display_str(&raw_status, status_w);
                let status_style = match &item.status {
                    StreamItemStatus::Playing => Style::default().fg(theme.success).add_modifier(Modifier::BOLD),
                    StreamItemStatus::Paused => Style::default().fg(Color::Yellow),
                    StreamItemStatus::Resolving => Style::default().fg(Color::Cyan).add_modifier(Modifier::BOLD),
                    StreamItemStatus::Failed(_) => Style::default().fg(Color::LightRed),
                    _ => Style::default().fg(theme.text_dim),
                };
                let status_span = Span::styled(disp_status, status_style);

                let platform_color = match item.service {
                    StreamingService::Spotify => Color::Rgb(30, 215, 96),     // Spotify Green
                    StreamingService::AppleMusic => Color::Rgb(255, 80, 120),  // Apple Music Rose / Coral
                    StreamingService::YouTubeMusic => Color::Rgb(255, 60, 60), // YouTube Red
                    StreamingService::LocalM3u | StreamingService::Unknown => Color::Cyan, // Local / General Cyan
                };

                let disp_idx = format!("#{:>width$} ", idx + 1, width = idx_w.saturating_sub(2));

                let (idx_style, title_style, artist_style) = match self.platform_color_mode {
                    PlatformColorMode::None => {
                        let t_style = if is_current {
                            Style::default().fg(theme.success).add_modifier(Modifier::BOLD)
                        } else if is_selected {
                            Style::default().fg(Color::White).add_modifier(Modifier::BOLD)
                        } else {
                            Style::default().fg(theme.text)
                        };
                        let a_style = Style::default().fg(theme.text_dim);
                        let i_style = Style::default().fg(theme.text_dim);
                        (i_style, t_style, a_style)
                    }
                    PlatformColorMode::Accent => {
                        let t_style = if is_current {
                            Style::default().fg(theme.success).add_modifier(Modifier::BOLD)
                        } else if is_selected {
                            Style::default().fg(Color::White).add_modifier(Modifier::BOLD)
                        } else {
                            Style::default().fg(theme.text)
                        };
                        let a_style = Style::default().fg(theme.text_dim);
                        let i_style = if is_selected {
                            Style::default().fg(platform_color).add_modifier(Modifier::BOLD)
                        } else {
                            Style::default().fg(platform_color).add_modifier(Modifier::BOLD)
                        };
                        (i_style, t_style, a_style)
                    }
                    PlatformColorMode::Full => {
                        let t_style = if is_current {
                            Style::default().fg(theme.success).add_modifier(Modifier::BOLD)
                        } else if is_selected {
                            Style::default().fg(Color::White).add_modifier(Modifier::BOLD)
                        } else {
                            Style::default().fg(platform_color).add_modifier(Modifier::BOLD)
                        };
                        let a_style = if is_selected {
                            Style::default().fg(Color::White)
                        } else {
                            Style::default().fg(platform_color)
                        };
                        let i_style = Style::default().fg(platform_color);
                        (i_style, t_style, a_style)
                    }
                };

                let disp_title = pad_display_str(&item.title, title_w);
                let disp_artist = pad_display_str(&item.artist, artist_w);

                let line = Line::from(vec![
                    Span::styled(cursor, if is_selected { Style::default().fg(theme.accent).add_modifier(Modifier::BOLD) } else { Style::default().fg(theme.text_dim) }),
                    Span::styled(disp_idx, idx_style),
                    Span::styled(disp_title, title_style),
                    Span::styled(" | ", Style::default().fg(theme.border)),
                    Span::styled(disp_artist, artist_style),
                    Span::styled(" | ", Style::default().fg(theme.border)),
                    Span::styled(dur_field, Style::default().fg(theme.accent)),
                    Span::styled(" | ", Style::default().fg(theme.border)),
                    status_span,
                ]);

                let bg_style = if is_selected {
                    Style::default().fg(theme.accent).add_modifier(Modifier::BOLD)
                } else {
                    Style::default()
                };

                let is_section_start = is_divider_mode && (
                    idx == 0
                        || item.service != self.queue[idx - 1].service
                        || item.library_name != self.queue[idx - 1].library_name
                );

                if is_section_start {
                    let section_count = section_counts
                        .get(&(item.service, item.library_name.as_str()))
                        .copied()
                        .unwrap_or(1);

                    let (platform_tag, platform_color) = match item.service {
                        StreamingService::Spotify => ("[SPOTIFY]", Color::Green),
                        StreamingService::AppleMusic => ("[APPLE MUSIC]", Color::Rgb(255, 80, 100)),
                        StreamingService::YouTubeMusic => ("[YOUTUBE MUSIC]", Color::LightRed),
                        _ => ("[LIBRARY]", Color::Cyan),
                    };

                    let lib_label = if item.library_name.trim().is_empty() {
                        "Collection".to_string()
                    } else {
                        item.library_name.trim().to_string()
                    };

                    let header_prefix = format!("─── {} {} ({} tracks) ", platform_tag, lib_label, section_count);
                    let prefix_len = unicode_display_width(&header_prefix);
                    let divider_text = if prefix_len >= total_w {
                        truncate_display_str(&header_prefix, total_w)
                    } else {
                        let fill_len = total_w - prefix_len;
                        format!("{}{}", header_prefix, "─".repeat(fill_len))
                    };

                    let divider_line = Line::from(Span::styled(
                        divider_text,
                        Style::default().fg(platform_color).add_modifier(Modifier::BOLD),
                    ));

                    ListItem::new(vec![divider_line, line]).style(bg_style)
                } else {
                    ListItem::new(line).style(bg_style)
                }
            })
            .collect();

        let list_widget = List::new(items).highlight_style(Style::default().add_modifier(Modifier::BOLD));
        f.render_stateful_widget(list_widget, inner, &mut self.queue_list_state);

        // Record exact visible row rectangles (accounting for 2-row Platform Divider items)
        self.queue_row_rects.clear();
        let offset = self.queue_list_state.offset();
        let mut cur_y = inner.y;
        let max_y = inner.y.saturating_add(inner.height);
        for (idx, item) in self.queue.iter().enumerate().skip(offset) {
            if cur_y >= max_y {
                break;
            }
            let is_section_start = is_divider_mode
                && (idx == 0
                    || item.service != self.queue[idx - 1].service
                    || item.library_name != self.queue[idx - 1].library_name);
            let h: u16 = if is_section_start { 2 } else { 1 };
            let clipped = h.min(max_y.saturating_sub(cur_y));
            self.queue_row_rects
                .push((Rect::new(inner.x, cur_y, inner.width, clipped), idx));
            cur_y = cur_y.saturating_add(h);
        }
    }

    fn render_stream_visualizer(
        &self,
        f: &mut ratatui::Frame,
        area: Rect,
        theme: &ThemePalette,
        is_playing: bool,
    ) {
        if area.width < 4 || area.height < 2 {
            return;
        }
        let cols = area.width as usize;
        let rows = area.height as usize;

        // Normalize 32-band dB spectrum (-60..0 dB) into 0.0..1.0 energy values.
        let mut energy = [0.0f32; 32];
        let mut peak_energy = 0.0f32;
        for (i, &db) in self.live_spectrum.iter().enumerate() {
            let norm = ((db + 58.0) / 54.0).clamp(0.0, 1.0);
            energy[i] = norm;
            if norm > peak_energy {
                peak_energy = norm;
            }
        }
        let active_signal = peak_energy > 0.04;
        let phase = self.viz_phase_rad;

        let sample_energy = |t: f32| -> f32 {
            if active_signal {
                let pos = (t.clamp(0.0, 1.0) * 31.0).clamp(0.0, 31.0);
                let idx = pos.floor() as usize;
                let frac = pos - idx as f32;
                let a = energy[idx];
                let b = energy[(idx + 1).min(31)];
                (a + (b - a) * frac).clamp(0.05, 1.0)
            } else if is_playing {
                // Gentle animated wave while track buffers or passes quiet intro
                let w1 = (t * std::f32::consts::TAU * 2.0 + phase).sin() * 0.5 + 0.5;
                let w2 = (t * std::f32::consts::TAU * 3.5 - phase * 0.7).cos() * 0.5 + 0.5;
                0.14 + 0.24 * (w1 * 0.65 + w2 * 0.35)
            } else {
                // Calm standby ripple so the visualizer looks alive even before pressing play
                let w = (t * std::f32::consts::TAU * 1.5 + phase).sin() * 0.5 + 0.5;
                0.10 + 0.12 * w
            }
        };

        let row_color = |r: usize| -> Color {
            if !active_signal && !is_playing {
                return theme.text_dim;
            }
            let ratio = if rows <= 1 {
                0.5
            } else {
                1.0 - (r as f32 / (rows - 1) as f32)
            };
            if ratio >= 0.72 {
                theme.primary
            } else if ratio >= 0.38 {
                theme.accent
            } else {
                theme.secondary
            }
        };

        let mut lines: Vec<Line> = Vec::with_capacity(rows);

        match self.viz_mode {
            NowPlayingVizMode::Wave => {
                // 2x4 Braille filled wave (2 horizontal sub-columns x 4 vertical dots per cell)
                let dot_bits: [[u8; 4]; 2] = [
                    [0x01, 0x02, 0x04, 0x40], // left column top -> bottom
                    [0x08, 0x10, 0x20, 0x80], // right column top -> bottom
                ];
                let sub_w = cols * 2;
                let sub_h = rows * 4;
                let mut heights = vec![0usize; sub_w];
                for (sx, h) in heights.iter_mut().enumerate() {
                    let t = sx as f32 / sub_w.saturating_sub(1).max(1) as f32;
                    let val = sample_energy(t);
                    *h = ((val * sub_h as f32).round() as usize).clamp(1, sub_h);
                }
                for r in 0..rows {
                    let mut row_str = String::with_capacity(cols * 3);
                    for c in 0..cols {
                        let mut bits = 0u8;
                        for dx in 0..2 {
                            let h = heights[c * 2 + dx];
                            for dy in 0..4 {
                                let y_from_bottom = sub_h.saturating_sub(1).saturating_sub(r * 4 + dy);
                                if y_from_bottom < h {
                                    bits |= dot_bits[dx][dy];
                                }
                            }
                        }
                        let ch = if bits == 0 {
                            ' '
                        } else {
                            char::from_u32(0x2800 + bits as u32).unwrap_or(' ')
                        };
                        row_str.push(ch);
                    }
                    let style = if active_signal || is_playing {
                        Style::default().fg(row_color(r)).add_modifier(Modifier::BOLD)
                    } else {
                        Style::default().fg(theme.text_dim)
                    };
                    lines.push(Line::from(Span::styled(row_str, style)));
                }
            }
            NowPlayingVizMode::Bars => {
                // Crisp vertical spectrum columns with 8-level Unicode block precision
                const BLOCKS: [char; 9] = [' ', '▁', '▂', '▃', '▄', '▅', '▆', '▇', '█'];
                let bar_step = if cols >= 24 { 2 } else { 1 };
                let bar_count = (cols / bar_step).max(1);
                let mut bar_levels = vec![0.0f32; bar_count];
                for (bi, lvl) in bar_levels.iter_mut().enumerate() {
                    let t = bi as f32 / bar_count.saturating_sub(1).max(1) as f32;
                    *lvl = sample_energy(t) * rows as f32;
                }
                for r in 0..rows {
                    let row_base = (rows - 1 - r) as f32;
                    let mut row_str = String::with_capacity(cols * 3);
                    for bi in 0..bar_count {
                        let fill = (bar_levels[bi] - row_base).clamp(0.0, 1.0);
                        let idx = (fill * 8.0).round() as usize;
                        row_str.push(BLOCKS[idx.min(8)]);
                        if bar_step == 2 {
                            row_str.push(' ');
                        }
                    }
                    let style = if active_signal || is_playing {
                        Style::default().fg(row_color(r)).add_modifier(Modifier::BOLD)
                    } else {
                        Style::default().fg(theme.text_dim)
                    };
                    lines.push(Line::from(Span::styled(row_str, style)));
                }
            }
            NowPlayingVizMode::Mirror => {
                // Symmetrical center-outward Braille pulse
                let dot_bits: [[u8; 4]; 2] = [
                    [0x01, 0x02, 0x04, 0x40],
                    [0x08, 0x10, 0x20, 0x80],
                ];
                let sub_w = cols * 2;
                let sub_h = rows * 4;
                let mid = (sub_h as f32 - 1.0) * 0.5;
                let mut half_spans = vec![0.0f32; sub_w];
                for (sx, hs) in half_spans.iter_mut().enumerate() {
                    let t = sx as f32 / sub_w.saturating_sub(1).max(1) as f32;
                    // Mirror spectrum horizontally from center outward for a hypnotic pulse
                    let mirrored_t = ((t - 0.5).abs() * 2.0).clamp(0.0, 1.0);
                    *hs = (sample_energy(mirrored_t) * (mid + 0.6)).max(0.6);
                }
                for r in 0..rows {
                    let mut row_str = String::with_capacity(cols * 3);
                    for c in 0..cols {
                        let mut bits = 0u8;
                        for dx in 0..2 {
                            let span = half_spans[c * 2 + dx];
                            for dy in 0..4 {
                                let sy = (r * 4 + dy) as f32;
                                if (sy - mid).abs() <= span {
                                    bits |= dot_bits[dx][dy];
                                }
                            }
                        }
                        let ch = if bits == 0 {
                            ' '
                        } else {
                            char::from_u32(0x2800 + bits as u32).unwrap_or(' ')
                        };
                        row_str.push(ch);
                    }
                    let dist_from_center = ((r as f32) - (rows as f32 - 1.0) * 0.5).abs()
                        / ((rows as f32) * 0.5).max(1.0);
                    let col_color = if !active_signal && !is_playing {
                        theme.text_dim
                    } else if dist_from_center >= 0.55 {
                        theme.primary
                    } else {
                        theme.accent
                    };
                    let style = if active_signal || is_playing {
                        Style::default().fg(col_color).add_modifier(Modifier::BOLD)
                    } else {
                        Style::default().fg(theme.text_dim)
                    };
                    lines.push(Line::from(Span::styled(row_str, style)));
                }
            }
        }

        f.render_widget(Paragraph::new(lines), area);
    }

    fn render_now_playing_panel(&mut self, f: &mut ratatui::Frame, area: Rect, theme: &ThemePalette) {
        let is_playing_now = self
            .currently_playing_idx
            .and_then(|idx| self.queue.get(idx))
            .map(|item| item.status == StreamItemStatus::Playing)
            .unwrap_or(false);
        self.advance_viz_clock(is_playing_now);

        let block = Block::default()
            .title(Span::styled(
                " ♫ Now Playing ",
                Style::default().fg(theme.primary).add_modifier(Modifier::BOLD),
            ))
            .borders(Borders::ALL)
            .border_type(BorderType::Rounded)
            .border_style(Style::default().fg(theme.primary));
        let inner = block.inner(area);
        f.render_widget(block, area);

        if inner.width < 12 || inner.height < 8 {
            return;
        }

        let (title, artist, service, tier, is_playing, is_resolving, has_track) =
            if let Some(idx) = self.currently_playing_idx {
                if let Some(item) = self.queue.get(idx) {
                    (
                        item.title.as_str(),
                        item.artist.as_str(),
                        Some(item.service),
                        item.quality_tier,
                        item.status == StreamItemStatus::Playing,
                        item.status == StreamItemStatus::Resolving,
                        true,
                    )
                } else {
                    ("Ready to Play", "Pick a song or press [S] to search", None, AudioQualityTier::CloudOpus160, false, false, false)
                }
            } else {
                ("Ready to Play", "Pick a song or press [S] to search", None, AudioQualityTier::CloudOpus160, false, false, false)
            };

        let compact_h = inner.height < 19;
        let ctrl_h = if compact_h { 4 } else { 6 };
        let sound_h = if inner.height >= 15 { 5 } else { 0 };
        let sections = Layout::default()
            .direction(Direction::Vertical)
            .constraints([
                Constraint::Length(3),      // 0: Track Hero
                Constraint::Min(4),         // 1: Live Visualizer Card
                Constraint::Length(ctrl_h), // 2: Seek, Transport & Volume
                Constraint::Length(sound_h),// 3: Sound Profile Mini-Card
            ])
            .split(inner);

        let w = inner.width as usize;

        // ── 1. Track Hero ────────────────────────────────────────────────────────
        let title_disp = truncate_display_str(title, w.saturating_sub(2));
        let artist_disp = truncate_display_str(artist, w.saturating_sub(2));

        let (status_dot, status_word, status_color) = if is_resolving {
            ("◌", "Loading...", theme.accent)
        } else if is_playing {
            ("●", "Playing", theme.success)
        } else if has_track {
            ("⏸", "Paused", theme.warning)
        } else {
            ("○", "Standby", theme.text_dim)
        };

        let service_name = match service {
            Some(StreamingService::Spotify) => "Spotify",
            Some(StreamingService::AppleMusic) => "Apple Music",
            Some(StreamingService::YouTubeMusic) => "YouTube",
            Some(StreamingService::LocalM3u) => "Local",
            _ => "Stream",
        };
        let quality_friendly = match tier {
            AudioQualityTier::HiResFlac24 => "Hi-Res Lossless",
            AudioQualityTier::CdFlac16 => "CD Lossless",
            AudioQualityTier::StudioLossy320 => "High Quality",
            AudioQualityTier::CloudOpus160 => "Clear Stream",
            AudioQualityTier::CloudAac128 => "Standard",
        };

        let hero_sub = if has_track {
            Line::from(vec![
                Span::raw(" "),
                Span::styled(
                    format!("{} {}", status_dot, status_word),
                    Style::default().fg(status_color).add_modifier(Modifier::BOLD),
                ),
                Span::styled("  ·  ", Style::default().fg(theme.text_dim)),
                Span::styled(service_name, Style::default().fg(theme.accent).add_modifier(Modifier::BOLD)),
                Span::styled("  ·  ", Style::default().fg(theme.text_dim)),
                Span::styled(
                    truncate_display_str(quality_friendly, w.saturating_sub(24).max(8)),
                    Style::default().fg(theme.secondary),
                ),
            ])
        } else {
            Line::from(vec![
                Span::raw(" "),
                Span::styled("○ Standby", Style::default().fg(theme.text_dim)),
                Span::styled("  ·  ", Style::default().fg(theme.text_dim)),
                Span::styled("Ready to Stream", Style::default().fg(theme.accent)),
            ])
        };

        let hero_lines = vec![
            Line::from(vec![
                Span::raw(" "),
                Span::styled(
                    title_disp,
                    Style::default()
                        .fg(if has_track { theme.text } else { theme.accent })
                        .add_modifier(Modifier::BOLD),
                ),
            ]),
            Line::from(vec![
                Span::raw(" "),
                Span::styled(artist_disp, Style::default().fg(theme.text_dim)),
            ]),
            hero_sub,
        ];
        f.render_widget(Paragraph::new(hero_lines), sections[0]);

        // ── 2. Clickable Live Visualizer Card ────────────────────────────────────
        let viz_area = sections[1];
        self.hitboxes.viz_area = viz_area;
        let viz_title = if viz_area.width >= 44 {
            format!(" Live Visualizer · {} (Click to switch) ", self.viz_mode.label())
        } else {
            format!(" Visualizer · {} ", self.viz_mode.label())
        };
        let viz_block = Block::default()
            .title(Span::styled(
                viz_title,
                Style::default().fg(theme.accent).add_modifier(Modifier::BOLD),
            ))
            .borders(Borders::ALL)
            .border_type(BorderType::Rounded)
            .border_style(Style::default().fg(theme.border));
        let viz_inner = viz_block.inner(viz_area);
        f.render_widget(viz_block, viz_area);
        self.render_stream_visualizer(f, viz_inner, theme, is_playing);

        // ── 3. Seek Bar, Transport Controls & Volume ─────────────────────────────
        let ctrl_area = sections[2];
        let (cur_secs, total_secs) = if let Some(ref p) = self.player {
            p.position()
        } else {
            (0.0, 0.0)
        };
        let vol_pct = if let Some(ref p) = self.player {
            p.volume_pct()
        } else {
            50
        };
        let progress_pct = if total_secs > 0.0 {
            (cur_secs / total_secs).clamp(0.0, 1.0)
        } else {
            0.0
        };

        let cur_str = format!("{:02}:{:02}", (cur_secs as u32) / 60, (cur_secs as u32) % 60);
        let total_str = format!("{:02}:{:02}", (total_secs as u32) / 60, (total_secs as u32) % 60);

        let mut ctrl_lines: Vec<Line> = Vec::with_capacity(ctrl_h as usize);

        // Row 0: Sleek clickable seek bar (` 01:24  ━━━━━━●────────  03:45 `)
        let seek_bar_w = w.saturating_sub(17).clamp(8, 60);
        let knob_idx = ((progress_pct * seek_bar_w.saturating_sub(1) as f32).round() as usize)
            .min(seek_bar_w.saturating_sub(1));
        let filled_str = "━".repeat(knob_idx);
        let empty_str = "─".repeat(seek_bar_w.saturating_sub(knob_idx + 1));
        let seek_y = ctrl_area.y;
        let seek_x = ctrl_area.x.saturating_add(8); // " " + "00:00" + "  "
        self.hitboxes.progress_bar = Rect::new(seek_x, seek_y, seek_bar_w as u16, 1);

        ctrl_lines.push(Line::from(vec![
            Span::raw(" "),
            Span::styled(cur_str, Style::default().fg(theme.text).add_modifier(Modifier::BOLD)),
            Span::raw("  "),
            Span::styled(filled_str, Style::default().fg(theme.primary).add_modifier(Modifier::BOLD)),
            Span::styled("●", Style::default().fg(theme.accent).add_modifier(Modifier::BOLD)),
            Span::styled(empty_str, Style::default().fg(theme.text_dim)),
            Span::raw("  "),
            Span::styled(total_str, Style::default().fg(theme.text_dim)),
        ]));

        if !compact_h {
            ctrl_lines.push(Line::from(""));
        }

        // Transport row: centered [ ⏮ Prev ]  [ ▶ Play / ⏸ Pause ]  [ ⏭ Next ]
        let narrow_ctrl = w < 39;
        let prev_lbl = if narrow_ctrl { "[⏮]" } else { "[ ⏮ Prev ]" };
        let play_lbl = if is_playing {
            if narrow_ctrl { "[⏸ Pause]" } else { "[ ⏸ Pause ]" }
        } else if narrow_ctrl {
            "[▶ Play]"
        } else {
            "[ ▶ Play ]"
        };
        let next_lbl = if narrow_ctrl { "[⏭]" } else { "[ ⏭ Next ]" };
        let gap = if narrow_ctrl { "  " } else { "   " };

        let prev_w = unicode_display_width(prev_lbl);
        let play_w = unicode_display_width(play_lbl);
        let next_w = unicode_display_width(next_lbl);
        let gap_w = gap.len();
        let total_tr_w = prev_w + gap_w + play_w + gap_w + next_w;
        let pad_left = w.saturating_sub(total_tr_w) / 2;

        let tr_y = ctrl_area.y.saturating_add(ctrl_lines.len() as u16);
        let prev_x = ctrl_area.x.saturating_add(pad_left as u16);
        let play_x = prev_x.saturating_add((prev_w + gap_w) as u16);
        let next_x = play_x.saturating_add((play_w + gap_w) as u16);
        self.hitboxes.btn_prev = Rect::new(prev_x, tr_y, prev_w as u16, 1);
        self.hitboxes.btn_play_pause = Rect::new(play_x, tr_y, play_w as u16, 1);
        self.hitboxes.btn_next = Rect::new(next_x, tr_y, next_w as u16, 1);

        let play_color = if is_playing { theme.success } else { theme.accent };
        ctrl_lines.push(Line::from(vec![
            Span::raw(" ".repeat(pad_left)),
            Span::styled(prev_lbl, Style::default().fg(theme.text).add_modifier(Modifier::BOLD)),
            Span::raw(gap),
            Span::styled(play_lbl, Style::default().fg(play_color).add_modifier(Modifier::BOLD)),
            Span::raw(gap),
            Span::styled(next_lbl, Style::default().fg(theme.text).add_modifier(Modifier::BOLD)),
        ]));

        // Mode pills row: centered [ Shuffle: OFF ]   [ Repeat: Off ]
        let shuf_lbl = if self.shuffle { "[ Shuffle: ON ]" } else { "[ Shuffle: OFF ]" };
        let rep_lbl = format!("[ Repeat: {} ]", self.loop_mode.short_label());
        let pill_gap = if w < 38 { "  " } else { "   " };
        let shuf_w = shuf_lbl.chars().count();
        let rep_w = rep_lbl.chars().count();
        let pills_w = shuf_w + pill_gap.len() + rep_w;
        let pill_pad = w.saturating_sub(pills_w) / 2;

        let pill_y = ctrl_area.y.saturating_add(ctrl_lines.len() as u16);
        let shuf_x = ctrl_area.x.saturating_add(pill_pad as u16);
        let rep_x = shuf_x.saturating_add((shuf_w + pill_gap.len()) as u16);
        self.hitboxes.btn_shuffle = Rect::new(shuf_x, pill_y, shuf_w as u16, 1);
        self.hitboxes.btn_loop = Rect::new(rep_x, pill_y, rep_w as u16, 1);

        let shuf_style = if self.shuffle {
            Style::default().fg(theme.success).add_modifier(Modifier::BOLD)
        } else {
            Style::default().fg(theme.text_dim)
        };
        let rep_style = match self.loop_mode {
            LoopMode::Off => Style::default().fg(theme.text_dim),
            LoopMode::Single => Style::default().fg(theme.primary).add_modifier(Modifier::BOLD),
            LoopMode::All => Style::default().fg(theme.accent).add_modifier(Modifier::BOLD),
        };
        ctrl_lines.push(Line::from(vec![
            Span::raw(" ".repeat(pill_pad)),
            Span::styled(shuf_lbl, shuf_style),
            Span::raw(pill_gap),
            Span::styled(rep_lbl, rep_style),
        ]));

        if !compact_h {
            ctrl_lines.push(Line::from(""));
        }

        // Volume row: ` Vol  [ - ]  ━━━━━●────  50%  [ + ] `
        let vol_y = ctrl_area.y.saturating_add(ctrl_lines.len() as u16);
        let vol_prefix = " Vol  ";
        let minus_lbl = "[ - ]";
        let plus_lbl = "[ + ]";
        let pct_lbl = format!("{:>3}%", vol_pct);
        let v_overhead = vol_prefix.len() + minus_lbl.len() + 2 + 2 + pct_lbl.len() + 2 + plus_lbl.len() + 1;
        let v_bar_w = w.saturating_sub(v_overhead).clamp(6, 36);
        let v_knob = (((vol_pct as f32 / 100.0) * v_bar_w.saturating_sub(1) as f32).round() as usize)
            .min(v_bar_w.saturating_sub(1));
        let v_filled = "━".repeat(v_knob);
        let v_empty = "─".repeat(v_bar_w.saturating_sub(v_knob + 1));

        let minus_x = ctrl_area.x.saturating_add(vol_prefix.len() as u16);
        let vbar_x = minus_x.saturating_add((minus_lbl.len() + 2) as u16);
        let plus_x = vbar_x.saturating_add((v_bar_w + 2 + pct_lbl.len() + 2) as u16);
        self.hitboxes.btn_vol_down = Rect::new(minus_x, vol_y, minus_lbl.len() as u16, 1);
        self.hitboxes.vol_bar = Rect::new(vbar_x, vol_y, v_bar_w as u16, 1);
        self.hitboxes.btn_vol_up = Rect::new(plus_x, vol_y, plus_lbl.len() as u16, 1);

        let vol_color = if vol_pct > 85 { theme.warning } else { theme.success };
        ctrl_lines.push(Line::from(vec![
            Span::styled(vol_prefix, Style::default().fg(theme.text_dim)),
            Span::styled(minus_lbl, Style::default().fg(theme.text).add_modifier(Modifier::BOLD)),
            Span::raw("  "),
            Span::styled(v_filled, Style::default().fg(vol_color).add_modifier(Modifier::BOLD)),
            Span::styled("●", Style::default().fg(theme.accent).add_modifier(Modifier::BOLD)),
            Span::styled(v_empty, Style::default().fg(theme.text_dim)),
            Span::raw("  "),
            Span::styled(pct_lbl, Style::default().fg(vol_color).add_modifier(Modifier::BOLD)),
            Span::raw("  "),
            Span::styled(plus_lbl, Style::default().fg(theme.text).add_modifier(Modifier::BOLD)),
        ]));

        f.render_widget(Paragraph::new(ctrl_lines), ctrl_area);

        // ── 4. Plain-English Sound Profile Mini-Card ─────────────────────────────
        if sound_h >= 5 {
            let sound_area = sections[3];
            let sound_block = Block::default()
                .title(Span::styled(
                    " Sound Profile ",
                    Style::default().fg(theme.accent).add_modifier(Modifier::BOLD),
                ))
                .borders(Borders::ALL)
                .border_type(BorderType::Rounded)
                .border_style(Style::default().fg(theme.border));
            let s_inner = sound_block.inner(sound_area);
            f.render_widget(sound_block, sound_area);

            if s_inner.width >= 16 && s_inner.height >= 3 {
                let sw = s_inner.width as usize;

                // Row 0: ` Style  : ◀ <Preset Name> ▶`
                let preset_raw = if self.dsp_telemetry.active_preset_name.is_empty() {
                    "Audiophile Reference"
                } else {
                    &self.dsp_telemetry.active_preset_name
                };
                let preset_clean = preset_raw.replace(" (Pure Direct)", "");
                let style_prefix = " Style  : ";
                let max_preset_w = sw.saturating_sub(style_prefix.len() + 6).max(6);
                let preset_disp = truncate_display_str(&preset_clean, max_preset_w);
                let preset_disp_w = unicode_display_width(&preset_disp);

                let prev_arrow_x = s_inner.x.saturating_add(style_prefix.len() as u16);
                let next_arrow_x = prev_arrow_x.saturating_add((2 + preset_disp_w + 1) as u16);
                self.hitboxes.btn_preset_prev = Rect::new(prev_arrow_x, s_inner.y, 2, 1);
                self.hitboxes.btn_preset_next = Rect::new(next_arrow_x, s_inner.y, 2, 1);

                // Row 1: ` Sound  : ● <Effects Summary>  [ Tune EQ ▸ ]`
                let tune_lbl = "[ Tune EQ ▸ ]";
                let tune_w = unicode_display_width(tune_lbl);
                let sound_prefix = " Sound  : ";
                let summary_raw = if self.dsp_telemetry.is_bypassed {
                    "Original Sound"
                } else if self.dsp_telemetry.active_effects_summary.is_empty() {
                    "Clean Direct"
                } else {
                    &self.dsp_telemetry.active_effects_summary
                };
                let max_sum_w = sw.saturating_sub(sound_prefix.len() + 2 + tune_w + 2).max(6);
                let sum_disp = truncate_display_str(summary_raw, max_sum_w);
                let sum_disp_w = unicode_display_width(&sum_disp);
                let left_used = sound_prefix.len() + 2 + sum_disp_w;
                let tune_pad = sw.saturating_sub(left_used + tune_w + 1).max(1);
                let tune_x = s_inner.x.saturating_add((left_used + tune_pad) as u16);
                if tune_x + tune_w as u16 <= s_inner.x + s_inner.width {
                    self.hitboxes.btn_tune_eq = Rect::new(tune_x, s_inner.y + 1, tune_w as u16, 1);
                }

                // Row 2: ` Engine : ● Active  (Click to Bypass)`
                let engine_prefix = " Engine : ";
                let (eng_lbl, eng_color) = if self.dsp_telemetry.is_bypassed {
                    if sw >= 38 {
                        ("○ Bypassed  (Click to Enable)", theme.warning)
                    } else {
                        ("○ Bypassed", theme.warning)
                    }
                } else if sw >= 38 {
                    ("● Active  (Click to Bypass)", theme.success)
                } else {
                    ("● Active", theme.success)
                };
                let eng_x = s_inner.x.saturating_add(engine_prefix.len() as u16);
                let eng_w = unicode_display_width(eng_lbl) as u16;
                self.hitboxes.btn_toggle_bypass =
                    Rect::new(eng_x, s_inner.y + 2, eng_w.min(s_inner.width.saturating_sub(engine_prefix.len() as u16)), 1);

                let sound_lines = vec![
                    Line::from(vec![
                        Span::styled(style_prefix, Style::default().fg(theme.text_dim)),
                        Span::styled("◀ ", Style::default().fg(theme.accent).add_modifier(Modifier::BOLD)),
                        Span::styled(preset_disp, Style::default().fg(theme.text).add_modifier(Modifier::BOLD)),
                        Span::styled(" ▶", Style::default().fg(theme.accent).add_modifier(Modifier::BOLD)),
                    ]),
                    Line::from(vec![
                        Span::styled(sound_prefix, Style::default().fg(theme.text_dim)),
                        Span::styled(
                            if self.dsp_telemetry.is_bypassed { "○ " } else { "● " },
                            Style::default()
                                .fg(if self.dsp_telemetry.is_bypassed { theme.warning } else { theme.success })
                                .add_modifier(Modifier::BOLD),
                        ),
                        Span::styled(sum_disp, Style::default().fg(theme.secondary).add_modifier(Modifier::BOLD)),
                        Span::raw(" ".repeat(tune_pad)),
                        Span::styled(tune_lbl, Style::default().fg(theme.primary).add_modifier(Modifier::BOLD)),
                    ]),
                    Line::from(vec![
                        Span::styled(engine_prefix, Style::default().fg(theme.text_dim)),
                        Span::styled(eng_lbl, Style::default().fg(eng_color).add_modifier(Modifier::BOLD)),
                    ]),
                ];
                f.render_widget(Paragraph::new(sound_lines), s_inner);
            }
        }
    }

    fn render_sort_modal(&mut self, f: &mut ratatui::Frame, area: Rect, theme: &ThemePalette) {
        let popup_w = 52u16.min(area.width.saturating_sub(2));
        let popup_h = 18u16.min(area.height.saturating_sub(2));

        // Anchor directly beneath [ Sort: ... ▾ ] on the Play Queue border (right-aligned),
        // clamped safely inside `area`; fallback to centered if anchor is unset.
        let (modal_x, modal_y) = if self.hitboxes.btn_queue_sort.width > 0 {
            let anchor = self.hitboxes.btn_queue_sort;
            let right_aligned_x = anchor
                .x
                .saturating_add(anchor.width)
                .saturating_sub(popup_w);
            let max_x = area.x.saturating_add(area.width).saturating_sub(popup_w);
            let x = right_aligned_x.max(area.x).min(max_x);
            let below_y = anchor.y.saturating_add(1);
            let max_y = area.y.saturating_add(area.height).saturating_sub(popup_h);
            let y = below_y.max(area.y).min(max_y);
            (x, y)
        } else {
            (
                area.x.saturating_add(area.width.saturating_sub(popup_w) / 2),
                area.y.saturating_add(area.height.saturating_sub(popup_h) / 2),
            )
        };

        let modal_area = Rect::new(modal_x, modal_y, popup_w, popup_h);
        self.hitboxes.sort_modal_rect = modal_area;
        self.hitboxes.sort_mode_rows = [Rect::default(); 9];
        self.hitboxes.sort_platform_pills = [Rect::default(); 3];
        self.hitboxes.sort_subsort_pills = [Rect::default(); 6];
        self.hitboxes.sort_color_pills = [Rect::default(); 3];
        f.render_widget(Clear, modal_area);

        let block = Block::default()
            .title(Span::styled(
                " Sort & Partition Queue ",
                Style::default().fg(theme.accent).add_modifier(Modifier::BOLD),
            ))
            .borders(Borders::ALL)
            .border_type(BorderType::Rounded)
            .border_style(Style::default().fg(theme.accent));
        let inner = block.inner(modal_area);
        f.render_widget(block, modal_area);

        if inner.width < 12 || inner.height < 6 {
            return;
        }

        let inner_w = inner.width as usize;
        let max_y = inner.y.saturating_add(inner.height);
        let mut lines: Vec<Line> = Vec::new();

        // Helper to push a clickable sort mode row mapped to its canonical `modes` index (0..9)
        let mut push_mode_row = |lines_out: &mut Vec<Line<'static>>, mode_idx: usize, mode: TrackSortMode, label: &str, emphasize: bool| {
            let row_y = inner.y.saturating_add(lines_out.len() as u16);
            if row_y < max_y {
                self.hitboxes.sort_mode_rows[mode_idx] = Rect::new(inner.x, row_y, inner.width, 1);
            }
            let is_sel = mode_idx == self.sort_modal_selected_idx;
            let is_active = mode == self.sort_mode;
            let cursor = if is_sel { "▸ " } else { "  " };
            let dot = if is_active { "● " } else { "  " };
            let text_style = if is_sel {
                Style::default().fg(theme.accent).add_modifier(Modifier::BOLD)
            } else if is_active {
                Style::default().fg(theme.success).add_modifier(Modifier::BOLD)
            } else if emphasize {
                Style::default().fg(theme.primary).add_modifier(Modifier::BOLD)
            } else {
                Style::default().fg(theme.text)
            };
            let dot_style = if is_active {
                Style::default().fg(theme.success).add_modifier(Modifier::BOLD)
            } else {
                Style::default().fg(theme.text_dim)
            };
            lines_out.push(Line::from(vec![
                Span::styled(cursor, Style::default().fg(theme.accent).add_modifier(Modifier::BOLD)),
                Span::styled(dot, dot_style),
                Span::styled(truncate_display_str(label, inner_w.saturating_sub(4)), text_style),
            ]));
        };

        // 1. First-class Partition option pinned prominently at top (canonical index 8)
        push_mode_row(&mut lines, 8, TrackSortMode::PlatformDividers, "Partition by Platform & Playlist", true);

        // Thin separator
        let sep_len = inner_w.saturating_sub(2);
        lines.push(Line::from(Span::styled(
            format!(" {}", "─".repeat(sep_len)),
            Style::default().fg(theme.border),
        )));

        // 2. Standard 8 sort modes (canonical indices 0..8)
        let standard_modes = [
            (0usize, TrackSortMode::LatestAdded, "Latest Added"),
            (1usize, TrackSortMode::OldestAdded, "Oldest Added"),
            (2usize, TrackSortMode::TitleAZ, "Title (A - Z)"),
            (3usize, TrackSortMode::TitleZA, "Title (Z - A)"),
            (4usize, TrackSortMode::ArtistAZ, "Artist (A - Z)"),
            (5usize, TrackSortMode::ArtistZA, "Artist (Z - A)"),
            (6usize, TrackSortMode::DurationShortest, "Shortest First"),
            (7usize, TrackSortMode::DurationLongest, "Longest First"),
        ];
        for (idx, mode, label) in standard_modes {
            push_mode_row(&mut lines, idx, mode, label, false);
        }

        // 3. Partition Settings header
        let hdr_prefix = " ── Partition Settings ";
        let hdr_fill = inner_w.saturating_sub(unicode_display_width(hdr_prefix) + 1);
        lines.push(Line::from(Span::styled(
            format!("{}{}", hdr_prefix, "─".repeat(hdr_fill)),
            Style::default().fg(theme.secondary).add_modifier(Modifier::BOLD),
        )));

        // 4. First platform pills: [Spotify] [Apple] [YouTube]
        let plat_y = inner.y.saturating_add(lines.len() as u16);
        let plat_prefix = " First : ";
        let mut cur_x = inner.x.saturating_add(plat_prefix.chars().count() as u16);
        let plat_specs = [
            (DividerPlatformPriority::SpotifyFirst, "Spotify", Color::Rgb(30, 215, 96)),
            (DividerPlatformPriority::AppleMusicFirst, "Apple", Color::Rgb(255, 80, 120)),
            (DividerPlatformPriority::YouTubeFirst, "YouTube", Color::LightRed),
        ];
        let mut plat_spans = vec![Span::styled(plat_prefix, Style::default().fg(theme.text_dim))];
        for (i, (prio, name, color)) in plat_specs.iter().enumerate() {
            let active = self.divider_platform_priority == *prio;
            let pill = if active { format!("[●{}]", name) } else { format!("[{}]", name) };
            let w = pill.chars().count() as u16;
            if plat_y < max_y && cur_x.saturating_add(w) <= inner.x.saturating_add(inner.width) {
                self.hitboxes.sort_platform_pills[i] = Rect::new(cur_x, plat_y, w, 1);
            }
            let st = if active {
                Style::default().fg(*color).add_modifier(Modifier::BOLD)
            } else {
                Style::default().fg(theme.text_dim)
            };
            plat_spans.push(Span::styled(pill, st));
            cur_x = cur_x.saturating_add(w);
            if i + 1 < plat_specs.len() {
                plat_spans.push(Span::raw(" "));
                cur_x = cur_x.saturating_add(1);
            }
        }
        lines.push(Line::from(plat_spans));

        // 5. Inside-group sort pills (row 1: Newest, Oldest, Artist, Title)
        let sub1_y = inner.y.saturating_add(lines.len() as u16);
        let sub1_prefix = " Inside: ";
        let mut cur_x = inner.x.saturating_add(sub1_prefix.chars().count() as u16);
        let sub_row1 = [
            (0usize, DividerSubSort::LatestAdded, "Newest"),
            (1usize, DividerSubSort::OldestAdded, "Oldest"),
            (2usize, DividerSubSort::ArtistAZ, "Artist"),
            (3usize, DividerSubSort::TitleAZ, "Title"),
        ];
        let mut sub1_spans = vec![Span::styled(sub1_prefix, Style::default().fg(theme.text_dim))];
        for (pos, (pill_idx, sub, name)) in sub_row1.iter().enumerate() {
            let active = self.divider_sub_sort == *sub;
            let pill = if active { format!("[●{}]", name) } else { format!("[{}]", name) };
            let w = pill.chars().count() as u16;
            if sub1_y < max_y && cur_x.saturating_add(w) <= inner.x.saturating_add(inner.width) {
                self.hitboxes.sort_subsort_pills[*pill_idx] = Rect::new(cur_x, sub1_y, w, 1);
            }
            let st = if active {
                Style::default().fg(theme.accent).add_modifier(Modifier::BOLD)
            } else {
                Style::default().fg(theme.text_dim)
            };
            sub1_spans.push(Span::styled(pill, st));
            cur_x = cur_x.saturating_add(w);
            if pos + 1 < sub_row1.len() {
                sub1_spans.push(Span::raw(" "));
                cur_x = cur_x.saturating_add(1);
            }
        }
        lines.push(Line::from(sub1_spans));

        // 6. Inside-group sort pills (row 2: Short, Long)
        let sub2_y = inner.y.saturating_add(lines.len() as u16);
        let sub2_prefix = "         ";
        let mut cur_x = inner.x.saturating_add(sub2_prefix.chars().count() as u16);
        let sub_row2 = [
            (4usize, DividerSubSort::DurationShortest, "Short"),
            (5usize, DividerSubSort::DurationLongest, "Long"),
        ];
        let mut sub2_spans = vec![Span::raw(sub2_prefix)];
        for (pos, (pill_idx, sub, name)) in sub_row2.iter().enumerate() {
            let active = self.divider_sub_sort == *sub;
            let pill = if active { format!("[●{}]", name) } else { format!("[{}]", name) };
            let w = pill.chars().count() as u16;
            if sub2_y < max_y && cur_x.saturating_add(w) <= inner.x.saturating_add(inner.width) {
                self.hitboxes.sort_subsort_pills[*pill_idx] = Rect::new(cur_x, sub2_y, w, 1);
            }
            let st = if active {
                Style::default().fg(theme.accent).add_modifier(Modifier::BOLD)
            } else {
                Style::default().fg(theme.text_dim)
            };
            sub2_spans.push(Span::styled(pill, st));
            cur_x = cur_x.saturating_add(w);
            if pos + 1 < sub_row2.len() {
                sub2_spans.push(Span::raw(" "));
                cur_x = cur_x.saturating_add(1);
            }
        }
        lines.push(Line::from(sub2_spans));

        // 7. Row Color pills: [Off] [Accent] [Full Row]
        let col_y = inner.y.saturating_add(lines.len() as u16);
        let col_prefix = " Colors: ";
        let mut cur_x = inner.x.saturating_add(col_prefix.chars().count() as u16);
        let color_specs = [
            (PlatformColorMode::None, "Off", theme.text),
            (PlatformColorMode::Accent, "Accent", theme.warning),
            (PlatformColorMode::Full, "Full Row", theme.success),
        ];
        let mut col_spans = vec![Span::styled(col_prefix, Style::default().fg(theme.text_dim))];
        for (i, (mode, name, color)) in color_specs.iter().enumerate() {
            let active = self.platform_color_mode == *mode;
            let pill = if active { format!("[●{}]", name) } else { format!("[{}]", name) };
            let w = pill.chars().count() as u16;
            if col_y < max_y && cur_x.saturating_add(w) <= inner.x.saturating_add(inner.width) {
                self.hitboxes.sort_color_pills[i] = Rect::new(cur_x, col_y, w, 1);
            }
            let st = if active {
                Style::default().fg(*color).add_modifier(Modifier::BOLD)
            } else {
                Style::default().fg(theme.text_dim)
            };
            col_spans.push(Span::styled(pill, st));
            cur_x = cur_x.saturating_add(w);
            if i + 1 < color_specs.len() {
                col_spans.push(Span::raw(" "));
                cur_x = cur_x.saturating_add(1);
            }
        }
        lines.push(Line::from(col_spans));

        // 8. Footer hint
        lines.push(Line::from(vec![
            Span::styled(" Click any option · ", Style::default().fg(theme.text_dim)),
            Span::styled("[Esc]", Style::default().fg(theme.accent).add_modifier(Modifier::BOLD)),
            Span::styled(" Close", Style::default().fg(theme.text_dim)),
        ]));

        f.render_widget(Paragraph::new(lines), inner);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::harvest::library_sync::DiscoveredTrackItem;

    #[test]
    fn test_streaming_hub_initialization() {
        let state = StreamingHubState::new();
        assert!(state.queue.is_empty());
        assert_eq!(state.selected_idx, 0);
        assert!(!state.is_capturing_input());
    }

    #[test]
    fn test_enqueue_plain_query_and_navigation() {
        let mut state = StreamingHubState::new();
        state.enqueue_plain_query("Daft Punk - One More Time", StreamingService::Spotify);
        assert_eq!(state.queue.len(), 1);
        assert_eq!(state.queue[0].title, "One More Time");
        assert_eq!(state.queue[0].artist, "Daft Punk");

        state.enqueue_plain_query("The Weeknd - Blinding Lights", StreamingService::AppleMusic);
        assert_eq!(state.queue.len(), 2);

        // Navigate
        state.handle_key(KeyCode::Up);
        assert_eq!(state.selected_idx, 0);

        state.handle_key(KeyCode::Down);
        assert_eq!(state.selected_idx, 1);
    }

    #[test]
    fn test_remove_track_from_queue() {
        let mut state = StreamingHubState::new();
        state.enqueue_plain_query("Track 1 - Song 1", StreamingService::Unknown);
        state.enqueue_plain_query("Track 2 - Song 2", StreamingService::Unknown);

        state.selected_idx = 0;
        state.handle_key(KeyCode::Char('d'));
        assert_eq!(state.queue.len(), 1);
        assert_eq!(state.queue[0].title, "Song 2");

        // Capital 'D' (Shift+D for DAC cycling) must NOT remove tracks or stop playback
        state.handle_key(KeyCode::Char('D'));
        assert_eq!(state.queue.len(), 1, "Capital 'D' must not remove tracks from queue");
        assert_eq!(state.queue[0].title, "Song 2");
    }

    #[test]
    fn test_account_sync_modal_toggle_and_paste() {
        let mut state = StreamingHubState::new_clean();
        assert!(!state.account_modal.is_open);
        assert!(!state.is_capturing_input());

        // Press 'L' to toggle modal open
        state.handle_key(KeyCode::Char('l'));
        assert!(state.account_modal.is_open);
        assert!(state.is_capturing_input());

        // Set focused field to Spotify input
        state.account_modal.focused_field = 0;
        state.paste("https://open.spotify.com/user/audiophile_master");
        assert_eq!(state.account_modal.spotify_input, "https://open.spotify.com/user/audiophile_master");

        // Tab to Apple Music field (field 1)
        state.handle_key(KeyCode::Tab);
        assert_eq!(state.account_modal.focused_field, 1);
        state.paste("https://music.apple.com/profile/sound_engineer");
        assert_eq!(state.account_modal.apple_input, "https://music.apple.com/profile/sound_engineer");

        // Press Esc to close
        state.handle_key(KeyCode::Esc);
        assert!(!state.account_modal.is_open);
    }

    #[test]
    fn test_library_sync_deduplication_and_organization() {
        let tracks = vec![
            StreamQueueItem {
                title: "One More Time (Official Video)".to_string(),
                artist: "Daft Punk".to_string(),
                album: "Discovery".to_string(),
                duration_secs: Some(320),
                quality_tier: AudioQualityTier::CloudOpus160,
                service: StreamingService::Spotify,
                source_query: "Daft Punk - One More Time".to_string(),
                status: StreamItemStatus::Queued,
                audio_file_path: None,
                library_name: "Discovery Album".to_string(),
                added_order: 1,
            },
            StreamQueueItem {
                title: "One More Time".to_string(),
                artist: "Daft Punk".to_string(),
                album: "Discovery".to_string(),
                duration_secs: Some(320),
                quality_tier: AudioQualityTier::CloudOpus160,
                service: StreamingService::AppleMusic,
                source_query: "Daft Punk - One More Time".to_string(),
                status: StreamItemStatus::Queued,
                audio_file_path: None,
                library_name: "Discovery Album".to_string(),
                added_order: 2,
            },
            StreamQueueItem {
                title: "Blinding Lights [Remastered]".to_string(),
                artist: "The Weeknd".to_string(),
                album: "After Hours".to_string(),
                duration_secs: Some(200),
                quality_tier: AudioQualityTier::CloudOpus160,
                service: StreamingService::YouTubeMusic,
                source_query: "The Weeknd - Blinding Lights".to_string(),
                status: StreamItemStatus::Queued,
                audio_file_path: None,
                library_name: "After Hours Album".to_string(),
                added_order: 3,
            },
            StreamQueueItem {
                title: "Around the World".to_string(),
                artist: "Daft Punk".to_string(),
                album: "Homework".to_string(),
                duration_secs: Some(240),
                quality_tier: AudioQualityTier::CloudOpus160,
                service: StreamingService::Spotify,
                source_query: "Daft Punk - Around the World".to_string(),
                status: StreamItemStatus::Queued,
                audio_file_path: None,
                library_name: "Homework Album".to_string(),
                added_order: 4,
            },
        ];

        let organized = LibrarySyncEngine::deduplicate_and_organize_tracks(tracks, true, TrackSortMode::ArtistAZ);
        // Duplicate "One More Time" should be merged, leaving 3 unique tracks
        assert_eq!(organized.len(), 3);

        // Sorted by Artist A-Z ("Daft Punk" before "The Weeknd")
        assert_eq!(organized[0].artist, "Daft Punk");
        assert_eq!(organized[1].artist, "Daft Punk");
        assert_eq!(organized[2].artist, "The Weeknd");

        // Within Daft Punk, sorted by Album ("Discovery" before "Homework")
        assert_eq!(organized[0].album, "Discovery");
        assert_eq!(organized[1].album, "Homework");
    }

    #[test]
    fn test_account_modal_import_into_queue() {
        let mut state = StreamingHubState::new();
        state.account_modal.is_open = true;

        let track_items = vec![
            crate::harvest::library_sync::DiscoveredTrackItem {
                id: "track_1".to_string(),
                title: "One More Time".to_string(),
                artist: "Daft Punk".to_string(),
                album: "Discovery".to_string(),
                duration_secs: Some(320),
                is_selected: true,
                library_name: "Discovery Album".to_string(),
                service: StreamingService::Spotify,
                added_order: 1,
            },
            crate::harvest::library_sync::DiscoveredTrackItem {
                id: "track_2".to_string(),
                title: "Blinding Lights".to_string(),
                artist: "The Weeknd".to_string(),
                album: "After Hours".to_string(),
                duration_secs: Some(200),
                is_selected: true,
                library_name: "After Hours Album".to_string(),
                service: StreamingService::AppleMusic,
                added_order: 2,
            },
        ];

        let action = AccountModalAction::ImportTracks(track_items, true, TrackSortMode::ArtistAZ);
        state.account_modal.is_open = true;
        match action {
            AccountModalAction::ImportTracks(tracks, dedup, sort) => {
                let mut all_items = Vec::new();
                for t in tracks {
                    all_items.push(StreamQueueItem {
                        title: t.title.clone(),
                        artist: t.artist.clone(),
                        album: t.album,
                        duration_secs: t.duration_secs,
                        quality_tier: AudioQualityTier::CloudOpus160,
                        service: t.service,
                        source_query: format!("{} - {}", t.artist, t.title),
                        status: StreamItemStatus::Queued,
                        audio_file_path: None,
                        library_name: t.library_name,
                        added_order: t.added_order,
                    });
                }
                let organized = LibrarySyncEngine::deduplicate_and_organize_tracks(all_items, dedup, sort);
                for item in organized {
                    state.queue.push(item);
                }
                state.apply_sort_mode(sort);
            }
            _ => {}
        }

        assert_eq!(state.sort_mode, TrackSortMode::ArtistAZ);
        assert_eq!(state.queue.len(), 2);
        assert_eq!(state.queue[0].artist, "Daft Punk");
        assert_eq!(state.queue[1].artist, "The Weeknd");
    }

    #[test]
    fn test_streaming_queue_sort_hotkey_cycles_and_tracks_indices() {
        let mut state = StreamingHubState::new();
        state.queue.push(StreamQueueItem {
            title: "Song B".to_string(),
            artist: "Zebra".to_string(),
            album: "Album".to_string(),
            duration_secs: Some(300),
            quality_tier: AudioQualityTier::CloudOpus160,
            service: StreamingService::Unknown,
            source_query: "query".to_string(),
            status: StreamItemStatus::Queued,
            audio_file_path: None,
            library_name: "Test".to_string(),
            added_order: 1,
        });
        state.queue.push(StreamQueueItem {
            title: "Song A".to_string(),
            artist: "Alpha".to_string(),
            album: "Album".to_string(),
            duration_secs: Some(150),
            quality_tier: AudioQualityTier::CloudOpus160,
            service: StreamingService::Unknown,
            source_query: "query".to_string(),
            status: StreamItemStatus::Queued,
            audio_file_path: None,
            library_name: "Test".to_string(),
            added_order: 2,
        });

        state.currently_playing_idx = Some(0); // Playing Zebra
        state.selected_idx = 1; // Selected Alpha

        // Default sort_mode is LatestAdded
        assert_eq!(state.sort_mode, TrackSortMode::LatestAdded);
        assert!(!state.sort_modal_open);

        // Press 'o' -> Opens Sort Modal
        state.handle_key(KeyCode::Char('o'));
        assert!(state.sort_modal_open);
        assert!(state.is_capturing_input());

        // Press '3' -> TitleAZ ("Song A", then "Song B") directly
        state.handle_key(KeyCode::Char('3'));
        assert!(!state.sort_modal_open);
        assert_eq!(state.sort_mode, TrackSortMode::TitleAZ);
        assert_eq!(state.queue[0].title, "Song A");
        assert_eq!(state.queue[1].title, "Song B");
        // Check that currently_playing_idx and selected_idx tracked the items
        assert_eq!(state.currently_playing_idx, Some(1)); // Zebra moved to index 1
        assert_eq!(state.selected_idx, 0); // Alpha moved to index 0

        // Open modal again and press 'o' to cycle mode
        state.handle_key(KeyCode::Char('o'));
        assert!(state.sort_modal_open);
        state.handle_key(KeyCode::Char('o')); // cycles to TitleZA
        assert_eq!(state.sort_mode, TrackSortMode::TitleZA);
        assert_eq!(state.queue[0].title, "Song B");
        assert_eq!(state.currently_playing_idx, Some(0));

        // Press Esc to dismiss modal
        state.handle_key(KeyCode::Esc);
        assert!(!state.sort_modal_open);
    }

    #[test]
    fn test_streaming_queue_dynamic_truncation() {
        let long_title = "Wrath of The Gods \"Suite\" | Epic Battle Music | BEST Anime Track Ever Recorded";
        let truncated = truncate_display_str(long_title, 20);
        assert!(truncated.chars().count() <= 20);
        assert!(truncated.ends_with('…'));

        let short_title = "Song";
        assert_eq!(truncate_display_str(short_title, 20), "Song");
    }

    #[test]
    fn test_instant_playback_switching_and_stale_rejection() {
        let mut state = StreamingHubState::new();
        state.queue.push(StreamQueueItem {
            title: "Track 1".to_string(),
            artist: "Artist 1".to_string(),
            album: "Album 1".to_string(),
            duration_secs: Some(180),
            quality_tier: AudioQualityTier::CloudOpus160,
            service: StreamingService::Spotify,
            source_query: "Artist 1 - Track 1".to_string(),
            status: StreamItemStatus::Queued,
            audio_file_path: None,
            library_name: "Test".to_string(),
            added_order: 1,
        });
        state.queue.push(StreamQueueItem {
            title: "Track 2".to_string(),
            artist: "Artist 2".to_string(),
            album: "Album 2".to_string(),
            duration_secs: Some(210),
            quality_tier: AudioQualityTier::CloudOpus160,
            service: StreamingService::Spotify,
            source_query: "Artist 2 - Track 2".to_string(),
            status: StreamItemStatus::Queued,
            audio_file_path: None,
            library_name: "Test".to_string(),
            added_order: 2,
        });

        // Trigger play on track 0
        state.play_track_at_index(0);
        assert_eq!(state.currently_playing_idx, Some(0));
        assert_eq!(state.queue[0].status, StreamItemStatus::Resolving);
        let req_1 = state.stream_request_id;
        assert_eq!(req_1, 1);

        // Instantly switch to track 1
        state.play_track_at_index(1);
        assert_eq!(state.currently_playing_idx, Some(1));
        assert_eq!(state.queue[0].status, StreamItemStatus::Queued);
        assert_eq!(state.queue[1].status, StreamItemStatus::Resolving);
        let req_2 = state.stream_request_id;
        assert_eq!(req_2, 2);

        // Stale worker response for req_1 (track 0) arrives
        let _ = state.stream_tx.send(Ok((req_1, 0, PathBuf::from("/tmp/fake_track0.opus"), AudioQualityTier::CloudOpus160, "Opus 160k".to_string())));

        state.poll_stream_worker();

        // Stale worker should not have switched currently_playing_idx back to 0
        assert_eq!(state.currently_playing_idx, Some(1));
        assert_eq!(state.queue[1].status, StreamItemStatus::Resolving);
    }

    #[test]
    fn test_autoplay_queue_advancement() {
        let mut state = StreamingHubState::new();
        let player = Arc::new(TrackPlayer::new(48000.0));
        state.player = Some(player.clone());

        state.queue.push(StreamQueueItem {
            title: "First".to_string(),
            artist: "Band A".to_string(),
            album: "A".to_string(),
            duration_secs: Some(10),
            quality_tier: AudioQualityTier::CloudOpus160,
            service: StreamingService::Spotify,
            source_query: "Band A - First".to_string(),
            status: StreamItemStatus::Playing,
            audio_file_path: None,
            library_name: "Test".to_string(),
            added_order: 1,
        });
        state.queue.push(StreamQueueItem {
            title: "Second".to_string(),
            artist: "Band B".to_string(),
            album: "B".to_string(),
            duration_secs: Some(10),
            quality_tier: AudioQualityTier::CloudOpus160,
            service: StreamingService::Spotify,
            source_query: "Band B - Second".to_string(),
            status: StreamItemStatus::Queued,
            audio_file_path: None,
            library_name: "Test".to_string(),
            added_order: 2,
        });

        state.currently_playing_idx = Some(0);

        // Simulate player finishing first song
        player.set_finished(true);

        // Poll stream worker triggers autoplay advancement
        state.poll_stream_worker();

        // Track 0 is marked completed, and track 1 is selected and resolving
        assert_eq!(state.queue[0].status, StreamItemStatus::Completed);
        assert_eq!(state.currently_playing_idx, Some(1));
        assert_eq!(state.selected_idx, 1);
    }

    #[test]
    fn test_multi_song_jumping_and_direct_numeric_jump() {
        let mut state = StreamingHubState::new();
        for i in 1..=40 {
            state.queue.push(StreamQueueItem {
                title: format!("Song {}", i),
                artist: format!("Artist {}", i),
                album: "Test Album".to_string(),
                duration_secs: Some(180),
                quality_tier: AudioQualityTier::CloudOpus160,
                service: StreamingService::YouTubeMusic,
                source_query: format!("Artist {} - Song {}", i, i),
                status: StreamItemStatus::Queued,
                audio_file_path: None,
                library_name: "Test".to_string(),
                added_order: i as u64,
            });
        }

        // Start playing track 1 (index 0)
        state.play_track_at_index(0);
        assert_eq!(state.currently_playing_idx, Some(0));

        // Jump down 10 tracks with PageDown
        state.handle_key(KeyCode::PageDown);
        assert_eq!(state.selected_idx, 10);

        // Jump down another 10 tracks with PageDown
        state.handle_key(KeyCode::PageDown);
        assert_eq!(state.selected_idx, 20);

        // Jump to end of queue with End
        state.handle_key(KeyCode::End);
        assert_eq!(state.selected_idx, 39);

        // Jump to top with Home
        state.handle_key(KeyCode::Home);
        assert_eq!(state.selected_idx, 0);

        // Test direct numeric jump to track 30: user types '3', '0', then Enter
        state.handle_key(KeyCode::Char('3'));
        assert_eq!(state.jump_input, "3");
        state.handle_key(KeyCode::Char('0'));
        assert_eq!(state.jump_input, "30");
        state.handle_key(KeyCode::Enter);

        // Verify track 30 (0-indexed: index 29) is now active and resolving
        assert_eq!(state.selected_idx, 29);
        assert_eq!(state.currently_playing_idx, Some(29));
        assert_eq!(state.queue[29].status, StreamItemStatus::Resolving);
        assert!(state.jump_input.is_empty());

        // Test out of range jump
        state.handle_key(KeyCode::Char('9'));
        state.handle_key(KeyCode::Char('9'));
        state.handle_key(KeyCode::Enter);
        assert!(state.status_message.contains("out of range"));
        assert_eq!(state.currently_playing_idx, Some(29));
    }

    #[test]
    fn test_loop_mode_cycling_and_single_track_rewind() {
        let mut state = StreamingHubState::new();
        let player = Arc::new(TrackPlayer::new(44100.0));
        state.player = Some(player.clone());

        assert_eq!(state.loop_mode, LoopMode::Off);

        // Press 'R' cycles to LoopMode::Single
        state.handle_key(KeyCode::Char('r'));
        assert_eq!(state.loop_mode, LoopMode::Single);

        // Press 'R' cycles to LoopMode::All
        state.handle_key(KeyCode::Char('r'));
        assert_eq!(state.loop_mode, LoopMode::All);

        // Press 'R' cycles back to LoopMode::Off
        state.handle_key(KeyCode::Char('r'));
        assert_eq!(state.loop_mode, LoopMode::Off);

        // Setup 2 tracks
        state.queue.push(StreamQueueItem {
            title: "Track 1".to_string(),
            artist: "Artist 1".to_string(),
            album: "Album 1".to_string(),
            duration_secs: Some(180),
            quality_tier: AudioQualityTier::CloudOpus160,
            service: StreamingService::Spotify,
            source_query: "Artist 1 - Track 1".to_string(),
            status: StreamItemStatus::Queued,
            audio_file_path: None,
            library_name: "Test".to_string(),
            added_order: 1,
        });
        state.queue.push(StreamQueueItem {
            title: "Track 2".to_string(),
            artist: "Artist 2".to_string(),
            album: "Album 2".to_string(),
            duration_secs: Some(200),
            quality_tier: AudioQualityTier::CloudOpus160,
            service: StreamingService::Spotify,
            source_query: "Artist 2 - Track 2".to_string(),
            status: StreamItemStatus::Queued,
            audio_file_path: None,
            library_name: "Test".to_string(),
            added_order: 2,
        });

        // Set to Single loop
        state.loop_mode = LoopMode::Single;
        state.currently_playing_idx = Some(0);
        state.selected_idx = 0;
        state.queue[0].status = StreamItemStatus::Playing;

        // Simulate track finish
        player.set_finished(true);
        state.poll_stream_worker();

        // With LoopMode::Single, track does NOT advance to index 1; stays on index 0!
        assert_eq!(state.currently_playing_idx, Some(0));
        assert!(state.status_message.contains("Looping Track"));
    }

    #[test]
    fn test_shuffle_mode_toggle_and_navigation() {
        let mut state = StreamingHubState::new();
        assert!(!state.shuffle);

        // Press 'Z' toggles shuffle ON
        state.handle_key(KeyCode::Char('z'));
        assert!(state.shuffle);

        // Press 'Z' toggles shuffle OFF
        state.handle_key(KeyCode::Char('z'));
        assert!(!state.shuffle);

        // Add 5 tracks
        for i in 1..=5 {
            state.queue.push(StreamQueueItem {
                title: format!("Track {}", i),
                artist: format!("Artist {}", i),
                album: "Album".to_string(),
                duration_secs: Some(180),
                quality_tier: AudioQualityTier::CloudOpus160,
                service: StreamingService::Spotify,
                source_query: format!("Artist {} - Track {}", i, i),
                status: StreamItemStatus::Queued,
                audio_file_path: None,
                library_name: "Test".to_string(),
                added_order: i as u64,
            });
        }

        state.shuffle = true;
        state.currently_playing_idx = Some(0);

        // compute_next_index should return a valid index != 0
        let next = state.compute_next_index();
        assert!(next.is_some());
        let next_idx = next.unwrap();
        assert!(next_idx < 5);
        assert_ne!(next_idx, 0);
    }

    #[test]
    fn test_multi_library_last_added_and_oldest_added_unification() {
        let mut state = StreamingHubState::new();

        // Simulate multi-library imported items:
        // Library 1 (Spotify): Track A (oldest, added_order: 100_000), Track B (newest, added_order: 1_000_000)
        // Library 2 (YouTube): Track C (oldest, added_order: 200_000), Track D (newest, added_order: 950_000)
        state.queue = vec![
            StreamQueueItem {
                title: "Track A (Oldest Spotify)".to_string(),
                artist: "Artist A".to_string(),
                album: "Spotify Album".to_string(),
                duration_secs: Some(180),
                quality_tier: AudioQualityTier::CloudOpus160,
                service: StreamingService::Spotify,
                source_query: "query_a".to_string(),
                status: StreamItemStatus::Queued,
                audio_file_path: None,
                library_name: "Spotify Favorites".to_string(),
                added_order: 100_000,
            },
            StreamQueueItem {
                title: "Track B (Newest Spotify)".to_string(),
                artist: "Artist B".to_string(),
                album: "Spotify Album".to_string(),
                duration_secs: Some(200),
                quality_tier: AudioQualityTier::CloudOpus160,
                service: StreamingService::Spotify,
                source_query: "query_b".to_string(),
                status: StreamItemStatus::Queued,
                audio_file_path: None,
                library_name: "Spotify Favorites".to_string(),
                added_order: 1_000_000,
            },
            StreamQueueItem {
                title: "Track C (Oldest YouTube)".to_string(),
                artist: "Artist C".to_string(),
                album: "YT Album".to_string(),
                duration_secs: Some(210),
                quality_tier: AudioQualityTier::CloudOpus160,
                service: StreamingService::YouTubeMusic,
                source_query: "query_c".to_string(),
                status: StreamItemStatus::Queued,
                audio_file_path: None,
                library_name: "YT Favorites".to_string(),
                added_order: 200_000,
            },
            StreamQueueItem {
                title: "Track D (Newest YouTube)".to_string(),
                artist: "Artist D".to_string(),
                album: "YT Album".to_string(),
                duration_secs: Some(220),
                quality_tier: AudioQualityTier::CloudOpus160,
                service: StreamingService::YouTubeMusic,
                source_query: "query_d".to_string(),
                status: StreamItemStatus::Queued,
                audio_file_path: None,
                library_name: "YT Favorites".to_string(),
                added_order: 950_000,
            },
        ];

        // 1. Sort by Latest Added: The newest tracks across all libraries must be together at the top!
        state.apply_sort_mode(TrackSortMode::LatestAdded);
        assert_eq!(state.queue[0].title, "Track B (Newest Spotify)"); // 1_000_000
        assert_eq!(state.queue[1].title, "Track D (Newest YouTube)"); // 950_000
        assert_eq!(state.queue[2].title, "Track C (Oldest YouTube)"); // 200_000
        assert_eq!(state.queue[3].title, "Track A (Oldest Spotify)"); // 100_000

        // 2. Sort by Oldest Added: The oldest tracks across all libraries must be together at the top!
        state.apply_sort_mode(TrackSortMode::OldestAdded);
        assert_eq!(state.queue[0].title, "Track A (Oldest Spotify)"); // 100_000
        assert_eq!(state.queue[1].title, "Track C (Oldest YouTube)"); // 200_000
        assert_eq!(state.queue[2].title, "Track D (Newest YouTube)"); // 950_000
        assert_eq!(state.queue[3].title, "Track B (Newest Spotify)"); // 1_000_000
    }

    #[test]
    fn test_platform_dividers_sorting_order_and_key_selection() {
        let mut state = StreamingHubState::new_clean();

        state.queue = vec![
            StreamQueueItem {
                title: "YT Song 1".to_string(),
                artist: "YT Artist".to_string(),
                album: "Album".to_string(),
                duration_secs: Some(180),
                quality_tier: AudioQualityTier::CloudOpus160,
                service: StreamingService::YouTubeMusic,
                source_query: "yt_1".to_string(),
                status: StreamItemStatus::Queued,
                audio_file_path: None,
                library_name: "YT Liked".to_string(),
                added_order: 1,
            },
            StreamQueueItem {
                title: "Apple Song 1".to_string(),
                artist: "Apple Artist".to_string(),
                album: "Album".to_string(),
                duration_secs: Some(190),
                quality_tier: AudioQualityTier::CloudOpus160,
                service: StreamingService::AppleMusic,
                source_query: "apple_1".to_string(),
                status: StreamItemStatus::Queued,
                audio_file_path: None,
                library_name: "Apple Mix".to_string(),
                added_order: 1,
            },
            StreamQueueItem {
                title: "Spotify Song 1".to_string(),
                artist: "Spotify Artist".to_string(),
                album: "Album".to_string(),
                duration_secs: Some(200),
                quality_tier: AudioQualityTier::CloudOpus160,
                service: StreamingService::Spotify,
                source_query: "spotify_1".to_string(),
                status: StreamItemStatus::Queued,
                audio_file_path: None,
                library_name: "Spotify Top".to_string(),
                added_order: 1,
            },
            StreamQueueItem {
                title: "Spotify Song 2".to_string(),
                artist: "Spotify Artist 2".to_string(),
                album: "Album".to_string(),
                duration_secs: Some(210),
                quality_tier: AudioQualityTier::CloudOpus160,
                service: StreamingService::Spotify,
                source_query: "spotify_2".to_string(),
                status: StreamItemStatus::Queued,
                audio_file_path: None,
                library_name: "Spotify Top".to_string(),
                added_order: 2,
            },
        ];

        // Open sort modal and press '9' for Platform & Library Dividers
        state.handle_key(KeyCode::Char('o'));
        assert!(state.sort_modal_open);
        state.handle_key(KeyCode::Char('9'));
        assert!(!state.sort_modal_open);
        assert_eq!(state.sort_mode, TrackSortMode::PlatformDividers);

        // Spotify first (priority 0) with default LatestAdded sub-sorting (newest first)
        assert_eq!(state.queue[0].service, StreamingService::Spotify);
        assert_eq!(state.queue[0].title, "Spotify Song 2");
        assert_eq!(state.queue[1].service, StreamingService::Spotify);
        assert_eq!(state.queue[1].title, "Spotify Song 1");

        // Apple Music second (priority 1)
        assert_eq!(state.queue[2].service, StreamingService::AppleMusic);
        assert_eq!(state.queue[2].title, "Apple Song 1");

        // YouTube Music third (priority 2)
        assert_eq!(state.queue[3].service, StreamingService::YouTubeMusic);
        assert_eq!(state.queue[3].title, "YT Song 1");
    }

    #[test]
    fn test_platform_dividers_priority_customization() {
        let mut state = StreamingHubState::new();

        state.queue = vec![
            StreamQueueItem {
                title: "YT Song 1".to_string(),
                artist: "YT Artist".to_string(),
                album: "Album".to_string(),
                duration_secs: Some(180),
                quality_tier: AudioQualityTier::CloudOpus160,
                service: StreamingService::YouTubeMusic,
                source_query: "yt_1".to_string(),
                status: StreamItemStatus::Queued,
                audio_file_path: None,
                library_name: "YT Liked".to_string(),
                added_order: 1,
            },
            StreamQueueItem {
                title: "Apple Song 1".to_string(),
                artist: "Apple Artist".to_string(),
                album: "Album".to_string(),
                duration_secs: Some(190),
                quality_tier: AudioQualityTier::CloudOpus160,
                service: StreamingService::AppleMusic,
                source_query: "apple_1".to_string(),
                status: StreamItemStatus::Queued,
                audio_file_path: None,
                library_name: "Apple Mix".to_string(),
                added_order: 1,
            },
            StreamQueueItem {
                title: "Spotify Song 1".to_string(),
                artist: "Spotify Artist".to_string(),
                album: "Album".to_string(),
                duration_secs: Some(200),
                quality_tier: AudioQualityTier::CloudOpus160,
                service: StreamingService::Spotify,
                source_query: "spotify_1".to_string(),
                status: StreamItemStatus::Queued,
                audio_file_path: None,
                library_name: "Spotify Top".to_string(),
                added_order: 1,
            },
        ];

        // 1. YouTube First via '-' key in modal
        state.handle_key(KeyCode::Char('o'));
        assert!(state.sort_modal_open);
        state.handle_key(KeyCode::Char('-'));
        assert!(!state.sort_modal_open);
        assert_eq!(state.sort_mode, TrackSortMode::PlatformDividers);
        assert_eq!(state.divider_platform_priority, DividerPlatformPriority::YouTubeFirst);
        assert_eq!(state.queue[0].service, StreamingService::YouTubeMusic);
        assert_eq!(state.queue[1].service, StreamingService::Spotify);
        assert_eq!(state.queue[2].service, StreamingService::AppleMusic);

        // 2. Apple Music First via '0' key in modal
        state.handle_key(KeyCode::Char('o'));
        assert!(state.sort_modal_open);
        state.handle_key(KeyCode::Char('0'));
        assert!(!state.sort_modal_open);
        assert_eq!(state.divider_platform_priority, DividerPlatformPriority::AppleMusicFirst);
        assert_eq!(state.queue[0].service, StreamingService::AppleMusic);
        assert_eq!(state.queue[1].service, StreamingService::Spotify);
        assert_eq!(state.queue[2].service, StreamingService::YouTubeMusic);

        // 3. Cycle priority via 'p'
        state.handle_key(KeyCode::Char('o'));
        assert!(state.sort_modal_open);
        state.handle_key(KeyCode::Char('p')); // AppleMusicFirst -> YouTubeFirst
        assert_eq!(state.divider_platform_priority, DividerPlatformPriority::YouTubeFirst);
        state.handle_key(KeyCode::Char('p')); // YouTubeFirst -> SpotifyFirst
        assert_eq!(state.divider_platform_priority, DividerPlatformPriority::SpotifyFirst);
        state.handle_key(KeyCode::Esc);
        assert_eq!(state.queue[0].service, StreamingService::Spotify);
    }

    #[test]
    fn test_platform_dividers_sub_sort_customization() {
        let mut state = StreamingHubState::new();

        state.queue = vec![
            StreamQueueItem {
                title: "Track B".to_string(),
                artist: "Zebra Artist".to_string(),
                album: "Album".to_string(),
                duration_secs: Some(300),
                quality_tier: AudioQualityTier::CloudOpus160,
                service: StreamingService::Spotify,
                source_query: "query_b".to_string(),
                status: StreamItemStatus::Queued,
                audio_file_path: None,
                library_name: "Spotify Main".to_string(),
                added_order: 1,
            },
            StreamQueueItem {
                title: "Track A".to_string(),
                artist: "Alpha Artist".to_string(),
                album: "Album".to_string(),
                duration_secs: Some(120),
                quality_tier: AudioQualityTier::CloudOpus160,
                service: StreamingService::Spotify,
                source_query: "query_a".to_string(),
                status: StreamItemStatus::Queued,
                audio_file_path: None,
                library_name: "Spotify Main".to_string(),
                added_order: 2,
            },
        ];

        // 1. Sub-sort LatestAdded (Newest added_order first)
        state.divider_sub_sort = DividerSubSort::LatestAdded;
        state.apply_sort_mode(TrackSortMode::PlatformDividers);
        assert_eq!(state.queue[0].title, "Track A"); // added_order 2
        assert_eq!(state.queue[1].title, "Track B"); // added_order 1

        // 2. Sub-sort OldestAdded (Playlist order)
        state.divider_sub_sort = DividerSubSort::OldestAdded;
        state.apply_sort_mode(TrackSortMode::PlatformDividers);
        assert_eq!(state.queue[0].title, "Track B"); // added_order 1
        assert_eq!(state.queue[1].title, "Track A"); // added_order 2

        // 3. Sub-sort ArtistAZ
        state.divider_sub_sort = DividerSubSort::ArtistAZ;
        state.apply_sort_mode(TrackSortMode::PlatformDividers);
        assert_eq!(state.queue[0].artist, "Alpha Artist");
        assert_eq!(state.queue[1].artist, "Zebra Artist");
    }

    #[test]
    fn test_queue_line_width_zero_gap_boundary_guarantee() {
        for total_w in [30usize, 45, 60, 80, 120, 200] {
            let overhead = 21;
            let status_w = 12.min(total_w.saturating_sub(overhead));
            let content_w = total_w.saturating_sub(overhead + status_w);
            let title_w = (content_w * 58 / 100).min(content_w);
            let artist_w = content_w.saturating_sub(title_w);

            let cursor_w = 2;
            let idx_w = 4;
            let sep_w = 3;
            let dur_w = 6;

            let line_len = cursor_w + idx_w + title_w + sep_w + artist_w + sep_w + dur_w + sep_w + status_w;
            assert!(
                line_len <= total_w,
                "Line width {} exceeds total_w {} at overhead 21",
                line_len,
                total_w
            );

            // Verify divider banner text width clamping
            let header_prefix = "─── [SPOTIFY] Super Long Playlist Name (1000 tracks) ";
            let prefix_len = unicode_display_width(header_prefix);
            let divider_text = if prefix_len >= total_w {
                truncate_display_str(header_prefix, total_w)
            } else {
                let fill_len = total_w - prefix_len;
                format!("{}{}", header_prefix, "─".repeat(fill_len))
            };
            assert!(
                unicode_display_width(&divider_text) <= total_w,
                "Divider banner width {} exceeds total_w {}",
                unicode_display_width(&divider_text),
                total_w
            );
        }
    }

    #[test]
    fn test_queue_import_deduplicates_against_existing_queue() {
        let mut state = StreamingHubState::new();

        // Queue already has "Lose It" by Ken Carson
        state.queue.push(StreamQueueItem {
            title: "Lose It".to_string(),
            artist: "Ken Carson".to_string(),
            album: "A Great Chaos".to_string(),
            duration_secs: Some(140),
            quality_tier: AudioQualityTier::CloudOpus160,
            service: StreamingService::Spotify,
            source_query: "Ken Carson - Lose It".to_string(),
            status: StreamItemStatus::Queued,
            audio_file_path: None,
            library_name: "Favorites".to_string(),
            added_order: 1,
        });

        assert_eq!(state.queue.len(), 1);

        // Account modal sends ImportTracks with "Lose It" (duplicate) and "Fighting My Demons" (new)
        state.account_modal.is_open = true;
        let incoming_tracks = vec![
            DiscoveredTrackItem {
                id: "track_1".to_string(),
                title: "Lose It".to_string(),
                artist: "Ken Carson".to_string(),
                album: "A Great Chaos".to_string(),
                duration_secs: Some(140),
                service: StreamingService::Spotify,
                library_name: "Favorites".to_string(),
                added_order: 2,
                is_selected: true,
            },
            DiscoveredTrackItem {
                id: "track_2".to_string(),
                title: "Fighting My Demons".to_string(),
                artist: "Ken Carson".to_string(),
                album: "A Great Chaos".to_string(),
                duration_secs: Some(150),
                service: StreamingService::Spotify,
                library_name: "Favorites".to_string(),
                added_order: 3,
                is_selected: true,
            },
        ];

        // Simulate user action: import with deduplicate = true
        let action = AccountModalAction::ImportTracks(incoming_tracks, true, TrackSortMode::LatestAdded);
        state.account_modal.is_open = true;
        // Directly process action in handle_key flow
        if let AccountModalAction::ImportTracks(tracks, deduplicate, sort_mode) = action {
            let mut all_items = Vec::new();
            for t in tracks {
                all_items.push(StreamQueueItem {
                    title: t.title.clone(),
                    artist: t.artist.clone(),
                    album: t.album,
                    duration_secs: t.duration_secs,
                    quality_tier: AudioQualityTier::CloudOpus160,
                    service: t.service,
                    source_query: format!("{} - {}", t.artist, t.title),
                    status: StreamItemStatus::Queued,
                    audio_file_path: None,
                    library_name: t.library_name,
                    added_order: t.added_order,
                });
            }
            let organized = LibrarySyncEngine::deduplicate_and_organize_tracks(all_items, deduplicate, sort_mode);

            if deduplicate {
                state.deduplicate_queue();
                let mut existing_keys = std::collections::HashSet::new();
                for item in &state.queue {
                    let key = (
                        crate::harvest::title_cleaner::clean_title(&item.artist).title.to_lowercase(),
                        crate::harvest::title_cleaner::clean_title(&item.title).title.to_lowercase(),
                    );
                    existing_keys.insert(key);
                }
                for item in organized {
                    let key = (
                        crate::harvest::title_cleaner::clean_title(&item.artist).title.to_lowercase(),
                        crate::harvest::title_cleaner::clean_title(&item.title).title.to_lowercase(),
                    );
                    if !existing_keys.contains(&key) {
                        existing_keys.insert(key);
                        state.queue.push(item);
                    }
                }
            }
        }

        // Queue must have 2 tracks total, NOT 3 ("Lose It" was deduplicated, "Fighting My Demons" added)
        assert_eq!(state.queue.len(), 2);
        let titles: Vec<_> = state.queue.iter().map(|t| t.title.as_str()).collect();
        assert!(titles.contains(&"Lose It"));
        assert!(titles.contains(&"Fighting My Demons"));
    }

    #[test]
    fn test_deduplicate_queue_in_place_collapses_duplicates() {
        let mut state = StreamingHubState::new();

        // Enqueue duplicate songs
        for _ in 0..2 {
            state.queue.push(StreamQueueItem {
                title: "ALL RED".to_string(),
                artist: "Playboi Carti".to_string(),
                album: "Music".to_string(),
                duration_secs: Some(148),
                quality_tier: AudioQualityTier::CloudOpus160,
                service: StreamingService::Spotify,
                source_query: "Playboi Carti - ALL RED".to_string(),
                status: StreamItemStatus::Queued,
                audio_file_path: None,
                library_name: "Spotify Top".to_string(),
                added_order: 1,
            });
            state.queue.push(StreamQueueItem {
                title: "Lose It".to_string(),
                artist: "Ken Carson".to_string(),
                album: "A Great Chaos".to_string(),
                duration_secs: Some(140),
                quality_tier: AudioQualityTier::CloudOpus160,
                service: StreamingService::Spotify,
                source_query: "Ken Carson - Lose It".to_string(),
                status: StreamItemStatus::Queued,
                audio_file_path: None,
                library_name: "Spotify Top".to_string(),
                added_order: 2,
            });
        }

        assert_eq!(state.queue.len(), 4);
        let removed = state.deduplicate_queue();
        assert_eq!(removed, 2);
        assert_eq!(state.queue.len(), 2);
    }

    #[test]
    fn test_sort_modal_layout_fits_within_popup_bounds() {
        let state = StreamingHubState::new();
        let max_inner_w = 78; // popup_w (80) - 2 for borders

        let modes = [
            (TrackSortMode::LatestAdded, "[1] Latest Added", "Original playlist ingestion order"),
            (TrackSortMode::OldestAdded, "[2] Oldest Added", "Reverse chronological order"),
            (TrackSortMode::TitleAZ, "[3] Title (A - Z)", "Alphabetical by track title"),
            (TrackSortMode::TitleZA, "[4] Title (Z - A)", "Reverse alphabetical by track title"),
            (TrackSortMode::ArtistAZ, "[5] Artist (A - Z)", "Organized by artist, album & title"),
            (TrackSortMode::ArtistZA, "[6] Artist (Z - A)", "Reverse alphabetical by artist"),
            (TrackSortMode::DurationShortest, "[7] Duration (Shortest)", "Shortest tracks first"),
            (TrackSortMode::DurationLongest, "[8] Duration (Longest)", "Longest tracks first"),
            (TrackSortMode::PlatformDividers, "[9] Platform Dividers", "Segmented by Platform & Library"),
        ];

        // 1. Verify all mode lines with active badge fit inside max_inner_w
        for (_mode, label, desc) in modes {
            let line = format!("> {:<23} - {} [*ACTIVE*]", label, desc);
            let w = unicode_display_width(&line);
            assert!(w <= max_inner_w, "Mode line '{}' width {} exceeds max_inner_w {}", line, w, max_inner_w);
        }

        // 2. Verify platform priority customization line
        let lead_line = format!(" [P] Lead Platform : {}", state.divider_platform_priority.label());
        assert!(unicode_display_width(&lead_line) <= max_inner_w);

        // 3. Verify sub-sort customization line
        let sub_line = format!(" [S] Section Sub-Sort: {}", state.divider_sub_sort.label());
        assert!(unicode_display_width(&sub_line) <= max_inner_w);

        // 4. Verify platform color coding lines
        let color_line = format!(" [C] Platform Colors:  {} ", state.platform_color_mode.label());
        assert!(unicode_display_width(&color_line) <= max_inner_w);
        let cycle_line = "     Cycle [C]     : [None] -> [Option B: Accent] -> [Option A: Full Row]";
        assert!(unicode_display_width(cycle_line) <= max_inner_w);

        // 5. Verify footer lines
        let foot1 = " [1-9] Direct   [Up/Down] Move   [Enter] Apply   [Esc] Close";
        let foot2 = " [P] Lead Platform   [S] Sub-Sort   [C] Platform Colors   [O] Cycle Mode";
        assert!(unicode_display_width(foot1) <= max_inner_w);
        assert!(unicode_display_width(foot2) <= max_inner_w);
    }

    #[test]
    fn test_platform_color_mode_cycling_and_hotkey() {
        let mut state = StreamingHubState::new_clean();
        assert_eq!(state.platform_color_mode, PlatformColorMode::None);

        // Open sort modal
        state.sort_modal_open = true;

        // Press 'c' to cycle to Option B (Accent)
        state.handle_key(KeyCode::Char('c'));
        assert_eq!(state.platform_color_mode, PlatformColorMode::Accent);

        // Press 'c' to cycle to Option A (Full)
        state.handle_key(KeyCode::Char('c'));
        assert_eq!(state.platform_color_mode, PlatformColorMode::Full);

        // Press 'C' to cycle back to None
        state.handle_key(KeyCode::Char('C'));
        assert_eq!(state.platform_color_mode, PlatformColorMode::None);
    }

    #[test]
    fn test_track_index_padding_guarantees_space_for_large_queues() {
        // Test index string formatting for various queue sizes
        for total_len in [50usize, 500, 1088, 5000] {
            let idx_w: usize = if total_len >= 1000 { 6 } else if total_len >= 100 { 5 } else { 4 };
            for idx in [0, 8, 98, 196, 999, 1087] {
                if idx < total_len {
                    let disp_idx = format!("#{:>width$} ", idx + 1, width = idx_w.saturating_sub(2));
                    // Must always end with a space so it never concatenates into song title
                    assert!(disp_idx.ends_with(' '), "disp_idx '{}' must end with a space", disp_idx);
                    assert_eq!(disp_idx.len(), idx_w, "disp_idx '{}' len must equal idx_w {}", disp_idx, idx_w);
                }
            }
        }
    }

    #[test]
    fn test_v1_2_1_space_play_resolves_instead_of_fake_playing() {
        use std::sync::Arc;

        let mut state = StreamingHubState::new();
        let player = Arc::new(crate::dsp::player::TrackPlayer::new(48000.0));
        state.player = Some(Arc::clone(&player));

        state.queue.push(StreamQueueItem {
            title: "Track One".to_string(),
            artist: "Artist A".to_string(),
            album: "Album".to_string(),
            duration_secs: Some(180),
            service: StreamingService::Spotify,
            library_name: "Test Library".to_string(),
            added_order: 1,
            source_query: "Artist A - Track One".to_string(),
            quality_tier: AudioQualityTier::CloudOpus160,
            status: StreamItemStatus::Failed("Stream error".to_string()),
            audio_file_path: None,
        });
        state.queue.push(StreamQueueItem {
            title: "Track Two".to_string(),
            artist: "Artist B".to_string(),
            album: "Album".to_string(),
            duration_secs: Some(200),
            service: StreamingService::YouTubeMusic,
            library_name: "Test Library".to_string(),
            added_order: 2,
            source_query: "Artist B - Track Two".to_string(),
            quality_tier: AudioQualityTier::CloudOpus160,
            status: StreamItemStatus::Queued,
            audio_file_path: None,
        });
        state.currently_playing_idx = Some(0);
        state.selected_idx = 0;

        // Pressing Space on a Failed / unloaded track must NOT flip to Playing with empty buffer;
        // it should initiate resolution.
        state.handle_key(KeyCode::Char(' '));
        assert!(!player.is_playing(), "Empty player must remain paused during resolution");
        assert_eq!(state.queue[0].status, StreamItemStatus::Resolving);

        // Switching to Track Two while Track One is Resolving resets Track One back to Queued (not Paused).
        state.play_track_at_index(1);
        assert_eq!(state.queue[0].status, StreamItemStatus::Queued);
        assert_eq!(state.queue[1].status, StreamItemStatus::Resolving);
    }
}
