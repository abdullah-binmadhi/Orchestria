//! Dedicated Unified Settings Center (`\`) organized by Orchestria workstation subtabs.
//!
//! Provides instant live controls for everyday preferences across 4 subtabs
//! (`1. General`, `2. EQ & Sound`, `3. Downloads`, `4. Stream`), cross-tab `/` filtering,
//! and 1-click deep-links into Orchestria's specialized interactive wizards.

use std::fs;
use std::path::PathBuf;
use std::sync::mpsc::{self, Receiver};

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers, MouseButton, MouseEvent, MouseEventKind};
use ratatui::layout::{Constraint, Direction, Layout, Rect};
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, BorderType, Borders, Clear, Paragraph};
use ratatui::Frame;

use crate::dsp::servo::ResamplingMode;
use crate::dsp::streamer::buffering::{BufferingMode, BufferingPreference};
use crate::harvest::library_sync::{
    DividerPlatformPriority, PlatformColorMode, PlaylistPasteMode, TrackSortMode,
};
use crate::harvest::soulseek::EnginePreference;
use crate::harvest::stream_resolver::{is_app_owned_cache_file_in, stream_cache_dir};
use crate::harvest::updater::AutoUpdateMode;
use crate::queue::LoopMode;

use super::downloader::{AcquisitionPolicy, Mp3Quality, TimelineVisualStyle};
use super::keybinds_modal::rect_contains;
use super::mode_modal::WorkstationMode;
use super::streaming_hub::{truncate_display_str, unicode_display_width, NowPlayingVizMode};
use super::theme::ThemePalette;

const STREAM_CACHE_CAP_MB: u64 = 500;

/// Top-level workstation subtabs inside the unified Settings popup.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SettingsTab {
    General,
    EqSound,
    Downloads,
    Stream,
}

impl SettingsTab {
    pub const ALL: [Self; 4] = [Self::General, Self::EqSound, Self::Downloads, Self::Stream];

    pub fn for_workstation(mode: WorkstationMode) -> Self {
        match mode {
            WorkstationMode::SystemEq => Self::EqSound,
            WorkstationMode::Downloader => Self::Downloads,
            WorkstationMode::StreamingHub => Self::Stream,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::General => "1. General",
            Self::EqSound => "2. EQ & Sound",
            Self::Downloads => "3. Downloads",
            Self::Stream => "4. Stream",
        }
    }

    pub fn short_label(self) -> &'static str {
        match self {
            Self::General => "1 Gen",
            Self::EqSound => "2 EQ",
            Self::Downloads => "3 DL",
            Self::Stream => "4 Str",
        }
    }

    pub fn tag(self) -> &'static str {
        match self {
            Self::General => "General",
            Self::EqSound => "EQ & Sound",
            Self::Downloads => "Downloads",
            Self::Stream => "Stream",
        }
    }

    pub fn next(self) -> Self {
        match self {
            Self::General => Self::EqSound,
            Self::EqSound => Self::Downloads,
            Self::Downloads => Self::Stream,
            Self::Stream => Self::General,
        }
    }

    pub fn prev(self) -> Self {
        match self {
            Self::General => Self::Stream,
            Self::EqSound => Self::General,
            Self::Downloads => Self::EqSound,
            Self::Stream => Self::Downloads,
        }
    }
}

/// Immutable snapshot of live app state rendered by [`SettingsModal`].
/// Assembled synchronously on the UI thread with zero blocking OS or disk calls.
#[derive(Debug, Clone)]
pub struct SettingsSnapshot {
    // 1. General
    pub theme_name: &'static str,
    pub active_layout_summary: String,
    pub auto_update_mode: AutoUpdateMode,
    pub current_version: &'static str,
    pub setup_summary: String,
    // 2. EQ & Sound
    pub system_capture_enabled: bool,
    pub output_auto_pick: bool,
    pub active_output_name: String,
    pub buffering_mode: BufferingMode,
    pub buffering_preference: BufferingPreference,
    pub manual_frames: usize,
    pub input_sample_rate: u32,
    pub resampling_mode: ResamplingMode,
    pub effective_latency_ms: f32,
    pub game_mode_enabled: bool,
    pub dac_flavor_label: &'static str,
    pub hearing_safe_limit_db: u8,
    pub gear_profile_name: String,
    // 3. Downloads
    pub download_policy: AcquisitionPolicy,
    pub mp3_quality: Mp3Quality,
    pub download_lyrics: bool,
    pub soulseek_engine: EnginePreference,
    pub soulseek_status: String,
    pub timeline_style: TimelineVisualStyle,
    pub downloads_dir_display: String,
    // 4. Stream
    pub stream_sort_mode: TrackSortMode,
    pub stream_lead_platform: DividerPlatformPriority,
    pub stream_color_mode: PlatformColorMode,
    pub stream_viz_mode: NowPlayingVizMode,
    pub stream_shuffle: bool,
    pub stream_loop_mode: LoopMode,
    pub stream_paste_mode: PlaylistPasteMode,
}

/// Action returned by [`SettingsModal`] to `App` for immediate live execution.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SettingsAction {
    None,
    Close,
    // General
    CycleTheme { forward: bool },
    OpenLayoutEditor,
    CycleAutoUpdateMode { forward: bool },
    OpenUpdateModal,
    OpenSetupWizard,
    OpenKeybinds,
    ConfirmResetAllSettings,
    // EQ & Sound
    ToggleSystemAudioMode,
    ToggleOutputAutoPick,
    CycleOutputDevice,
    RefreshOutputs,
    ToggleBufferingMode,
    StepBufferingTarget { forward: bool },
    ToggleResamplingMode,
    OpenAudioSettings,
    OpenAudioDiagnostics,
    ToggleGameMode,
    CycleDacFlavor { forward: bool },
    AdjustHearingSafeLimit(i8),
    OpenHearingCalibration,
    OpenGearWizard,
    AutoSyncGear,
    // Downloads
    CycleDownloadPolicy { forward: bool },
    CycleMp3Quality { forward: bool },
    ToggleDownloadLyrics,
    CycleSoulseekEngine { forward: bool },
    OpenSoulseekAccount,
    CycleTimelineStyle { forward: bool },
    OpenDownloadsFolder,
    RefreshLibrary,
    // Stream
    CycleStreamSort { forward: bool },
    CycleStreamLeadPlatform { forward: bool },
    CycleStreamColorMode { forward: bool },
    CycleStreamVizMode { forward: bool },
    ToggleStreamShuffle,
    CycleStreamLoopMode { forward: bool },
    ToggleStreamPasteMode,
    OpenStreamAccounts,
    OpenSavedPlaylists,
    ClearStreamCache,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SettingId {
    // General
    Theme,
    LayoutEditor,
    AutoUpdateMode,
    CheckUpdates,
    SetupWizard,
    Keybinds,
    ResetAll,
    // EQ & Sound
    SystemAudioMode,
    OutputAutoPick,
    OutputDevice,
    BufferingMode,
    BufferingTarget,
    ResamplingMode,
    AdvancedBuffering,
    GameMode,
    DacFlavor,
    HearingSafeLimit,
    AcousticGear,
    // Downloads
    DownloadPolicy,
    Mp3Quality,
    DownloadLyrics,
    SoulseekEngine,
    SoulseekAccount,
    TimelineStyle,
    DownloadsFolder,
    // Stream
    StreamSort,
    StreamLeadPlatform,
    StreamPlatformColors,
    StreamVisualizer,
    StreamShuffle,
    StreamLoopMode,
    StreamPasteMode,
    StreamAccounts,
    StreamCache,
}

#[derive(Debug, Clone)]
enum ControlView {
    Stepper {
        value: String,
        hint: Option<String>,
        prev: SettingsAction,
        next: SettingsAction,
    },
    Toggle {
        enabled: bool,
        on_label: &'static str,
        off_label: &'static str,
        hint: Option<String>,
        action: SettingsAction,
    },
    Action {
        readout: String,
        button: String,
        danger: bool,
        action: SettingsAction,
    },
    DualAction {
        readout: String,
        primary_label: &'static str,
        primary_action: SettingsAction,
        secondary_label: &'static str,
        secondary_action: SettingsAction,
    },
    StepperWithAction {
        value: String,
        dec_action: SettingsAction,
        inc_action: SettingsAction,
        button_label: &'static str,
        button_action: SettingsAction,
    },
}

#[derive(Debug, Clone)]
struct SettingEntry {
    id: SettingId,
    tab: SettingsTab,
    section: &'static str,
    label: &'static str,
    keywords: &'static str,
    control: ControlView,
}

#[derive(Debug, Clone)]
enum DisplayRow {
    Section(&'static str),
    Item(usize),
}

#[derive(Debug, Clone)]
enum SettingsHit {
    Tab(SettingsTab),
    FilterBar,
    FilterClear,
    CloseBtn,
    RowSelect(usize),
    RowAction(usize, SettingsAction),
}

/// Result of clearing app-owned stream cache files on a background thread.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CacheClearOutcome {
    pub removed: usize,
    pub freed_bytes: u64,
    pub remaining_bytes: u64,
}

/// Interactive state for the centered Orchestria Settings popup (`\`).
pub struct SettingsModal {
    pub active_tab: SettingsTab,
    pub selected_idx: usize,
    pub secondary_focus: bool,
    pub scroll: usize,
    pub visible_rows: usize,
    pub filter_query: String,
    pub editing_filter: bool,
    pub reset_confirm_pending: bool,
    pub cache_bytes: Option<u64>,
    pub cache_clearing: bool,
    pub last_notice: Option<String>,
    cache_size_rx: Option<Receiver<u64>>,
    cache_clear_rx: Option<Receiver<Result<CacheClearOutcome, String>>>,
    modal_rect: Rect,
    hits: Vec<(Rect, SettingsHit)>,
}

impl SettingsModal {
    pub fn open_for_workstation(mode: WorkstationMode) -> Self {
        let mut modal = Self {
            active_tab: SettingsTab::for_workstation(mode),
            selected_idx: 0,
            secondary_focus: false,
            scroll: 0,
            visible_rows: 12,
            filter_query: String::new(),
            editing_filter: false,
            reset_confirm_pending: false,
            cache_bytes: None,
            cache_clearing: false,
            last_notice: None,
            cache_size_rx: None,
            cache_clear_rx: None,
            modal_rect: Rect::default(),
            hits: Vec::new(),
        };
        modal.spawn_cache_size_scan();
        modal
    }

    pub fn select_tab(&mut self, tab: SettingsTab) {
        if self.active_tab != tab {
            self.active_tab = tab;
            self.selected_idx = 0;
            self.secondary_focus = false;
            self.scroll = 0;
            self.reset_confirm_pending = false;
            if tab == SettingsTab::Stream && self.cache_bytes.is_none() {
                self.spawn_cache_size_scan();
            }
        }
    }

    /// Computes total size of app-owned stream cache files on a background thread.
    pub fn spawn_cache_size_scan(&mut self) {
        if self.cache_size_rx.is_some() {
            return;
        }
        let (tx, rx) = mpsc::channel();
        self.cache_size_rx = Some(rx);
        let _ = std::thread::Builder::new()
            .name("orchestria-cache-scan".to_string())
            .spawn(move || {
                let bytes = measure_stream_cache_bytes(&stream_cache_dir());
                let _ = tx.send(bytes);
            });
    }

    /// Safely clears app-owned stream cache files off the UI thread, skipping `active_path`.
    pub fn spawn_clear_stream_cache(&mut self, active_path: Option<PathBuf>) {
        if self.cache_clearing {
            return;
        }
        self.cache_clearing = true;
        self.last_notice = Some("Clearing stream audio cache…".to_string());
        let (tx, rx) = mpsc::channel();
        self.cache_clear_rx = Some(rx);
        let _ = std::thread::Builder::new()
            .name("orchestria-cache-clear".to_string())
            .spawn(move || {
                let res = clear_stream_cache_files(&stream_cache_dir(), active_path.as_deref());
                let _ = tx.send(res);
            });
    }

    /// Polls non-blocking background cache scan/clear results; returns an optional status notice.
    pub fn poll_background(&mut self) -> Option<String> {
        if let Some(ref rx) = self.cache_size_rx {
            match rx.try_recv() {
                Ok(bytes) => {
                    self.cache_bytes = Some(bytes);
                    self.cache_size_rx = None;
                }
                Err(mpsc::TryRecvError::Disconnected) => {
                    self.cache_size_rx = None;
                }
                Err(mpsc::TryRecvError::Empty) => {}
            }
        }

        if let Some(ref rx) = self.cache_clear_rx {
            match rx.try_recv() {
                Ok(result) => {
                    self.cache_clearing = false;
                    self.cache_clear_rx = None;
                    let msg = match result {
                        Ok(outcome) => {
                            self.cache_bytes = Some(outcome.remaining_bytes);
                            if outcome.removed == 0 {
                                "Stream cache is already empty.".to_string()
                            } else {
                                format!(
                                    "Cleared {} cached stream file(s) ({} freed).",
                                    outcome.removed,
                                    format_bytes_mb(outcome.freed_bytes)
                                )
                            }
                        }
                        Err(err) => format!("Could not clear stream cache: {}", err),
                    };
                    self.last_notice = Some(msg.clone());
                    return Some(msg);
                }
                Err(mpsc::TryRecvError::Disconnected) => {
                    self.cache_clearing = false;
                    self.cache_clear_rx = None;
                }
                Err(mpsc::TryRecvError::Empty) => {}
            }
        }
        None
    }

    /// Appends pasted single-line text into the `/` filter box when filter editing is active.
    pub fn paste_filter(&mut self, text: &str) {
        if !self.editing_filter {
            return;
        }
        let clean: String = text
            .chars()
            .map(|c| {
                if c == '\n' || c == '\r' || c == '\t' {
                    ' '
                } else {
                    c
                }
            })
            .collect();
        let clean = clean.trim();
        if clean.is_empty() {
            return;
        }
        self.filter_query.push_str(clean);
        self.selected_idx = 0;
        self.scroll = 0;
        self.reset_confirm_pending = false;
    }

    pub fn handle_key(&mut self, key: KeyEvent, snap: &SettingsSnapshot) -> SettingsAction {
        if key.modifiers.contains(KeyModifiers::CONTROL)
            && matches!(key.code, KeyCode::Char('c') | KeyCode::Char('C'))
        {
            return SettingsAction::Close;
        }

        if self.editing_filter {
            match key.code {
                KeyCode::Esc => {
                    self.editing_filter = false;
                    if !self.filter_query.is_empty() {
                        self.filter_query.clear();
                        self.selected_idx = 0;
                        self.scroll = 0;
                    }
                }
                KeyCode::Enter => {
                    self.editing_filter = false;
                }
                KeyCode::Backspace => {
                    self.filter_query.pop();
                    self.selected_idx = 0;
                    self.scroll = 0;
                }
                KeyCode::Up => {
                    self.editing_filter = false;
                    self.move_selection(-1, snap);
                }
                KeyCode::Down => {
                    self.editing_filter = false;
                    self.move_selection(1, snap);
                }
                KeyCode::Char(c) if !key.modifiers.contains(KeyModifiers::CONTROL) => {
                    self.filter_query.push(c);
                    self.selected_idx = 0;
                    self.scroll = 0;
                    self.reset_confirm_pending = false;
                }
                _ => {}
            }
            return SettingsAction::None;
        }

        match key.code {
            KeyCode::Esc => {
                if self.reset_confirm_pending {
                    self.reset_confirm_pending = false;
                    self.last_notice = Some("Factory reset cancelled.".to_string());
                    SettingsAction::None
                } else if !self.filter_query.is_empty() {
                    self.filter_query.clear();
                    self.selected_idx = 0;
                    self.scroll = 0;
                    SettingsAction::None
                } else {
                    SettingsAction::Close
                }
            }
            KeyCode::Char('\\') => SettingsAction::Close,
            KeyCode::Char('/') => {
                self.editing_filter = true;
                self.reset_confirm_pending = false;
                SettingsAction::None
            }
            KeyCode::Char('1') => {
                self.filter_query.clear();
                self.select_tab(SettingsTab::General);
                SettingsAction::None
            }
            KeyCode::Char('2') => {
                self.filter_query.clear();
                self.select_tab(SettingsTab::EqSound);
                SettingsAction::None
            }
            KeyCode::Char('3') => {
                self.filter_query.clear();
                self.select_tab(SettingsTab::Downloads);
                SettingsAction::None
            }
            KeyCode::Char('4') => {
                self.filter_query.clear();
                self.select_tab(SettingsTab::Stream);
                SettingsAction::None
            }
            KeyCode::Tab => {
                self.filter_query.clear();
                self.select_tab(self.active_tab.next());
                SettingsAction::None
            }
            KeyCode::BackTab => {
                self.filter_query.clear();
                self.select_tab(self.active_tab.prev());
                SettingsAction::None
            }
            KeyCode::Up | KeyCode::Char('k') => {
                self.move_selection(-1, snap);
                SettingsAction::None
            }
            KeyCode::Down | KeyCode::Char('j') => {
                self.move_selection(1, snap);
                SettingsAction::None
            }
            KeyCode::PageUp => {
                self.move_selection(-(self.visible_rows.max(4) as isize), snap);
                SettingsAction::None
            }
            KeyCode::PageDown => {
                self.move_selection(self.visible_rows.max(4) as isize, snap);
                SettingsAction::None
            }
            KeyCode::Home | KeyCode::Char('g') => {
                self.selected_idx = 0;
                self.secondary_focus = false;
                self.scroll = 0;
                self.reset_confirm_pending = false;
                SettingsAction::None
            }
            KeyCode::End | KeyCode::Char('G') => {
                let entries = self.visible_entries(snap);
                if !entries.is_empty() {
                    self.selected_idx = entries.len() - 1;
                    self.secondary_focus = false;
                    self.reset_confirm_pending = false;
                    self.ensure_selected_visible(snap);
                }
                SettingsAction::None
            }
            KeyCode::Left | KeyCode::Char('h') => self.trigger_horizontal(false, snap),
            KeyCode::Right | KeyCode::Char('l') => self.trigger_horizontal(true, snap),
            KeyCode::Enter | KeyCode::Char(' ') => self.trigger_activate(snap),
            _ => SettingsAction::None,
        }
    }

    pub fn handle_mouse(&mut self, mouse: MouseEvent, snap: &SettingsSnapshot) -> SettingsAction {
        let col = mouse.column;
        let row = mouse.row;

        match mouse.kind {
            MouseEventKind::ScrollUp => {
                self.move_selection(-1, snap);
                SettingsAction::None
            }
            MouseEventKind::ScrollDown => {
                self.move_selection(1, snap);
                SettingsAction::None
            }
            MouseEventKind::Down(MouseButton::Right) => SettingsAction::Close,
            MouseEventKind::Down(MouseButton::Left) => {
                if !rect_contains(self.modal_rect, col, row) {
                    return SettingsAction::Close;
                }

                // Reverse z-order hit testing so specific button hitboxes take precedence over full rows.
                let hit = self
                    .hits
                    .iter()
                    .rev()
                    .find(|(r, _)| rect_contains(*r, col, row))
                    .map(|(_, h)| h.clone());

                match hit {
                    Some(SettingsHit::Tab(tab)) => {
                        self.editing_filter = false;
                        self.filter_query.clear();
                        self.select_tab(tab);
                        SettingsAction::None
                    }
                    Some(SettingsHit::FilterBar) => {
                        self.editing_filter = true;
                        self.reset_confirm_pending = false;
                        SettingsAction::None
                    }
                    Some(SettingsHit::FilterClear) => {
                        self.editing_filter = false;
                        self.filter_query.clear();
                        self.selected_idx = 0;
                        self.scroll = 0;
                        SettingsAction::None
                    }
                    Some(SettingsHit::CloseBtn) => SettingsAction::Close,
                    Some(SettingsHit::RowAction(idx, action)) => {
                        self.editing_filter = false;
                        self.selected_idx = idx;
                        self.dispatch_entry_action(idx, action, snap)
                    }
                    Some(SettingsHit::RowSelect(idx)) => {
                        self.editing_filter = false;
                        if self.selected_idx != idx {
                            self.selected_idx = idx;
                            self.secondary_focus = false;
                            self.reset_confirm_pending = false;
                        } else {
                            return self.trigger_activate(snap);
                        }
                        SettingsAction::None
                    }
                    None => {
                        self.editing_filter = false;
                        SettingsAction::None
                    }
                }
            }
            _ => SettingsAction::None,
        }
    }

    fn dispatch_entry_action(
        &mut self,
        idx: usize,
        action: SettingsAction,
        snap: &SettingsSnapshot,
    ) -> SettingsAction {
        let entries = self.visible_entries(snap);
        let is_reset = entries
            .get(idx)
            .map(|e| e.id == SettingId::ResetAll)
            .unwrap_or(false);
        if is_reset && action == SettingsAction::ConfirmResetAllSettings {
            if self.reset_confirm_pending {
                self.reset_confirm_pending = false;
                self.last_notice = Some("Restored factory defaults.".to_string());
                return SettingsAction::ConfirmResetAllSettings;
            }
            self.reset_confirm_pending = true;
            self.last_notice = Some(
                "Press Enter or click [ Confirm Reset? ] again to reset all audio settings."
                    .to_string(),
            );
            return SettingsAction::None;
        }
        self.reset_confirm_pending = false;
        action
    }

    fn move_selection(&mut self, delta: isize, snap: &SettingsSnapshot) {
        let entries = self.visible_entries(snap);
        if entries.is_empty() {
            self.selected_idx = 0;
            self.scroll = 0;
            return;
        }
        let max_idx = entries.len() - 1;
        let next = (self.selected_idx as isize + delta).clamp(0, max_idx as isize) as usize;
        if next != self.selected_idx {
            self.selected_idx = next;
            self.secondary_focus = false;
            self.reset_confirm_pending = false;
        }
        self.ensure_selected_visible(snap);
    }

    fn trigger_horizontal(&mut self, forward: bool, snap: &SettingsSnapshot) -> SettingsAction {
        let entries = self.visible_entries(snap);
        let Some(entry) = entries.get(self.selected_idx) else {
            return SettingsAction::None;
        };
        match &entry.control {
            ControlView::Stepper { prev, next, .. } => {
                self.reset_confirm_pending = false;
                if forward {
                    next.clone()
                } else {
                    prev.clone()
                }
            }
            ControlView::Toggle { action, .. } => {
                self.reset_confirm_pending = false;
                action.clone()
            }
            ControlView::DualAction { .. } => {
                self.secondary_focus = forward;
                SettingsAction::None
            }
            ControlView::StepperWithAction {
                dec_action,
                inc_action,
                ..
            } => {
                self.reset_confirm_pending = false;
                if forward {
                    inc_action.clone()
                } else {
                    dec_action.clone()
                }
            }
            ControlView::Action { .. } => SettingsAction::None,
        }
    }

    fn trigger_activate(&mut self, snap: &SettingsSnapshot) -> SettingsAction {
        let entries = self.visible_entries(snap);
        let Some(entry) = entries.get(self.selected_idx) else {
            return SettingsAction::None;
        };
        let action = match &entry.control {
            ControlView::Stepper { next, .. } => next.clone(),
            ControlView::Toggle { action, .. } => action.clone(),
            ControlView::Action { action, .. } => action.clone(),
            ControlView::DualAction {
                primary_action,
                secondary_action,
                ..
            } => {
                if self.secondary_focus {
                    secondary_action.clone()
                } else {
                    primary_action.clone()
                }
            }
            ControlView::StepperWithAction { button_action, .. } => button_action.clone(),
        };
        let idx = self.selected_idx;
        self.dispatch_entry_action(idx, action, snap)
    }

    fn build_all_entries(&self, snap: &SettingsSnapshot) -> Vec<SettingEntry> {
        let buffering_target_value = match snap.buffering_mode {
            BufferingMode::Automatic => format!(
                "{} ({:.1} ms)",
                snap.buffering_preference.label(),
                snap.effective_latency_ms
            ),
            BufferingMode::Manual => {
                let sr = snap.input_sample_rate.max(8_000) as f32;
                let ms = snap.manual_frames as f32 * 1000.0 / sr;
                format!("{}f ({:.1} ms)", snap.manual_frames, ms)
            }
        };
        let buffering_target_label = match snap.buffering_mode {
            BufferingMode::Automatic => "Latency Preference",
            BufferingMode::Manual => "Manual Buffer Size",
        };
        let resampling_label = match snap.resampling_mode {
            ResamplingMode::AudiophileSinc => "High Precision (Sinc)",
            ResamplingMode::FastHermite => "Fast Low-Latency (Hermite)",
        };
        let loop_label = match snap.stream_loop_mode {
            LoopMode::Off => "Off",
            LoopMode::All => "Repeat Queue",
            LoopMode::Single => "Repeat Track",
        };
        let color_label = match snap.stream_color_mode {
            PlatformColorMode::None => "Off (Theme)",
            PlatformColorMode::Accent => "Accent Index",
            PlatformColorMode::Full => "Full Row",
        };
        let cache_readout = if self.cache_clearing {
            "Clearing…".to_string()
        } else if let Some(bytes) = self.cache_bytes {
            format!("{} / {} MB", format_bytes_mb(bytes), STREAM_CACHE_CAP_MB)
        } else {
            "Scanning…".to_string()
        };

        vec![
            // ── 1. General ──────────────────────────────────────────────────────
            SettingEntry {
                id: SettingId::Theme,
                tab: SettingsTab::General,
                section: "APPEARANCE",
                label: "Color Theme",
                keywords: "theme palette colors appearance dark light tokyo cyberpunk dracula",
                control: ControlView::Stepper {
                    value: snap.theme_name.to_string(),
                    hint: Some("Saved".to_string()),
                    prev: SettingsAction::CycleTheme { forward: false },
                    next: SettingsAction::CycleTheme { forward: true },
                },
            },
            SettingEntry {
                id: SettingId::LayoutEditor,
                tab: SettingsTab::General,
                section: "APPEARANCE",
                label: "Per-Tab Layout & Scaling",
                keywords: "layout scaling width height compact balanced alignment",
                control: ControlView::Action {
                    readout: snap.active_layout_summary.clone(),
                    button: "Open Editor…".to_string(),
                    danger: false,
                    action: SettingsAction::OpenLayoutEditor,
                },
            },
            SettingEntry {
                id: SettingId::AutoUpdateMode,
                tab: SettingsTab::General,
                section: "UPDATES",
                label: "Automatic Updates",
                keywords: "update upgrade auto install notify releases version",
                control: ControlView::Stepper {
                    value: snap.auto_update_mode.label().to_string(),
                    hint: None,
                    prev: SettingsAction::CycleAutoUpdateMode { forward: false },
                    next: SettingsAction::CycleAutoUpdateMode { forward: true },
                },
            },
            SettingEntry {
                id: SettingId::CheckUpdates,
                tab: SettingsTab::General,
                section: "UPDATES",
                label: "Current Version",
                keywords: "version updates changelog whats new rollback check",
                control: ControlView::Action {
                    readout: format!("v{}", snap.current_version),
                    button: "Check Now…".to_string(),
                    danger: false,
                    action: SettingsAction::OpenUpdateModal,
                },
            },
            SettingEntry {
                id: SettingId::SetupWizard,
                tab: SettingsTab::General,
                section: "SETUP, HELP & MAINTENANCE",
                label: "Audio Engine Setup & Doctor",
                keywords: "setup wizard doctor driver hal ytdlp ffmpeg dependencies f12",
                control: ControlView::Action {
                    readout: snap.setup_summary.clone(),
                    button: "Open Wizard".to_string(),
                    danger: false,
                    action: SettingsAction::OpenSetupWizard,
                },
            },
            SettingEntry {
                id: SettingId::Keybinds,
                tab: SettingsTab::General,
                section: "SETUP, HELP & MAINTENANCE",
                label: "Keyboard Shortcuts",
                keywords: "keybinds shortcuts help keys controls",
                control: ControlView::Action {
                    readout: "All 3 workspaces".to_string(),
                    button: "View Keybinds".to_string(),
                    danger: false,
                    action: SettingsAction::OpenKeybinds,
                },
            },
            SettingEntry {
                id: SettingId::ResetAll,
                tab: SettingsTab::General,
                section: "SETUP, HELP & MAINTENANCE",
                label: "Factory Defaults",
                keywords: "reset factory defaults restore eq buffers",
                control: ControlView::Action {
                    readout: "Reset EQ, buffers & DSP".to_string(),
                    button: if self.reset_confirm_pending {
                        "Confirm Reset?".to_string()
                    } else {
                        "Reset All…".to_string()
                    },
                    danger: true,
                    action: SettingsAction::ConfirmResetAllSettings,
                },
            },
            // ── 2. EQ & Sound ───────────────────────────────────────────────────
            SettingEntry {
                id: SettingId::SystemAudioMode,
                tab: SettingsTab::EqSound,
                section: "ROUTING & OUTPUT",
                label: "Audio Mode",
                keywords: "system audio capture loopback app only eq routing",
                control: ControlView::Toggle {
                    enabled: snap.system_capture_enabled,
                    on_label: "All System Audio",
                    off_label: "App Only",
                    hint: None,
                    action: SettingsAction::ToggleSystemAudioMode,
                },
            },
            SettingEntry {
                id: SettingId::OutputAutoPick,
                tab: SettingsTab::EqSound,
                section: "ROUTING & OUTPUT",
                label: "Auto-Pick Best Output",
                keywords: "output speaker headphone auto pick pin device routing",
                control: ControlView::Toggle {
                    enabled: snap.output_auto_pick,
                    on_label: "ON",
                    off_label: "OFF (Pinned)",
                    hint: None,
                    action: SettingsAction::ToggleOutputAutoPick,
                },
            },
            SettingEntry {
                id: SettingId::OutputDevice,
                tab: SettingsTab::EqSound,
                section: "ROUTING & OUTPUT",
                label: "Active Output Device",
                keywords: "output device speaker headphones dac switch refresh",
                control: ControlView::DualAction {
                    readout: snap.active_output_name.clone(),
                    primary_label: "Switch",
                    primary_action: SettingsAction::CycleOutputDevice,
                    secondary_label: "Refresh",
                    secondary_action: SettingsAction::RefreshOutputs,
                },
            },
            SettingEntry {
                id: SettingId::BufferingMode,
                tab: SettingsTab::EqSound,
                section: "BUFFERING & ENGINE",
                label: "Buffering Mode",
                keywords: "buffer buffering automatic manual latency glitch underrun",
                control: ControlView::Stepper {
                    value: snap.buffering_mode.label().to_string(),
                    hint: Some("Live · 0 restarts".to_string()),
                    prev: SettingsAction::ToggleBufferingMode,
                    next: SettingsAction::ToggleBufferingMode,
                },
            },
            SettingEntry {
                id: SettingId::BufferingTarget,
                tab: SettingsTab::EqSound,
                section: "BUFFERING & ENGINE",
                label: buffering_target_label,
                keywords: "latency buffer frames cushion low balanced extra stability manual",
                control: ControlView::Stepper {
                    value: buffering_target_value,
                    hint: None,
                    prev: SettingsAction::StepBufferingTarget { forward: false },
                    next: SettingsAction::StepBufferingTarget { forward: true },
                },
            },
            SettingEntry {
                id: SettingId::ResamplingMode,
                tab: SettingsTab::EqSound,
                section: "BUFFERING & ENGINE",
                label: "Resampling Quality",
                keywords: "resampling sinc hermite audiophile cpu latency",
                control: ControlView::Stepper {
                    value: resampling_label.to_string(),
                    hint: None,
                    prev: SettingsAction::ToggleResamplingMode,
                    next: SettingsAction::ToggleResamplingMode,
                },
            },
            SettingEntry {
                id: SettingId::AdvancedBuffering,
                tab: SettingsTab::EqSound,
                section: "BUFFERING & ENGINE",
                label: "Diagnostics & Tuning",
                keywords: "diagnostics telemetry recovery advanced audio settings",
                control: ControlView::DualAction {
                    readout: format!("{:.1} ms live", snap.effective_latency_ms),
                    primary_label: "Advanced…",
                    primary_action: SettingsAction::OpenAudioSettings,
                    secondary_label: "Diagnostics…",
                    secondary_action: SettingsAction::OpenAudioDiagnostics,
                },
            },
            SettingEntry {
                id: SettingId::GameMode,
                tab: SettingsTab::EqSound,
                section: "SOUND & HEARING SAFETY",
                label: "Low-Latency Game Mode",
                keywords: "game gaming low latency overlay fast",
                control: ControlView::Toggle {
                    enabled: snap.game_mode_enabled,
                    on_label: "ON",
                    off_label: "OFF",
                    hint: Some("Overlay".to_string()),
                    action: SettingsAction::ToggleGameMode,
                },
            },
            SettingEntry {
                id: SettingId::DacFlavor,
                tab: SettingsTab::EqSound,
                section: "SOUND & HEARING SAFETY",
                label: "DAC Character Flavor",
                keywords: "dac mimicker flavor ifi ibasso chord schiit oem sound",
                control: ControlView::Stepper {
                    value: snap.dac_flavor_label.to_string(),
                    hint: None,
                    prev: SettingsAction::CycleDacFlavor { forward: false },
                    next: SettingsAction::CycleDacFlavor { forward: true },
                },
            },
            SettingEntry {
                id: SettingId::HearingSafeLimit,
                tab: SettingsTab::EqSound,
                section: "SOUND & HEARING SAFETY",
                label: "Hearing Safe Limit",
                keywords: "hearing safety spl db limit volume comfort calibrate ears",
                control: ControlView::StepperWithAction {
                    value: format!("~{} dB", snap.hearing_safe_limit_db),
                    dec_action: SettingsAction::AdjustHearingSafeLimit(-5),
                    inc_action: SettingsAction::AdjustHearingSafeLimit(5),
                    button_label: "Calibrate…",
                    button_action: SettingsAction::OpenHearingCalibration,
                },
            },
            SettingEntry {
                id: SettingId::AcousticGear,
                tab: SettingsTab::EqSound,
                section: "SOUND & HEARING SAFETY",
                label: "Acoustic Gear Profile",
                keywords: "gear headphones iem speaker transducer autoeq profile sync",
                control: ControlView::DualAction {
                    readout: snap.gear_profile_name.clone(),
                    primary_label: "Gear Wizard…",
                    primary_action: SettingsAction::OpenGearWizard,
                    secondary_label: "Auto-Sync",
                    secondary_action: SettingsAction::AutoSyncGear,
                },
            },
            // ── 3. Downloads ────────────────────────────────────────────────────
            SettingEntry {
                id: SettingId::DownloadPolicy,
                tab: SettingsTab::Downloads,
                section: "ACQUISITION",
                label: "Default Format Policy",
                keywords: "download policy lossless flac fallback mp3 soulseek web",
                control: ControlView::Stepper {
                    value: snap.download_policy.label().to_string(),
                    hint: Some("Saved".to_string()),
                    prev: SettingsAction::CycleDownloadPolicy { forward: false },
                    next: SettingsAction::CycleDownloadPolicy { forward: true },
                },
            },
            SettingEntry {
                id: SettingId::Mp3Quality,
                tab: SettingsTab::Downloads,
                section: "ACQUISITION",
                label: "Web Audio Format / Quality",
                keywords: "mp3 quality bitrate 320 v0 aac flac wav opus format",
                control: ControlView::Stepper {
                    value: snap.mp3_quality.label().to_string(),
                    hint: None,
                    prev: SettingsAction::CycleMp3Quality { forward: false },
                    next: SettingsAction::CycleMp3Quality { forward: true },
                },
            },
            SettingEntry {
                id: SettingId::DownloadLyrics,
                tab: SettingsTab::Downloads,
                section: "ACQUISITION",
                label: "Download Synced Lyrics",
                keywords: "lyrics lrc sidecar text",
                control: ControlView::Toggle {
                    enabled: snap.download_lyrics,
                    on_label: "ON (.lrc)",
                    off_label: "OFF",
                    hint: None,
                    action: SettingsAction::ToggleDownloadLyrics,
                },
            },
            SettingEntry {
                id: SettingId::SoulseekEngine,
                tab: SettingsTab::Downloads,
                section: "SOULSEEK NETWORK",
                label: "Soulseek Backend Engine",
                keywords: "soulseek slsk engine native slskd auto backend p2p",
                control: ControlView::Stepper {
                    value: match snap.soulseek_engine {
                        EnginePreference::Auto => "Auto (Native / slskd)".to_string(),
                        EnginePreference::Native => "Native Rust".to_string(),
                        EnginePreference::Slskd => "slskd Daemon".to_string(),
                    },
                    hint: None,
                    prev: SettingsAction::CycleSoulseekEngine { forward: false },
                    next: SettingsAction::CycleSoulseekEngine { forward: true },
                },
            },
            SettingEntry {
                id: SettingId::SoulseekAccount,
                tab: SettingsTab::Downloads,
                section: "SOULSEEK NETWORK",
                label: "Account & File Sharing",
                keywords: "soulseek nicotine account login sharing uploads peers",
                control: ControlView::Action {
                    readout: snap.soulseek_status.clone(),
                    button: "Manage…".to_string(),
                    danger: false,
                    action: SettingsAction::OpenSoulseekAccount,
                },
            },
            SettingEntry {
                id: SettingId::TimelineStyle,
                tab: SettingsTab::Downloads,
                section: "EDITOR & LIBRARY",
                label: "Editor Timeline Style",
                keywords: "editor waveform timeline visual style mirror stereo spectral",
                control: ControlView::Stepper {
                    value: snap.timeline_style.label().to_string(),
                    hint: None,
                    prev: SettingsAction::CycleTimelineStyle { forward: false },
                    next: SettingsAction::CycleTimelineStyle { forward: true },
                },
            },
            SettingEntry {
                id: SettingId::DownloadsFolder,
                tab: SettingsTab::Downloads,
                section: "EDITOR & LIBRARY",
                label: "Downloads Folder & Library",
                keywords: "folder directory music downloads library scan rescan path",
                control: ControlView::DualAction {
                    readout: snap.downloads_dir_display.clone(),
                    primary_label: "Open Folder",
                    primary_action: SettingsAction::OpenDownloadsFolder,
                    secondary_label: "Rescan",
                    secondary_action: SettingsAction::RefreshLibrary,
                },
            },
            // ── 4. Stream ───────────────────────────────────────────────────────
            SettingEntry {
                id: SettingId::StreamSort,
                tab: SettingsTab::Stream,
                section: "QUEUE & DISPLAY",
                label: "Queue Sort Mode",
                keywords: "stream sort queue order artist title duration dividers",
                control: ControlView::Stepper {
                    value: snap.stream_sort_mode.short_label().to_string(),
                    hint: None,
                    prev: SettingsAction::CycleStreamSort { forward: false },
                    next: SettingsAction::CycleStreamSort { forward: true },
                },
            },
            SettingEntry {
                id: SettingId::StreamLeadPlatform,
                tab: SettingsTab::Stream,
                section: "QUEUE & DISPLAY",
                label: "Lead Platform Order",
                keywords: "stream platform order priority spotify apple youtube dividers",
                control: ControlView::Stepper {
                    value: snap.stream_lead_platform.short_label().to_string(),
                    hint: None,
                    prev: SettingsAction::CycleStreamLeadPlatform { forward: false },
                    next: SettingsAction::CycleStreamLeadPlatform { forward: true },
                },
            },
            SettingEntry {
                id: SettingId::StreamPlatformColors,
                tab: SettingsTab::Stream,
                section: "QUEUE & DISPLAY",
                label: "Platform Row Colors",
                keywords: "stream colors badge accent full row spotify apple youtube",
                control: ControlView::Stepper {
                    value: color_label.to_string(),
                    hint: None,
                    prev: SettingsAction::CycleStreamColorMode { forward: false },
                    next: SettingsAction::CycleStreamColorMode { forward: true },
                },
            },
            SettingEntry {
                id: SettingId::StreamVisualizer,
                tab: SettingsTab::Stream,
                section: "QUEUE & DISPLAY",
                label: "Now Playing Visualizer",
                keywords: "stream visualizer wave bars mirror spectrum",
                control: ControlView::Stepper {
                    value: snap.stream_viz_mode.label().to_string(),
                    hint: Some("Saved".to_string()),
                    prev: SettingsAction::CycleStreamVizMode { forward: false },
                    next: SettingsAction::CycleStreamVizMode { forward: true },
                },
            },
            SettingEntry {
                id: SettingId::StreamShuffle,
                tab: SettingsTab::Stream,
                section: "PLAYBACK",
                label: "Shuffle Queue",
                keywords: "stream shuffle random playback",
                control: ControlView::Toggle {
                    enabled: snap.stream_shuffle,
                    on_label: "ON",
                    off_label: "OFF",
                    hint: None,
                    action: SettingsAction::ToggleStreamShuffle,
                },
            },
            SettingEntry {
                id: SettingId::StreamLoopMode,
                tab: SettingsTab::Stream,
                section: "PLAYBACK",
                label: "Repeat / Loop Mode",
                keywords: "stream loop repeat single queue playback",
                control: ControlView::Stepper {
                    value: loop_label.to_string(),
                    hint: None,
                    prev: SettingsAction::CycleStreamLoopMode { forward: false },
                    next: SettingsAction::CycleStreamLoopMode { forward: true },
                },
            },
            SettingEntry {
                id: SettingId::StreamPasteMode,
                tab: SettingsTab::Stream,
                section: "PLAYBACK",
                label: "Playlist Paste Behavior",
                keywords: "stream paste url link preview auto play playlist",
                control: ControlView::Toggle {
                    enabled: snap.stream_paste_mode == PlaylistPasteMode::PreviewFirst,
                    on_label: "Preview First",
                    off_label: "Auto-Play Now",
                    hint: None,
                    action: SettingsAction::ToggleStreamPasteMode,
                },
            },
            SettingEntry {
                id: SettingId::StreamAccounts,
                tab: SettingsTab::Stream,
                section: "ACCOUNTS & CACHE",
                label: "Playlists & Connected Accounts",
                keywords: "stream accounts spotify apple youtube import saved playlists",
                control: ControlView::DualAction {
                    readout: "Import & manage".to_string(),
                    primary_label: "Accounts…",
                    primary_action: SettingsAction::OpenStreamAccounts,
                    secondary_label: "Saved Lists…",
                    secondary_action: SettingsAction::OpenSavedPlaylists,
                },
            },
            SettingEntry {
                id: SettingId::StreamCache,
                tab: SettingsTab::Stream,
                section: "ACCOUNTS & CACHE",
                label: "Stream Audio Cache",
                keywords: "stream cache disk storage clear space mb opus",
                control: ControlView::Action {
                    readout: cache_readout,
                    button: if self.cache_clearing {
                        "Clearing…".to_string()
                    } else {
                        "Clear Cache".to_string()
                    },
                    danger: false,
                    action: SettingsAction::ClearStreamCache,
                },
            },
        ]
    }

    fn visible_entries(&self, snap: &SettingsSnapshot) -> Vec<SettingEntry> {
        let all = self.build_all_entries(snap);
        let q = self.filter_query.trim().to_ascii_lowercase();
        if q.is_empty() {
            all.into_iter()
                .filter(|e| e.tab == self.active_tab)
                .collect()
        } else {
            let tokens: Vec<&str> = q.split_whitespace().collect();
            let mut matched: Vec<(u8, SettingEntry)> = all
                .into_iter()
                .filter_map(|e| {
                    let label_lc = e.label.to_ascii_lowercase();
                    let kw_lc = e.keywords.to_ascii_lowercase();
                    let tab_lc = e.tab.tag().to_ascii_lowercase();
                    let sec_lc = e.section.to_ascii_lowercase();
                    if tokens.iter().all(|tok| label_lc.contains(tok)) {
                        Some((0, e))
                    } else {
                        let primary = format!("{} {} {}", tab_lc, label_lc, kw_lc);
                        if tokens.iter().all(|tok| primary.contains(tok)) {
                            Some((1, e))
                        } else {
                            let full = format!("{} {}", primary, sec_lc);
                            tokens
                                .iter()
                                .all(|tok| full.contains(tok))
                                .then_some((2, e))
                        }
                    }
                })
                .collect();
            matched.sort_by_key(|(rank, _)| *rank);
            matched.into_iter().map(|(_, e)| e).collect()
        }
    }

    fn build_display_rows(&self, entries: &[SettingEntry], filtering: bool) -> Vec<DisplayRow> {
        let mut rows = Vec::new();
        let mut last_section: Option<&'static str> = None;
        for (idx, entry) in entries.iter().enumerate() {
            if !filtering && last_section != Some(entry.section) {
                rows.push(DisplayRow::Section(entry.section));
                last_section = Some(entry.section);
            }
            rows.push(DisplayRow::Item(idx));
        }
        rows
    }

    fn ensure_selected_visible(&mut self, snap: &SettingsSnapshot) {
        let filtering = !self.filter_query.trim().is_empty();
        let entries = self.visible_entries(snap);
        if entries.is_empty() {
            self.selected_idx = 0;
            self.scroll = 0;
            return;
        }
        self.selected_idx = self.selected_idx.min(entries.len() - 1);
        let rows = self.build_display_rows(&entries, filtering);
        let Some(selected_row) = rows
            .iter()
            .position(|r| matches!(r, DisplayRow::Item(i) if *i == self.selected_idx))
        else {
            return;
        };
        let view_h = self.visible_rows.max(1);
        // Keep the section header right above row 0 visible when scrolled to the top item of a section.
        let desired_top = if selected_row > 0
            && matches!(rows.get(selected_row - 1), Some(DisplayRow::Section(_)))
        {
            selected_row - 1
        } else {
            selected_row
        };
        if desired_top < self.scroll {
            self.scroll = desired_top;
        } else if selected_row >= self.scroll + view_h {
            self.scroll = selected_row + 1 - view_h;
        }
        let max_scroll = rows.len().saturating_sub(view_h);
        self.scroll = self.scroll.min(max_scroll);
    }

    pub fn render(
        &mut self,
        f: &mut Frame,
        area: Rect,
        theme: &ThemePalette,
        snap: &SettingsSnapshot,
    ) {
        self.hits.clear();

        if area.width < 20 || area.height < 10 {
            self.modal_rect = area;
            return;
        }

        let target_w = if area.width >= 82 {
            ((area.width as u32 * 84) / 100).clamp(74, 98) as u16
        } else {
            area.width.saturating_sub(2).max(20)
        };
        let width = target_w.min(area.width);
        let target_h = if area.height >= 24 {
            ((area.height as u32 * 82) / 100).clamp(20, 29) as u16
        } else {
            area.height.saturating_sub(2).max(10)
        };
        let height = target_h.min(area.height);

        let modal_rect = Rect::new(
            area.x + area.width.saturating_sub(width) / 2,
            area.y + area.height.saturating_sub(height) / 2,
            width,
            height,
        );
        self.modal_rect = modal_rect;

        f.render_widget(Clear, modal_rect);

        let title = if width >= 48 {
            " Orchestria Settings (\\) "
        } else {
            " Settings (\\) "
        };
        let block = Block::default()
            .title(Span::styled(
                title,
                Style::default()
                    .fg(theme.primary)
                    .add_modifier(Modifier::BOLD),
            ))
            .borders(Borders::ALL)
            .border_type(BorderType::Rounded)
            .border_style(Style::default().fg(theme.border));
        let inner = block.inner(modal_rect);
        f.render_widget(block, modal_rect);

        if inner.width < 12 || inner.height < 6 {
            return;
        }

        let compact = inner.width < 70;
        let has_notice = self.last_notice.is_some();
        let notice_h = if has_notice && inner.height >= 10 {
            1
        } else {
            0
        };

        let sections = Layout::default()
            .direction(Direction::Vertical)
            .constraints([
                Constraint::Length(1),        // 0: Subtab bar + Filter pill
                Constraint::Length(1),        // 1: Divider
                Constraint::Min(3),           // 2: Scrollable settings body
                Constraint::Length(notice_h), // 3: Optional live feedback / warning line
                Constraint::Length(1),        // 4: Footer divider
                Constraint::Length(1),        // 5: Footer hints + Close button
            ])
            .split(inner);

        self.render_tab_and_filter_bar(f, sections[0], theme, compact);
        self.render_divider(f, sections[1], theme, None);
        self.render_body(f, sections[2], theme, snap, compact);
        if notice_h > 0 {
            if let Some(ref note) = self.last_notice {
                let color = if self.reset_confirm_pending {
                    theme.warning
                } else {
                    theme.accent
                };
                let text = format!(
                    " {}",
                    truncate_display_str(note, sections[3].width.saturating_sub(2) as usize)
                );
                f.render_widget(
                    Paragraph::new(Line::from(Span::styled(text, Style::default().fg(color)))),
                    sections[3],
                );
            }
        }
        self.render_divider(f, sections[4], theme, None);
        self.render_footer(f, sections[5], theme, compact);
    }

    fn render_tab_and_filter_bar(
        &mut self,
        f: &mut Frame,
        area: Rect,
        theme: &ThemePalette,
        compact: bool,
    ) {
        let filtering = self.editing_filter || !self.filter_query.is_empty();
        let mut spans: Vec<Span> = Vec::new();
        let mut cx = area.x;
        let max_x = area.x.saturating_add(area.width);

        // Compute right-side filter pill first so tabs never collide with it.
        let filter_pill = if self.editing_filter {
            let max_q = if compact { 8 } else { 14 };
            let shown = truncate_display_str(&self.filter_query, max_q);
            format!("[/ {}█]", shown)
        } else if !self.filter_query.is_empty() {
            let max_q = if compact { 7 } else { 12 };
            let shown = truncate_display_str(&self.filter_query, max_q);
            format!("[/ {} ×]", shown)
        } else if compact {
            "[/]".to_string()
        } else {
            "[/ Filter]".to_string()
        };
        let filter_w = unicode_display_width(&filter_pill) as u16;
        let tab_limit_x = max_x.saturating_sub(filter_w.saturating_add(2));

        spans.push(Span::raw(" "));
        cx = cx.saturating_add(1);

        let avail_tabs_w = tab_limit_x.saturating_sub(cx) as usize;
        let wide_labels_w: usize = SettingsTab::ALL
            .iter()
            .map(|&tab| {
                let active = !filtering && tab == self.active_tab;
                let text = if active {
                    format!("[● {}]", tab.label())
                } else {
                    format!("[ {} ]", tab.label())
                };
                unicode_display_width(&text)
            })
            .sum();
        let tab_gaps = SettingsTab::ALL.len().saturating_sub(1);
        let (use_compact_tabs, tab_sep) =
            if !compact && wide_labels_w + tab_gaps * 2 <= avail_tabs_w {
                (false, "  ")
            } else if !compact && wide_labels_w + tab_gaps <= avail_tabs_w {
                (false, " ")
            } else {
                (true, " ")
            };

        for (i, &tab) in SettingsTab::ALL.iter().enumerate() {
            let active = !filtering && tab == self.active_tab;
            let text = if use_compact_tabs {
                if active {
                    format!("[{}]", tab.short_label())
                } else {
                    format!(" {} ", tab.short_label())
                }
            } else if active {
                format!("[● {}]", tab.label())
            } else {
                format!("[ {} ]", tab.label())
            };
            let w = unicode_display_width(&text) as u16;
            if cx.saturating_add(w) > tab_limit_x {
                break;
            }
            let rect = Rect::new(cx, area.y, w, 1);
            self.hits.push((rect, SettingsHit::Tab(tab)));
            let style = if active {
                Style::default()
                    .fg(theme.accent)
                    .add_modifier(Modifier::BOLD)
            } else {
                Style::default().fg(theme.text_dim)
            };
            spans.push(Span::styled(text, style));
            cx = cx.saturating_add(w);
            if i + 1 < SettingsTab::ALL.len() && cx < tab_limit_x {
                let sw = tab_sep.len() as u16;
                if cx.saturating_add(sw) <= tab_limit_x {
                    spans.push(Span::raw(tab_sep));
                    cx = cx.saturating_add(sw);
                }
            }
        }

        // Right-aligned filter pill
        if filter_w < area.width && cx < max_x.saturating_sub(filter_w) {
            let filter_x = max_x.saturating_sub(filter_w.saturating_add(1));
            let gap = filter_x.saturating_sub(cx) as usize;
            if gap > 0 {
                spans.push(Span::raw(" ".repeat(gap)));
            }
            let filter_rect = Rect::new(filter_x, area.y, filter_w, 1);
            self.hits.push((filter_rect, SettingsHit::FilterBar));
            if !self.editing_filter && !self.filter_query.is_empty() && filter_w >= 3 {
                let clear_rect = Rect::new(filter_x + filter_w - 2, area.y, 2, 1);
                self.hits.push((clear_rect, SettingsHit::FilterClear));
            }
            let fstyle = if self.editing_filter {
                Style::default()
                    .fg(theme.primary)
                    .add_modifier(Modifier::BOLD)
            } else if !self.filter_query.is_empty() {
                Style::default()
                    .fg(theme.accent)
                    .add_modifier(Modifier::BOLD)
            } else {
                Style::default().fg(theme.secondary)
            };
            spans.push(Span::styled(filter_pill, fstyle));
        }

        f.render_widget(Paragraph::new(Line::from(spans)), area);
    }

    fn render_divider(
        &self,
        f: &mut Frame,
        area: Rect,
        theme: &ThemePalette,
        right_badge: Option<&str>,
    ) {
        let w = area.width as usize;
        if let Some(badge) = right_badge {
            let bw = unicode_display_width(badge);
            if bw + 4 < w {
                let left = "─".repeat(w - bw - 2);
                let line = Line::from(vec![
                    Span::styled(left, Style::default().fg(theme.text_dim)),
                    Span::raw(" "),
                    Span::styled(badge.to_string(), Style::default().fg(theme.secondary)),
                    Span::raw(" "),
                ]);
                f.render_widget(Paragraph::new(line), area);
                return;
            }
        }
        let line = Line::from(Span::styled(
            "─".repeat(w),
            Style::default().fg(theme.text_dim),
        ));
        f.render_widget(Paragraph::new(line), area);
    }

    fn render_body(
        &mut self,
        f: &mut Frame,
        area: Rect,
        theme: &ThemePalette,
        snap: &SettingsSnapshot,
        compact: bool,
    ) {
        let filtering = !self.filter_query.trim().is_empty();
        let entries = self.visible_entries(snap);
        let view_h = area.height as usize;
        self.visible_rows = view_h.max(1);

        if entries.is_empty() {
            self.selected_idx = 0;
            self.scroll = 0;
            let msg = format!(
                " No settings match \"{}\". Press [Esc] to clear filter.",
                self.filter_query.trim()
            );
            let p = Paragraph::new(Line::from(Span::styled(
                truncate_display_str(&msg, area.width as usize),
                Style::default().fg(theme.text_dim),
            )));
            f.render_widget(p, area);
            return;
        }

        self.ensure_selected_visible(snap);
        let rows = self.build_display_rows(&entries, filtering);
        let total_rows = rows.len();
        let has_above = self.scroll > 0;
        let has_below = self.scroll + view_h < total_rows;

        let mut lines: Vec<Line> = Vec::with_capacity(view_h);
        for offset in 0..view_h {
            let row_idx = self.scroll + offset;
            let Some(row) = rows.get(row_idx) else {
                lines.push(Line::raw(""));
                continue;
            };
            let y = area.y + offset as u16;
            let row_rect = Rect::new(area.x, y, area.width, 1);

            match row {
                DisplayRow::Section(sec) => {
                    let scroll_mark = if offset == 0 && has_above {
                        " ▲"
                    } else if offset + 1 == view_h && has_below {
                        " ▼"
                    } else {
                        ""
                    };
                    let scroll_w = unicode_display_width(scroll_mark);
                    let avail = (area.width as usize).saturating_sub(2 + scroll_w);
                    let title = truncate_display_str(sec, avail);
                    let pad = (area.width as usize)
                        .saturating_sub(2 + unicode_display_width(&title) + scroll_w);
                    lines.push(Line::from(vec![
                        Span::raw("  "),
                        Span::styled(
                            title,
                            Style::default()
                                .fg(theme.secondary)
                                .add_modifier(Modifier::BOLD),
                        ),
                        Span::raw(" ".repeat(pad)),
                        Span::styled(scroll_mark, Style::default().fg(theme.accent)),
                    ]));
                }
                DisplayRow::Item(entry_idx) => {
                    let entry = &entries[*entry_idx];
                    let selected = *entry_idx == self.selected_idx;
                    self.hits
                        .push((row_rect, SettingsHit::RowSelect(*entry_idx)));
                    let line = self.render_setting_row(
                        *entry_idx, entry, row_rect, selected, filtering, compact, theme,
                    );
                    lines.push(line);
                }
            }
        }

        f.render_widget(Paragraph::new(lines), area);
    }

    #[allow(clippy::too_many_arguments)]
    fn render_setting_row(
        &mut self,
        entry_idx: usize,
        entry: &SettingEntry,
        row_rect: Rect,
        selected: bool,
        filtering: bool,
        compact: bool,
        theme: &ThemePalette,
    ) -> Line<'static> {
        let total_w = row_rect.width as usize;
        let prefix = if selected { " ▸ " } else { "   " };
        let prefix_w = 3usize;

        let tag_str = if filtering {
            format!("[{}] ", entry.tab.short_label())
        } else {
            String::new()
        };
        let tag_w = unicode_display_width(&tag_str);

        let label_col_w = if compact {
            (total_w.saturating_mul(42) / 100).clamp(14, 24)
        } else {
            (total_w.saturating_mul(36) / 100).clamp(24, 34)
        };
        let max_label_w = label_col_w.saturating_sub(tag_w);
        let label_shown = truncate_display_str(entry.label, max_label_w);
        let used_left = prefix_w + tag_w + unicode_display_width(&label_shown);
        let left_pad = (prefix_w + label_col_w).saturating_sub(used_left);

        let label_style = if selected {
            Style::default()
                .fg(theme.primary)
                .add_modifier(Modifier::BOLD)
        } else {
            Style::default().fg(theme.text)
        };

        let mut spans: Vec<Span<'static>> = vec![Span::styled(
            prefix.to_string(),
            Style::default()
                .fg(theme.accent)
                .add_modifier(Modifier::BOLD),
        )];
        if !tag_str.is_empty() {
            spans.push(Span::styled(tag_str, Style::default().fg(theme.secondary)));
        }
        spans.push(Span::styled(label_shown, label_style));
        spans.push(Span::raw(" ".repeat(left_pad + 1)));

        let ctrl_x = row_rect
            .x
            .saturating_add((prefix_w + label_col_w + 1) as u16);
        let ctrl_w = row_rect
            .x
            .saturating_add(row_rect.width)
            .saturating_sub(ctrl_x)
            .saturating_sub(1) as usize;

        if ctrl_w < 6 {
            return Line::from(spans);
        }

        match &entry.control {
            ControlView::Stepper {
                value,
                hint,
                prev,
                next,
            } => {
                let hint_text = if !compact {
                    hint.as_ref()
                        .map(|h| format!("  ({})", h))
                        .unwrap_or_default()
                } else {
                    String::new()
                };
                let hint_w = unicode_display_width(&hint_text);
                let val_budget = ctrl_w.saturating_sub(6 + hint_w).max(4);
                let val_shown = truncate_display_str(value, val_budget);
                let val_w = unicode_display_width(&val_shown);

                let prev_str = "◂ ";
                let next_str = " ▸";
                let prev_rect = Rect::new(ctrl_x, row_rect.y, 2, 1);
                let next_x = ctrl_x.saturating_add((2 + val_w) as u16);
                let next_rect = Rect::new(next_x, row_rect.y, 2, 1);
                self.hits
                    .push((prev_rect, SettingsHit::RowAction(entry_idx, prev.clone())));
                self.hits
                    .push((next_rect, SettingsHit::RowAction(entry_idx, next.clone())));

                let arrow_color = if selected {
                    theme.accent
                } else {
                    theme.secondary
                };
                spans.push(Span::styled(
                    prev_str.to_string(),
                    Style::default()
                        .fg(arrow_color)
                        .add_modifier(Modifier::BOLD),
                ));
                spans.push(Span::styled(
                    val_shown,
                    Style::default()
                        .fg(if selected { theme.accent } else { theme.text })
                        .add_modifier(Modifier::BOLD),
                ));
                spans.push(Span::styled(
                    next_str.to_string(),
                    Style::default()
                        .fg(arrow_color)
                        .add_modifier(Modifier::BOLD),
                ));
                if !hint_text.is_empty() && 4 + val_w + hint_w <= ctrl_w {
                    spans.push(Span::styled(hint_text, Style::default().fg(theme.text_dim)));
                }
            }
            ControlView::Toggle {
                enabled,
                on_label,
                off_label,
                hint,
                action,
            } => {
                let pill_raw = if *enabled {
                    format!("[ ● {} ]", on_label)
                } else {
                    format!("[ ○ {} ]", off_label)
                };
                let pill = truncate_display_str(&pill_raw, ctrl_w);
                let pill_w = unicode_display_width(&pill) as u16;
                self.hits.push((
                    Rect::new(ctrl_x, row_rect.y, pill_w, 1),
                    SettingsHit::RowAction(entry_idx, action.clone()),
                ));
                let pill_color = if *enabled {
                    theme.success
                } else {
                    theme.text_dim
                };
                spans.push(Span::styled(
                    pill,
                    Style::default().fg(pill_color).add_modifier(Modifier::BOLD),
                ));
                if !compact {
                    if let Some(h) = hint {
                        let ht = format!("  ({})", h);
                        if pill_w as usize + unicode_display_width(&ht) <= ctrl_w {
                            spans.push(Span::styled(ht, Style::default().fg(theme.text_dim)));
                        }
                    }
                }
            }
            ControlView::Action {
                readout,
                button,
                danger,
                action,
            } => {
                let btn_text = format!("[ {} ]", button);
                let btn_w = unicode_display_width(&btn_text);
                let readout_budget = ctrl_w.saturating_sub(btn_w + 2);
                let mut cur_x = ctrl_x;
                if readout_budget >= 6 && !readout.is_empty() {
                    let shown = truncate_display_str(readout, readout_budget);
                    let sw = unicode_display_width(&shown);
                    let gap = ctrl_w.saturating_sub(sw + btn_w).max(1);
                    spans.push(Span::styled(shown, Style::default().fg(theme.text_dim)));
                    spans.push(Span::raw(" ".repeat(gap)));
                    cur_x = cur_x.saturating_add((sw + gap) as u16);
                }
                let btn_shown = truncate_display_str(&btn_text, ctrl_w);
                let btn_shown_w = unicode_display_width(&btn_shown) as u16;
                self.hits.push((
                    Rect::new(cur_x, row_rect.y, btn_shown_w, 1),
                    SettingsHit::RowAction(entry_idx, action.clone()),
                ));
                let btn_color = if *danger {
                    if selected {
                        theme.error
                    } else {
                        theme.warning
                    }
                } else if selected {
                    theme.accent
                } else {
                    theme.secondary
                };
                spans.push(Span::styled(
                    btn_shown,
                    Style::default().fg(btn_color).add_modifier(Modifier::BOLD),
                ));
            }
            ControlView::DualAction {
                readout,
                primary_label,
                primary_action,
                secondary_label,
                secondary_action,
            } => {
                let btn1 = format!("[ {} ]", primary_label);
                let btn2 = format!("[ {} ]", secondary_label);
                let b1_w = unicode_display_width(&btn1);
                let b2_w = unicode_display_width(&btn2);
                let both_w = b1_w + 1 + b2_w;

                let mut cur_x = ctrl_x;
                let readout_budget = ctrl_w.saturating_sub(both_w + 2);
                if readout_budget >= 6 && !readout.is_empty() {
                    let shown = truncate_display_str(readout, readout_budget);
                    let sw = unicode_display_width(&shown);
                    let gap = ctrl_w.saturating_sub(sw + both_w).max(1);
                    spans.push(Span::styled(shown, Style::default().fg(theme.text_dim)));
                    spans.push(Span::raw(" ".repeat(gap)));
                    cur_x = cur_x.saturating_add((sw + gap) as u16);
                }

                let btn1_color = if selected && !self.secondary_focus {
                    theme.accent
                } else {
                    theme.secondary
                };
                let btn2_color = if selected && self.secondary_focus {
                    theme.accent
                } else {
                    theme.primary
                };

                if (cur_x - ctrl_x) as usize + b1_w <= ctrl_w {
                    self.hits.push((
                        Rect::new(cur_x, row_rect.y, b1_w as u16, 1),
                        SettingsHit::RowAction(entry_idx, primary_action.clone()),
                    ));
                    spans.push(Span::styled(
                        btn1,
                        Style::default().fg(btn1_color).add_modifier(Modifier::BOLD),
                    ));
                    cur_x = cur_x.saturating_add(b1_w as u16);
                }
                if (cur_x - ctrl_x) as usize + 1 + b2_w <= ctrl_w {
                    spans.push(Span::raw(" "));
                    cur_x = cur_x.saturating_add(1);
                    self.hits.push((
                        Rect::new(cur_x, row_rect.y, b2_w as u16, 1),
                        SettingsHit::RowAction(entry_idx, secondary_action.clone()),
                    ));
                    spans.push(Span::styled(
                        btn2,
                        Style::default().fg(btn2_color).add_modifier(Modifier::BOLD),
                    ));
                }
            }
            ControlView::StepperWithAction {
                value,
                dec_action,
                inc_action,
                button_label,
                button_action,
            } => {
                let dec_str = "[-]";
                let inc_str = "[+]";
                let btn_str = format!("[ {} ]", button_label);
                let val_pad = format!(" {} ", value);

                let dec_w = 3u16;
                let val_w = unicode_display_width(&val_pad) as u16;
                let inc_w = 3u16;
                let btn_w = unicode_display_width(&btn_str) as u16;

                let mut cur_x = ctrl_x;
                self.hits.push((
                    Rect::new(cur_x, row_rect.y, dec_w, 1),
                    SettingsHit::RowAction(entry_idx, dec_action.clone()),
                ));
                spans.push(Span::styled(
                    dec_str.to_string(),
                    Style::default()
                        .fg(theme.secondary)
                        .add_modifier(Modifier::BOLD),
                ));
                cur_x = cur_x.saturating_add(dec_w);

                spans.push(Span::styled(
                    val_pad,
                    Style::default()
                        .fg(if selected { theme.accent } else { theme.text })
                        .add_modifier(Modifier::BOLD),
                ));
                cur_x = cur_x.saturating_add(val_w);

                self.hits.push((
                    Rect::new(cur_x, row_rect.y, inc_w, 1),
                    SettingsHit::RowAction(entry_idx, inc_action.clone()),
                ));
                spans.push(Span::styled(
                    inc_str.to_string(),
                    Style::default()
                        .fg(theme.secondary)
                        .add_modifier(Modifier::BOLD),
                ));
                cur_x = cur_x.saturating_add(inc_w);

                let used = (cur_x - ctrl_x) as usize;
                if used + 2 + btn_w as usize <= ctrl_w {
                    let gap = ctrl_w.saturating_sub(used + btn_w as usize).max(2);
                    spans.push(Span::raw(" ".repeat(gap)));
                    cur_x = cur_x.saturating_add(gap as u16);
                    self.hits.push((
                        Rect::new(cur_x, row_rect.y, btn_w, 1),
                        SettingsHit::RowAction(entry_idx, button_action.clone()),
                    ));
                    spans.push(Span::styled(
                        btn_str,
                        Style::default()
                            .fg(if selected {
                                theme.accent
                            } else {
                                theme.secondary
                            })
                            .add_modifier(Modifier::BOLD),
                    ));
                }
            }
        }

        Line::from(spans)
    }

    fn render_footer(&mut self, f: &mut Frame, area: Rect, theme: &ThemePalette, compact: bool) {
        let close_btn = if compact {
            "[ Close ]"
        } else {
            "[ Close (Esc) ]"
        };
        let close_w = unicode_display_width(close_btn) as u16;
        let hints = if self.editing_filter {
            " Type to filter · [Enter] Done · [Esc] Clear"
        } else if compact {
            " [1-4] Tab · [↑↓] Nav · [←→/↵] Change"
        } else {
            " [1-4] Subtab   [↑/↓] Select   [←/→ / Enter] Change   [/] Filter"
        };

        let left_budget = (area.width as usize).saturating_sub(close_w as usize + 2);
        let left_shown = truncate_display_str(hints, left_budget);
        let left_w = unicode_display_width(&left_shown);
        let gap = (area.width as usize).saturating_sub(left_w + close_w as usize + 1);

        if area.width > close_w + 1 {
            let close_x = area.x + area.width - close_w - 1;
            self.hits.push((
                Rect::new(close_x, area.y, close_w, 1),
                SettingsHit::CloseBtn,
            ));
        }

        let line = Line::from(vec![
            Span::styled(left_shown, Style::default().fg(theme.text_dim)),
            Span::raw(" ".repeat(gap)),
            Span::styled(
                close_btn,
                Style::default()
                    .fg(theme.secondary)
                    .add_modifier(Modifier::BOLD),
            ),
            Span::raw(" "),
        ]);
        f.render_widget(Paragraph::new(line), area);
    }
}

/// Sums sizes of verified app-owned `orchestria_stream_*` cache files in `dir`.
pub fn measure_stream_cache_bytes(dir: &std::path::Path) -> u64 {
    let Ok(entries) = fs::read_dir(dir) else {
        return 0;
    };
    let mut total = 0u64;
    for entry in entries.flatten() {
        let path = entry.path();
        if !is_app_owned_cache_file_in(&path, dir) {
            continue;
        }
        if let Ok(meta) = entry.metadata() {
            total = total.saturating_add(meta.len());
        }
    }
    total
}

/// Removes verified app-owned `orchestria_stream_*` cache files in `dir`, skipping `active_path`.
/// Returns removed count, freed bytes, and remaining cache bytes computed off the UI thread.
pub fn clear_stream_cache_files(
    dir: &std::path::Path,
    active_path: Option<&std::path::Path>,
) -> Result<CacheClearOutcome, String> {
    let Ok(entries) = fs::read_dir(dir) else {
        return Ok(CacheClearOutcome {
            removed: 0,
            freed_bytes: 0,
            remaining_bytes: 0,
        });
    };
    let active_canon = active_path.and_then(|p| fs::canonicalize(p).ok());
    let mut removed = 0usize;
    let mut freed_bytes = 0u64;

    for entry in entries.flatten() {
        let path = entry.path();
        if !is_app_owned_cache_file_in(&path, dir) {
            continue;
        }
        if let Some(ref active) = active_canon {
            if fs::canonicalize(&path).ok().as_ref() == Some(active) {
                continue;
            }
        }
        let size = entry.metadata().map(|m| m.len()).unwrap_or(0);
        if fs::remove_file(&path).is_ok() {
            removed += 1;
            freed_bytes = freed_bytes.saturating_add(size);
        }
    }
    let remaining_bytes = measure_stream_cache_bytes(dir);
    Ok(CacheClearOutcome {
        removed,
        freed_bytes,
        remaining_bytes,
    })
}

fn format_bytes_mb(bytes: u64) -> String {
    if bytes == 0 {
        "0 MB".to_string()
    } else if bytes < 1024 * 1024 {
        format!("{:.1} KB", bytes as f64 / 1024.0)
    } else {
        format!("{:.1} MB", bytes as f64 / (1024.0 * 1024.0))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::theme::ThemeKind;
    use ratatui::backend::TestBackend;
    use ratatui::Terminal;

    fn sample_snapshot() -> SettingsSnapshot {
        SettingsSnapshot {
            theme_name: "Tokyo Night",
            active_layout_summary: "Audio Output: Original".to_string(),
            auto_update_mode: AutoUpdateMode::AutoInstall,
            current_version: env!("CARGO_PKG_VERSION"),
            setup_summary: "Sound Engine Ready".to_string(),
            system_capture_enabled: true,
            output_auto_pick: true,
            active_output_name: "MacBook Pro Speakers".to_string(),
            buffering_mode: BufferingMode::Automatic,
            buffering_preference: BufferingPreference::Balanced,
            manual_frames: 1024,
            input_sample_rate: 48_000,
            resampling_mode: ResamplingMode::AudiophileSinc,
            effective_latency_ms: 21.3,
            game_mode_enabled: false,
            dac_flavor_label: "Neutral OEM Reference",
            hearing_safe_limit_db: 75,
            gear_profile_name: "Studio Headphones".to_string(),
            download_policy: AcquisitionPolicy::LosslessOnly,
            mp3_quality: Mp3Quality::Mp3_320k,
            download_lyrics: true,
            soulseek_engine: EnginePreference::Auto,
            soulseek_status: "@demo · Polite".to_string(),
            timeline_style: TimelineVisualStyle::MirrorStudio,
            downloads_dir_display: "~/Music/Orchestria".to_string(),
            stream_sort_mode: TrackSortMode::PlatformDividers,
            stream_lead_platform: DividerPlatformPriority::SpotifyFirst,
            stream_color_mode: PlatformColorMode::Accent,
            stream_viz_mode: NowPlayingVizMode::Wave,
            stream_shuffle: false,
            stream_loop_mode: LoopMode::Off,
            stream_paste_mode: PlaylistPasteMode::PreviewFirst,
        }
    }

    #[test]
    fn settings_modal_renders_wide_and_narrow_without_panics_and_switches_tabs() {
        let theme = ThemePalette::for_kind(ThemeKind::TokyoNight);
        let snap = sample_snapshot();
        let mut modal = SettingsModal::open_for_workstation(WorkstationMode::SystemEq);
        assert_eq!(modal.active_tab, SettingsTab::EqSound);

        for (w, h) in [(110, 32), (84, 24), (80, 24), (50, 16), (44, 14)] {
            for tab in SettingsTab::ALL {
                modal.select_tab(tab);
                let mut term = Terminal::new(TestBackend::new(w, h)).unwrap();
                term.draw(|f| modal.render(f, f.area(), &theme, &snap))
                    .unwrap();
                assert!(modal.modal_rect.width <= w);
                assert!(modal.modal_rect.height <= h);
                if w >= 50 {
                    for expected_tab in SettingsTab::ALL {
                        assert!(
                            modal.hits.iter().any(
                                |(_, h)| matches!(h, SettingsHit::Tab(t) if *t == expected_tab)
                            ),
                            "All 4 workstation subtabs must remain visible at {}x{} (missing {:?})",
                            w,
                            h,
                            expected_tab
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn settings_modal_paste_filter_sanitizes_newlines_and_filters() {
        let snap = sample_snapshot();
        let mut modal = SettingsModal::open_for_workstation(WorkstationMode::SystemEq);
        // Ignored when filter bar is not focused
        modal.paste_filter("theme");
        assert!(modal.filter_query.is_empty());

        modal.handle_key(KeyCode::Char('/').into(), &snap);
        modal.paste_filter("  cache\n\t ");
        assert_eq!(modal.filter_query, "cache");
        modal.handle_key(KeyCode::Enter.into(), &snap);
        assert_eq!(
            modal.handle_key(KeyCode::Enter.into(), &snap),
            SettingsAction::ClearStreamCache
        );
    }

    #[test]
    fn settings_modal_cross_tab_filter_finds_cache_and_theme() {
        let snap = sample_snapshot();
        let mut modal = SettingsModal::open_for_workstation(WorkstationMode::SystemEq);

        modal.handle_key(KeyCode::Char('/').into(), &snap);
        assert!(modal.editing_filter);
        for c in "cache".chars() {
            modal.handle_key(KeyCode::Char(c).into(), &snap);
        }
        modal.handle_key(KeyCode::Enter.into(), &snap);
        assert!(!modal.editing_filter);

        let act = modal.handle_key(KeyCode::Enter.into(), &snap);
        assert_eq!(act, SettingsAction::ClearStreamCache);
    }

    #[test]
    fn settings_modal_reset_all_requires_two_step_confirmation() {
        let snap = sample_snapshot();
        let mut modal = SettingsModal::open_for_workstation(WorkstationMode::SystemEq);
        modal.select_tab(SettingsTab::General);

        // Jump to last item (Factory Defaults)
        modal.handle_key(KeyCode::End.into(), &snap);
        assert_eq!(
            modal.handle_key(KeyCode::Enter.into(), &snap),
            SettingsAction::None
        );
        assert!(modal.reset_confirm_pending);

        assert_eq!(
            modal.handle_key(KeyCode::Enter.into(), &snap),
            SettingsAction::ConfirmResetAllSettings
        );
        assert!(!modal.reset_confirm_pending);
    }
}
