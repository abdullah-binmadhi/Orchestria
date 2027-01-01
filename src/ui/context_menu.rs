//! Floating Cursor-Anchored Right-Click Context Menus for Orchestria.
//!
//! Inspired by Solus (`src/ui/context_menu.rs`) and Phaenna (`src/ui/help.rs`):
//! Every workspace and modal supports rich, context-aware right-click actions
//! with 1:1 keyboard shortcut parity and cross-platform clipboard / folder helpers.

use std::path::Path;
use std::process::{Command, Stdio};

use ratatui::{
    layout::Rect,
    style::{Modifier, Style},
    text::{Line, Span},
    widgets::{Block, BorderType, Borders, Clear, Paragraph},
    Frame,
};

use super::keybinds_modal::rect_contains;
use super::theme::ThemePalette;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ContextTarget {
    ReleaseCandidate(usize),
    DownloadJob(usize),
    DownloaderCanvas,
    LibraryTrack(std::path::PathBuf),
    LibraryAlbum(usize),
    DownloaderEqCanvas,
    DownloaderPlayerCanvas,
    EditorCanvas,
    EditorWaveform(usize),
    SystemEqCanvas,
    AudioOutput,
    HearingSafetyPanel,
    VisualsTile(usize),
    StreamingTrack(usize),
    StreamingCanvas,
    GlobalCanvas,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EntryTone {
    Normal,
    Primary,
    Accent,
    Danger,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ContextAction {
    // Release Picker (Picture 1)
    ReleaseDownloadTrack,
    ReleaseDownloadAlbum,
    ReleaseCheckQuality,
    ReleaseFastWebDownload,
    ReleaseCopyFileName,
    ReleaseCopyFullPath,
    ReleaseCopyPeerUsername,
    ReleaseBlockPeer,
    ReleaseCycleSort,
    ReleaseFilter,
    ReleaseEditSearch,

    // Download Queue (Picture 2)
    JobPlayTrack(usize),
    JobSendToEq(usize),
    JobSendToEditor(usize),
    JobOpenReleasePicker(usize),
    JobEnhanceQuality(usize),
    JobSearchSameTrackAgain(usize),
    JobCopyTrackTitle(usize),
    JobOpenDownloadsFolder,
    JobRemoveFromQueue(usize),

    // Downloaded Library & Editing Lab
    LibraryPlay(std::path::PathBuf),
    LibrarySendToEq(std::path::PathBuf),
    LibrarySendToEditor(std::path::PathBuf),
    LibraryAddToMerge(std::path::PathBuf),
    LibraryExportTrackEq(std::path::PathBuf),
    LibraryOpenFolder(std::path::PathBuf),
    LibraryDeleteTrack(std::path::PathBuf),
    LibraryToggleAlbum(usize),
    LibraryPlayAlbumFirst(usize),
    LibraryExportAlbumEq(usize),
    LibraryRefresh,

    // Audio Editor & EQ Lab / Player
    DownloaderTogglePlay,
    DownloaderEqToggleBypass,
    DownloaderEqToggleHpf,
    DownloaderEqToggleAir,
    DownloaderEqReset,
    DownloaderPlayerRestart,
    DownloaderPlayerPrevTrack,
    DownloaderPlayerNextTrack,
    DownloaderPlayerToggleMute,
    DownloaderPlayerSendToEq,
    DownloaderPlayerSendToEditor,
    EditorSetInAtFrame(usize),
    EditorSetOutAtFrame(usize),
    EditorTrim,
    EditorCut,
    EditorToggleLoop,
    EditorBakeLoop,
    EditorFade,
    EditorNormalize,
    EditorBakeMerge,
    EditorUndo,
    EditorRedo,
    EditorNextTimelineStyle,
    EditorPrevTimelineStyle,
    OpenExportModal,

    // Downloader Canvas
    OpenSearchModal,
    OpenSoulseekAccount,
    ReconnectSoulseek,
    OpenDownloadsFolder,

    // System EQ & Sound
    ToggleSystemEq,
    ToggleOutputAutoPick,
    RefreshOutputs,
    ResyncAudio,
    RecoverAudio,
    RetryCapture,
    OpenAudioSettings,
    OpenAudioDiagnostics,
    UseAutomaticBuffering,
    ToggleAudioPause,
    CycleOutput,
    SwitchDac,
    ToggleGameMode,
    ToggleTestSound,
    SavePreset,
    ResetEq,

    // Hearing Safety
    OpenHearingSafety,
    LowerVolumeToSafe,
    ToggleHearingDigitalView,

    // Visuals Studio
    VisualsOpenPicker(usize),
    VisualsNextMode(usize),
    VisualsPrevMode(usize),
    VisualsOpenLayoutPicker,
    VisualsCycleLayout,
    VisualsToggleZoom(usize),
    VisualsResetDefaults,

    // Streaming Hub
    StreamingPlayTrack(usize),
    StreamingTogglePause,
    StreamingNextTrack,
    StreamingPrevTrack,
    StreamingToggleShuffle,
    StreamingToggleLoop,
    StreamingOpenAccounts,
    StreamingRemoveTrack(usize),

    // Global
    OpenSettings,
    OpenLayout,
    SwitchWorkspace,
    CycleTheme,
    OpenKeybinds,
}

#[derive(Debug, Clone)]
pub enum ContextMenuItem {
    Entry {
        label: String,
        shortcut: &'static str,
        action: ContextAction,
        tone: EntryTone,
    },
    Divider,
}

#[derive(Debug, Clone)]
pub struct ContextMenuState {
    pub title: String,
    pub target: ContextTarget,
    pub anchor_x: u16,
    pub anchor_y: u16,
    pub items: Vec<ContextMenuItem>,
    /// Index among selectable `Entry` items (skipping dividers).
    pub cursor: usize,
    first_row: usize,
    pub rect: Rect,
    /// `(row_rect, entry_index, action)` populated on render.
    pub hitboxes: Vec<(Rect, usize, ContextAction)>,
}

impl ContextMenuState {
    pub fn open(target: ContextTarget, anchor_x: u16, anchor_y: u16) -> Self {
        let (title, mut items) = build_items(&target);
        if matches!(
            target,
            ContextTarget::SystemEqCanvas
                | ContextTarget::DownloaderCanvas
                | ContextTarget::DownloaderEqCanvas
                | ContextTarget::DownloaderPlayerCanvas
                | ContextTarget::EditorCanvas
                | ContextTarget::EditorWaveform(_)
                | ContextTarget::VisualsTile(_)
                | ContextTarget::StreamingCanvas
        ) {
            items.push(entry(
                "Layout & Scaling…",
                ":layout",
                ContextAction::OpenLayout,
                EntryTone::Accent,
            ));
            items.push(entry(
                "Settings…",
                "\\",
                ContextAction::OpenSettings,
                EntryTone::Accent,
            ));
        }
        Self {
            title,
            target,
            anchor_x,
            anchor_y,
            items,
            cursor: 0,
            first_row: 0,
            rect: Rect::default(),
            hitboxes: Vec::new(),
        }
    }

    pub fn entry_count(&self) -> usize {
        self.items
            .iter()
            .filter(|i| matches!(i, ContextMenuItem::Entry { .. }))
            .count()
    }

    pub fn move_up(&mut self) {
        let count = self.entry_count();
        if count == 0 {
            return;
        }
        if self.cursor == 0 {
            self.cursor = count - 1;
        } else {
            self.cursor -= 1;
        }
    }

    pub fn move_down(&mut self) {
        let count = self.entry_count();
        if count == 0 {
            return;
        }
        self.cursor = (self.cursor + 1) % count;
    }

    pub fn selected_action(&self) -> Option<ContextAction> {
        let mut idx = 0;
        for item in &self.items {
            if let ContextMenuItem::Entry { action, .. } = item {
                if idx == self.cursor {
                    return Some(action.clone());
                }
                idx += 1;
            }
        }
        None
    }

    pub fn contains(&self, col: u16, row: u16) -> bool {
        rect_contains(self.rect, col, row)
    }

    pub fn hit_test(&self, col: u16, row: u16) -> Option<ContextAction> {
        for (rect, _, action) in &self.hitboxes {
            if rect_contains(*rect, col, row) {
                return Some(action.clone());
            }
        }
        None
    }

    pub fn update_hover(&mut self, col: u16, row: u16) -> bool {
        for (rect, entry_idx, _) in &self.hitboxes {
            if rect_contains(*rect, col, row) {
                if self.cursor != *entry_idx {
                    self.cursor = *entry_idx;
                    return true;
                }
                return false;
            }
        }
        false
    }
}

fn entry(
    label: impl Into<String>,
    shortcut: &'static str,
    action: ContextAction,
    tone: EntryTone,
) -> ContextMenuItem {
    ContextMenuItem::Entry {
        label: label.into(),
        shortcut,
        action,
        tone,
    }
}

fn build_items(target: &ContextTarget) -> (String, Vec<ContextMenuItem>) {
    match target {
        ContextTarget::ReleaseCandidate(_) => (
            " Actions ".to_string(),
            vec![
                entry(
                    "Download This Track",
                    "Enter",
                    ContextAction::ReleaseDownloadTrack,
                    EntryTone::Primary,
                ),
                entry(
                    "Download Full Album",
                    "Tab",
                    ContextAction::ReleaseDownloadAlbum,
                    EntryTone::Normal,
                ),
                entry(
                    "Check Audio Quality",
                    "V",
                    ContextAction::ReleaseCheckQuality,
                    EntryTone::Accent,
                ),
                entry(
                    "Use Fast Web Download",
                    "T",
                    ContextAction::ReleaseFastWebDownload,
                    EntryTone::Normal,
                ),
                ContextMenuItem::Divider,
                entry(
                    "Copy File Name",
                    "",
                    ContextAction::ReleaseCopyFileName,
                    EntryTone::Normal,
                ),
                entry(
                    "Copy Full File Path",
                    "",
                    ContextAction::ReleaseCopyFullPath,
                    EntryTone::Normal,
                ),
                entry(
                    "Copy Peer Username",
                    "",
                    ContextAction::ReleaseCopyPeerUsername,
                    EntryTone::Normal,
                ),
                entry(
                    "Block This Peer",
                    "",
                    ContextAction::ReleaseBlockPeer,
                    EntryTone::Danger,
                ),
                ContextMenuItem::Divider,
                entry(
                    "Change Sort Order",
                    "S",
                    ContextAction::ReleaseCycleSort,
                    EntryTone::Normal,
                ),
                entry(
                    "Filter Results",
                    "/",
                    ContextAction::ReleaseFilter,
                    EntryTone::Normal,
                ),
                entry(
                    "Edit Search",
                    "F2",
                    ContextAction::ReleaseEditSearch,
                    EntryTone::Normal,
                ),
                ContextMenuItem::Divider,
                entry(
                    "Keybinds",
                    "?",
                    ContextAction::OpenKeybinds,
                    EntryTone::Normal,
                ),
            ],
        ),
        ContextTarget::DownloadJob(idx) => (
            " Track Actions ".to_string(),
            vec![
                entry(
                    "Play Track",
                    "",
                    ContextAction::JobPlayTrack(*idx),
                    EntryTone::Primary,
                ),
                entry(
                    "Send to EQ Lab",
                    "",
                    ContextAction::JobSendToEq(*idx),
                    EntryTone::Accent,
                ),
                entry(
                    "Send to Audio Editor",
                    "",
                    ContextAction::JobSendToEditor(*idx),
                    EntryTone::Normal,
                ),
                entry(
                    "Open Job",
                    "Enter",
                    ContextAction::JobOpenReleasePicker(*idx),
                    EntryTone::Normal,
                ),
                entry(
                    "Enhance Audio Quality",
                    "E",
                    ContextAction::JobEnhanceQuality(*idx),
                    EntryTone::Normal,
                ),
                entry(
                    "Search Same Track Again",
                    "",
                    ContextAction::JobSearchSameTrackAgain(*idx),
                    EntryTone::Normal,
                ),
                ContextMenuItem::Divider,
                entry(
                    "Copy Track Name",
                    "",
                    ContextAction::JobCopyTrackTitle(*idx),
                    EntryTone::Normal,
                ),
                entry(
                    "Open Downloads Folder",
                    "",
                    ContextAction::JobOpenDownloadsFolder,
                    EntryTone::Normal,
                ),
                entry(
                    "Remove from Queue",
                    "Del",
                    ContextAction::JobRemoveFromQueue(*idx),
                    EntryTone::Danger,
                ),
                ContextMenuItem::Divider,
                entry(
                    "New Search & Download",
                    "S",
                    ContextAction::OpenSearchModal,
                    EntryTone::Normal,
                ),
                entry(
                    "Soulseek Account",
                    "A",
                    ContextAction::OpenSoulseekAccount,
                    EntryTone::Normal,
                ),
                entry(
                    "Keybinds",
                    "?",
                    ContextAction::OpenKeybinds,
                    EntryTone::Normal,
                ),
            ],
        ),
        ContextTarget::LibraryTrack(path) => (
            " Library Track ".to_string(),
            vec![
                entry(
                    "Play Track",
                    "Enter",
                    ContextAction::LibraryPlay(path.clone()),
                    EntryTone::Primary,
                ),
                entry(
                    "Send to EQ Lab",
                    "E",
                    ContextAction::LibrarySendToEq(path.clone()),
                    EntryTone::Accent,
                ),
                entry(
                    "Send to Audio Editor",
                    "C",
                    ContextAction::LibrarySendToEditor(path.clone()),
                    EntryTone::Normal,
                ),
                entry(
                    "Add to Merge Queue",
                    "+",
                    ContextAction::LibraryAddToMerge(path.clone()),
                    EntryTone::Normal,
                ),
                ContextMenuItem::Divider,
                entry(
                    "Export with Current EQ...",
                    "X",
                    ContextAction::LibraryExportTrackEq(path.clone()),
                    EntryTone::Accent,
                ),
                entry(
                    "Open Containing Folder",
                    "",
                    ContextAction::LibraryOpenFolder(path.clone()),
                    EntryTone::Normal,
                ),
                entry(
                    "Refresh Library",
                    "R",
                    ContextAction::LibraryRefresh,
                    EntryTone::Normal,
                ),
                entry(
                    "Delete from Disk",
                    "Del",
                    ContextAction::LibraryDeleteTrack(path.clone()),
                    EntryTone::Danger,
                ),
            ],
        ),
        ContextTarget::LibraryAlbum(idx) => (
            " Album Actions ".to_string(),
            vec![
                entry(
                    "Expand / Collapse Album",
                    "Enter",
                    ContextAction::LibraryToggleAlbum(*idx),
                    EntryTone::Primary,
                ),
                entry(
                    "Play Track 1",
                    "P",
                    ContextAction::LibraryPlayAlbumFirst(*idx),
                    EntryTone::Normal,
                ),
                entry(
                    "Batch Export Album w/ EQ...",
                    "X",
                    ContextAction::LibraryExportAlbumEq(*idx),
                    EntryTone::Accent,
                ),
                ContextMenuItem::Divider,
                entry(
                    "Refresh Library",
                    "R",
                    ContextAction::LibraryRefresh,
                    EntryTone::Normal,
                ),
            ],
        ),
        ContextTarget::DownloaderEqCanvas => (
            " EQ Lab ".to_string(),
            vec![
                entry(
                    "Play / Pause",
                    "Space",
                    ContextAction::DownloaderTogglePlay,
                    EntryTone::Primary,
                ),
                entry(
                    "Export EQ Version...",
                    "X",
                    ContextAction::OpenExportModal,
                    EntryTone::Accent,
                ),
                ContextMenuItem::Divider,
                entry(
                    "Toggle EQ Bypass",
                    "B",
                    ContextAction::DownloaderEqToggleBypass,
                    EntryTone::Normal,
                ),
                entry(
                    "Toggle 30Hz HPF",
                    "H",
                    ContextAction::DownloaderEqToggleHpf,
                    EntryTone::Normal,
                ),
                entry(
                    "Toggle Air Boost",
                    "A",
                    ContextAction::DownloaderEqToggleAir,
                    EntryTone::Normal,
                ),
                ContextMenuItem::Divider,
                entry(
                    "Reset EQ to Flat",
                    "R",
                    ContextAction::DownloaderEqReset,
                    EntryTone::Danger,
                ),
            ],
        ),
        ContextTarget::DownloaderPlayerCanvas => (
            " Audio Player ".to_string(),
            vec![
                entry(
                    "Play / Pause",
                    "Space",
                    ContextAction::DownloaderTogglePlay,
                    EntryTone::Primary,
                ),
                entry(
                    "Restart Track",
                    "R",
                    ContextAction::DownloaderPlayerRestart,
                    EntryTone::Normal,
                ),
                entry(
                    "Previous Track",
                    "[",
                    ContextAction::DownloaderPlayerPrevTrack,
                    EntryTone::Normal,
                ),
                entry(
                    "Next Track",
                    "]",
                    ContextAction::DownloaderPlayerNextTrack,
                    EntryTone::Normal,
                ),
                entry(
                    "Mute / Unmute",
                    "M",
                    ContextAction::DownloaderPlayerToggleMute,
                    EntryTone::Normal,
                ),
                ContextMenuItem::Divider,
                entry(
                    "Send to EQ Lab",
                    "",
                    ContextAction::DownloaderPlayerSendToEq,
                    EntryTone::Accent,
                ),
                entry(
                    "Send to Audio Editor",
                    "",
                    ContextAction::DownloaderPlayerSendToEditor,
                    EntryTone::Normal,
                ),
                entry(
                    "Export with EQ...",
                    "X",
                    ContextAction::OpenExportModal,
                    EntryTone::Primary,
                ),
            ],
        ),
        ContextTarget::EditorWaveform(frame) => (
            " Waveform ".to_string(),
            vec![
                entry(
                    "Set In-Point [A] Here",
                    "",
                    ContextAction::EditorSetInAtFrame(*frame),
                    EntryTone::Primary,
                ),
                entry(
                    "Set Out-Point [B] Here",
                    "",
                    ContextAction::EditorSetOutAtFrame(*frame),
                    EntryTone::Accent,
                ),
                ContextMenuItem::Divider,
                entry(
                    "Next Timeline Style",
                    "V",
                    ContextAction::EditorNextTimelineStyle,
                    EntryTone::Accent,
                ),
                entry(
                    "Previous Timeline Style",
                    "Shift+V",
                    ContextAction::EditorPrevTimelineStyle,
                    EntryTone::Normal,
                ),
                ContextMenuItem::Divider,
                entry(
                    "Trim (Keep A..B)",
                    "T",
                    ContextAction::EditorTrim,
                    EntryTone::Primary,
                ),
                entry(
                    "Cut Out (Delete A..B)",
                    "D",
                    ContextAction::EditorCut,
                    EntryTone::Danger,
                ),
                entry(
                    "Toggle A-B Loop Preview",
                    "L",
                    ContextAction::EditorToggleLoop,
                    EntryTone::Accent,
                ),
                entry(
                    "Bake Loop Selection",
                    "O",
                    ContextAction::EditorBakeLoop,
                    EntryTone::Normal,
                ),
                entry(
                    "Apply Fade In/Out",
                    "F",
                    ContextAction::EditorFade,
                    EntryTone::Normal,
                ),
                entry(
                    "Normalize to -1 dBFS",
                    "N",
                    ContextAction::EditorNormalize,
                    EntryTone::Normal,
                ),
                ContextMenuItem::Divider,
                entry(
                    "Bake Merge Queue",
                    "M",
                    ContextAction::EditorBakeMerge,
                    EntryTone::Normal,
                ),
                entry(
                    "Undo Last Edit",
                    "U",
                    ContextAction::EditorUndo,
                    EntryTone::Normal,
                ),
                entry(
                    "Redo Edit",
                    "Y",
                    ContextAction::EditorRedo,
                    EntryTone::Normal,
                ),
                ContextMenuItem::Divider,
                entry(
                    "Export Processed Audio...",
                    "X",
                    ContextAction::OpenExportModal,
                    EntryTone::Primary,
                ),
            ],
        ),
        ContextTarget::EditorCanvas => (
            " Audio Editor ".to_string(),
            vec![
                entry(
                    "Next Timeline Style",
                    "V",
                    ContextAction::EditorNextTimelineStyle,
                    EntryTone::Accent,
                ),
                entry(
                    "Previous Timeline Style",
                    "Shift+V",
                    ContextAction::EditorPrevTimelineStyle,
                    EntryTone::Normal,
                ),
                ContextMenuItem::Divider,
                entry(
                    "Trim (Keep A..B)",
                    "T",
                    ContextAction::EditorTrim,
                    EntryTone::Primary,
                ),
                entry(
                    "Cut Out (Delete A..B)",
                    "D",
                    ContextAction::EditorCut,
                    EntryTone::Danger,
                ),
                entry(
                    "Toggle A-B Loop Preview",
                    "L",
                    ContextAction::EditorToggleLoop,
                    EntryTone::Accent,
                ),
                entry(
                    "Bake Loop Selection",
                    "O",
                    ContextAction::EditorBakeLoop,
                    EntryTone::Normal,
                ),
                entry(
                    "Apply Fade In/Out",
                    "F",
                    ContextAction::EditorFade,
                    EntryTone::Normal,
                ),
                entry(
                    "Normalize to -1 dBFS",
                    "N",
                    ContextAction::EditorNormalize,
                    EntryTone::Normal,
                ),
                ContextMenuItem::Divider,
                entry(
                    "Bake Merge Queue",
                    "M",
                    ContextAction::EditorBakeMerge,
                    EntryTone::Normal,
                ),
                entry(
                    "Undo Last Edit",
                    "U",
                    ContextAction::EditorUndo,
                    EntryTone::Normal,
                ),
                entry(
                    "Redo Edit",
                    "Y",
                    ContextAction::EditorRedo,
                    EntryTone::Normal,
                ),
                ContextMenuItem::Divider,
                entry(
                    "Export Processed Audio...",
                    "X",
                    ContextAction::OpenExportModal,
                    EntryTone::Primary,
                ),
            ],
        ),
        ContextTarget::DownloaderCanvas => (
            " Downloads ".to_string(),
            vec![
                entry(
                    "New Search & Download",
                    "S",
                    ContextAction::OpenSearchModal,
                    EntryTone::Primary,
                ),
                entry(
                    "Soulseek Account",
                    "A",
                    ContextAction::OpenSoulseekAccount,
                    EntryTone::Accent,
                ),
                entry(
                    "Reconnect Soulseek",
                    "F5",
                    ContextAction::ReconnectSoulseek,
                    EntryTone::Normal,
                ),
                entry(
                    "Open Downloads Folder",
                    "",
                    ContextAction::OpenDownloadsFolder,
                    EntryTone::Normal,
                ),
                ContextMenuItem::Divider,
                entry(
                    "Switch Workspace",
                    "M",
                    ContextAction::SwitchWorkspace,
                    EntryTone::Normal,
                ),
                entry(
                    "Change Theme",
                    "T",
                    ContextAction::CycleTheme,
                    EntryTone::Normal,
                ),
                entry(
                    "Keybinds",
                    "?",
                    ContextAction::OpenKeybinds,
                    EntryTone::Normal,
                ),
            ],
        ),
        ContextTarget::AudioOutput => (
            " Audio Output ".to_string(),
            vec![
                entry(
                    "Advanced Audio Settings…",
                    "s",
                    ContextAction::OpenAudioSettings,
                    EntryTone::Primary,
                ),
                entry(
                    "Audio Diagnostics & Details…",
                    "d",
                    ContextAction::OpenAudioDiagnostics,
                    EntryTone::Accent,
                ),
                entry(
                    "Recover Audio",
                    ":recover",
                    ContextAction::RecoverAudio,
                    EntryTone::Normal,
                ),
                entry(
                    "Retry System Capture",
                    "",
                    ContextAction::RetryCapture,
                    EntryTone::Normal,
                ),
                entry(
                    "Re-Sync Audio",
                    "R",
                    ContextAction::ResyncAudio,
                    EntryTone::Normal,
                ),
                ContextMenuItem::Divider,
                entry(
                    "Choose / Switch Output",
                    "↑/↓",
                    ContextAction::CycleOutput,
                    EntryTone::Normal,
                ),
                entry(
                    "Auto-Pick Best",
                    "",
                    ContextAction::ToggleOutputAutoPick,
                    EntryTone::Normal,
                ),
                entry(
                    "Refresh Devices",
                    "F",
                    ContextAction::RefreshOutputs,
                    EntryTone::Normal,
                ),
                entry(
                    "System / App Only",
                    "X",
                    ContextAction::ToggleSystemEq,
                    EntryTone::Normal,
                ),
                entry(
                    "Pause / Resume",
                    "Space",
                    ContextAction::ToggleAudioPause,
                    EntryTone::Normal,
                ),
                ContextMenuItem::Divider,
                entry(
                    "Adjust Listening Estimate",
                    "H",
                    ContextAction::OpenHearingSafety,
                    EntryTone::Normal,
                ),
                entry(
                    "Layout & Scaling…",
                    ":layout",
                    ContextAction::OpenLayout,
                    EntryTone::Accent,
                ),
                entry(
                    "Lower volume",
                    "",
                    ContextAction::LowerVolumeToSafe,
                    EntryTone::Normal,
                ),
                entry(
                    "Estimate / Digital",
                    "",
                    ContextAction::ToggleHearingDigitalView,
                    EntryTone::Normal,
                ),
            ],
        ),
        ContextTarget::HearingSafetyPanel => (
            " Listening Estimate ".to_string(),
            vec![
                entry(
                    "Layout & Scaling…",
                    ":layout",
                    ContextAction::OpenLayout,
                    EntryTone::Accent,
                ),
                entry(
                    "Adjust Level Estimate & Gear Power...",
                    "H",
                    ContextAction::OpenHearingSafety,
                    EntryTone::Primary,
                ),
                entry(
                    "Lower volume",
                    "L",
                    ContextAction::LowerVolumeToSafe,
                    EntryTone::Accent,
                ),
                ContextMenuItem::Divider,
                entry(
                    "Toggle Level Estimate / Digital dB View",
                    "V",
                    ContextAction::ToggleHearingDigitalView,
                    EntryTone::Normal,
                ),
            ],
        ),
        ContextTarget::VisualsTile(idx) => (
            format!(" Tile {} ", idx + 1),
            vec![
                entry(
                    &format!("Pick Visual for Tile {}...", idx + 1),
                    "P",
                    ContextAction::VisualsOpenPicker(*idx),
                    EntryTone::Primary,
                ),
                entry(
                    "Next Visual",
                    "V",
                    ContextAction::VisualsNextMode(*idx),
                    EntryTone::Normal,
                ),
                entry(
                    "Previous Visual",
                    "B",
                    ContextAction::VisualsPrevMode(*idx),
                    EntryTone::Normal,
                ),
                ContextMenuItem::Divider,
                entry(
                    "Switch Layout & Showcase...",
                    "L",
                    ContextAction::VisualsOpenLayoutPicker,
                    EntryTone::Accent,
                ),
                entry(
                    "Next Layout",
                    "",
                    ContextAction::VisualsCycleLayout,
                    EntryTone::Normal,
                ),
                entry(
                    "Maximize / Restore Tile",
                    "Z",
                    ContextAction::VisualsToggleZoom(*idx),
                    EntryTone::Normal,
                ),
                entry(
                    "Reset to Default Showcase",
                    "R",
                    ContextAction::VisualsResetDefaults,
                    EntryTone::Normal,
                ),
                ContextMenuItem::Divider,
                entry(
                    "View Keyboard Shortcuts",
                    "?",
                    ContextAction::OpenKeybinds,
                    EntryTone::Normal,
                ),
            ],
        ),
        ContextTarget::SystemEqCanvas => (
            " Sound & EQ ".to_string(),
            vec![
                entry(
                    "Toggle System Sound Engine",
                    "X",
                    ContextAction::ToggleSystemEq,
                    EntryTone::Primary,
                ),
                entry(
                    "Switch DAC Sound",
                    "Ctrl+D",
                    ContextAction::SwitchDac,
                    EntryTone::Accent,
                ),
                entry(
                    "Toggle Game Mode",
                    "Shift+G",
                    ContextAction::ToggleGameMode,
                    EntryTone::Normal,
                ),
                entry(
                    "Toggle Test Sound",
                    "",
                    ContextAction::ToggleTestSound,
                    EntryTone::Normal,
                ),
                ContextMenuItem::Divider,
                entry(
                    "Save EQ Preset",
                    "Shift+S",
                    ContextAction::SavePreset,
                    EntryTone::Normal,
                ),
                entry(
                    "Reset EQ to Flat",
                    "Shift+R",
                    ContextAction::ResetEq,
                    EntryTone::Danger,
                ),
                ContextMenuItem::Divider,
                entry(
                    "Switch Workspace",
                    "M",
                    ContextAction::SwitchWorkspace,
                    EntryTone::Normal,
                ),
                entry(
                    "Change Theme",
                    "T",
                    ContextAction::CycleTheme,
                    EntryTone::Normal,
                ),
                entry(
                    "Keybinds",
                    "?",
                    ContextAction::OpenKeybinds,
                    EntryTone::Normal,
                ),
            ],
        ),
        ContextTarget::StreamingTrack(idx) => (
            " Stream Actions ".to_string(),
            vec![
                entry(
                    "Play Now",
                    "Enter",
                    ContextAction::StreamingPlayTrack(*idx),
                    EntryTone::Primary,
                ),
                entry(
                    "Play / Pause",
                    "Space",
                    ContextAction::StreamingTogglePause,
                    EntryTone::Normal,
                ),
                entry(
                    "Next Track",
                    "N",
                    ContextAction::StreamingNextTrack,
                    EntryTone::Normal,
                ),
                entry(
                    "Previous Track",
                    "P",
                    ContextAction::StreamingPrevTrack,
                    EntryTone::Normal,
                ),
                ContextMenuItem::Divider,
                entry(
                    "Toggle Shuffle",
                    "Z",
                    ContextAction::StreamingToggleShuffle,
                    EntryTone::Normal,
                ),
                entry(
                    "Toggle Loop",
                    "R",
                    ContextAction::StreamingToggleLoop,
                    EntryTone::Normal,
                ),
                entry(
                    "Connected Accounts",
                    "L",
                    ContextAction::StreamingOpenAccounts,
                    EntryTone::Normal,
                ),
                entry(
                    "Remove Track",
                    "D",
                    ContextAction::StreamingRemoveTrack(*idx),
                    EntryTone::Danger,
                ),
                ContextMenuItem::Divider,
                entry(
                    "Keybinds",
                    "?",
                    ContextAction::OpenKeybinds,
                    EntryTone::Normal,
                ),
            ],
        ),
        ContextTarget::StreamingCanvas => (
            " Streaming ".to_string(),
            vec![
                entry(
                    "Play / Pause",
                    "Space",
                    ContextAction::StreamingTogglePause,
                    EntryTone::Primary,
                ),
                entry(
                    "Connected Accounts",
                    "L",
                    ContextAction::StreamingOpenAccounts,
                    EntryTone::Accent,
                ),
                ContextMenuItem::Divider,
                entry(
                    "Switch Workspace",
                    "M",
                    ContextAction::SwitchWorkspace,
                    EntryTone::Normal,
                ),
                entry(
                    "Change Theme",
                    "T",
                    ContextAction::CycleTheme,
                    EntryTone::Normal,
                ),
                entry(
                    "Keybinds",
                    "?",
                    ContextAction::OpenKeybinds,
                    EntryTone::Normal,
                ),
            ],
        ),
        ContextTarget::GlobalCanvas => (
            " Quick Actions ".to_string(),
            vec![
                entry(
                    "New Search & Download",
                    "S",
                    ContextAction::OpenSearchModal,
                    EntryTone::Primary,
                ),
                entry(
                    "Switch Workspace",
                    "M",
                    ContextAction::SwitchWorkspace,
                    EntryTone::Normal,
                ),
                entry(
                    "Change Theme",
                    "T",
                    ContextAction::CycleTheme,
                    EntryTone::Normal,
                ),
                entry(
                    "Settings…",
                    "\\",
                    ContextAction::OpenSettings,
                    EntryTone::Accent,
                ),
                entry(
                    "Keybinds",
                    "?",
                    ContextAction::OpenKeybinds,
                    EntryTone::Accent,
                ),
            ],
        ),
    }
}

pub fn render_context_menu(
    f: &mut Frame,
    area: Rect,
    menu: &mut ContextMenuState,
    theme: &ThemePalette,
) {
    menu.hitboxes.clear();

    // Compute natural menu width from longest label + shortcut + padding
    let max_content_w = menu
        .items
        .iter()
        .map(|item| match item {
            ContextMenuItem::Entry {
                label, shortcut, ..
            } => {
                let sc_w = if shortcut.is_empty() {
                    0
                } else {
                    shortcut.chars().count() + 3
                };
                label.chars().count() + sc_w + 4
            }
            ContextMenuItem::Divider => 12,
        })
        .max()
        .unwrap_or(24)
        .max(menu.title.chars().count() + 4);

    let menu_w = (max_content_w as u16 + 2)
        .min(area.width.saturating_sub(2))
        .max(20.min(area.width));
    let menu_h = (menu.items.len() as u16 + 2)
        .min(area.height.saturating_sub(2))
        .max(4.min(area.height));

    // Clamp cleanly inside viewport so right-clicking near bottom-right never clips
    let max_x = area.x + area.width.saturating_sub(menu_w);
    let max_y = area.y + area.height.saturating_sub(menu_h);
    let x = menu.anchor_x.clamp(area.x, max_x);
    let y = menu.anchor_y.clamp(area.y, max_y);
    let rect = Rect::new(x, y, menu_w, menu_h);
    menu.rect = rect;

    f.render_widget(Clear, rect);

    let block = Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(Style::default().fg(theme.secondary))
        .title(Span::styled(
            menu.title.as_str(),
            Style::default()
                .fg(theme.accent)
                .add_modifier(Modifier::BOLD),
        ));

    let inner = block.inner(rect);
    f.render_widget(block, rect);

    let mut lines: Vec<Line> = Vec::with_capacity(inner.height as usize);
    // The cursor counts actions, while the viewport also includes divider rows.
    let selected_row = menu
        .items
        .iter()
        .enumerate()
        .filter(|(_, item)| matches!(item, ContextMenuItem::Entry { .. }))
        .nth(menu.cursor)
        .map_or(0, |(row, _)| row);
    // Keep hovered actions under the pointer. Scroll only when the selection
    // leaves the viewport, and reveal earlier rows when the window grows.
    let visible = inner.height as usize;
    let first = menu
        .first_row
        .min(selected_row)
        .max((selected_row + 1).saturating_sub(visible))
        .min(menu.items.len().saturating_sub(visible));
    menu.first_row = first;
    let mut entry_idx = menu.items[..first]
        .iter()
        .filter(|item| matches!(item, ContextMenuItem::Entry { .. }))
        .count();
    for (row_offset, item) in menu.items.iter().skip(first).enumerate() {
        if row_offset >= inner.height as usize {
            break;
        }
        let row_y = inner.y + row_offset as u16;
        let row_rect = Rect::new(inner.x, row_y, inner.width, 1);

        match item {
            ContextMenuItem::Divider => {
                let rule = "─".repeat(inner.width.saturating_sub(2) as usize);
                lines.push(Line::from(Span::styled(
                    format!(" {}", rule),
                    Style::default().fg(theme.text_dim),
                )));
            }
            ContextMenuItem::Entry {
                label,
                shortcut,
                action,
                tone,
            } => {
                let is_selected = entry_idx == menu.cursor;
                menu.hitboxes.push((row_rect, entry_idx, action.clone()));
                entry_idx += 1;

                let inner_w = inner.width as usize;
                let sc_len = shortcut.chars().count();
                let prefix = if is_selected { "▸ " } else { "  " };
                let avail_label_w = inner_w.saturating_sub(
                    prefix.chars().count() + sc_len + if sc_len > 0 { 2 } else { 1 },
                );

                let trimmed_label: String = if label.chars().count() > avail_label_w {
                    label
                        .chars()
                        .take(avail_label_w.saturating_sub(1))
                        .chain(std::iter::once('…'))
                        .collect()
                } else {
                    label.clone()
                };

                let used = prefix.chars().count() + trimmed_label.chars().count() + sc_len + 1;
                let gap = inner_w.saturating_sub(used);

                let (fg, mod_flags) = if is_selected {
                    let sel_fg = match tone {
                        EntryTone::Danger => theme.error,
                        EntryTone::Primary => theme.success,
                        EntryTone::Accent => theme.accent,
                        EntryTone::Normal => theme.accent,
                    };
                    (sel_fg, Modifier::BOLD)
                } else {
                    let item_fg = match tone {
                        EntryTone::Danger => theme.error,
                        EntryTone::Primary => theme.success,
                        EntryTone::Accent => theme.secondary,
                        EntryTone::Normal => theme.text,
                    };
                    (item_fg, Modifier::empty())
                };

                let sc_fg = if is_selected { fg } else { theme.text_dim };

                lines.push(Line::from(vec![
                    Span::styled(
                        format!("{}{}", prefix, trimmed_label),
                        Style::default().fg(fg).add_modifier(mod_flags),
                    ),
                    Span::raw(" ".repeat(gap)),
                    Span::styled(
                        format!("{} ", shortcut),
                        Style::default().fg(sc_fg).add_modifier(if is_selected {
                            Modifier::BOLD
                        } else {
                            Modifier::empty()
                        }),
                    ),
                ]));
            }
        }
    }

    f.render_widget(Paragraph::new(lines), inner);
}

/// Copies UTF-8 text to the system clipboard using native OS CLI tools.
pub fn copy_to_clipboard(text: &str) -> Result<(), String> {
    if text.is_empty() {
        return Err("Nothing to copy".to_string());
    }

    #[cfg(target_os = "macos")]
    let candidates: &[(&str, &[&str])] = &[("pbcopy", &[])];

    #[cfg(target_os = "windows")]
    let candidates: &[(&str, &[&str])] = &[("clip", &[])];

    #[cfg(all(not(target_os = "macos"), not(target_os = "windows")))]
    let candidates: &[(&str, &[&str])] = &[
        ("wl-copy", &[]),
        ("xclip", &["-selection", "clipboard"]),
        ("xsel", &["--clipboard", "--input"]),
    ];

    for (bin, args) in candidates {
        if let Ok(mut child) = Command::new(bin)
            .args(*args)
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
        {
            if let Some(mut stdin) = child.stdin.take() {
                use std::io::Write;
                let _ = stdin.write_all(text.as_bytes());
            }
            if let Ok(status) = child.wait() {
                if status.success() {
                    return Ok(());
                }
            }
        }
    }

    Err("Clipboard tool not found (install wl-copy or xclip)".to_string())
}

/// Opens a folder cleanly in the OS file manager without blocking the TUI.
pub fn open_folder_in_file_manager(path: &Path) -> Result<(), String> {
    if !path.exists() {
        let _ = std::fs::create_dir_all(path);
    }

    #[cfg(target_os = "macos")]
    let (bin, args) = ("open", vec![path.to_string_lossy().to_string()]);

    #[cfg(target_os = "windows")]
    let (bin, args) = ("explorer", vec![path.to_string_lossy().to_string()]);

    #[cfg(all(not(target_os = "macos"), not(target_os = "windows")))]
    let (bin, args) = ("xdg-open", vec![path.to_string_lossy().to_string()]);

    Command::new(bin)
        .args(&args)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map(|_| ())
        .map_err(|e| format!("Could not open folder: {}", e))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::theme::ThemeKind;
    use ratatui::{backend::TestBackend, Terminal};

    #[test]
    fn test_context_menu_clamps_inside_viewport_at_bottom_right() {
        let theme = ThemePalette::for_kind(ThemeKind::CyberpunkNeon);
        let backend = TestBackend::new(100, 30);
        let mut terminal = Terminal::new(backend).unwrap();

        let mut menu = ContextMenuState::open(ContextTarget::ReleaseCandidate(0), 99, 29);

        terminal
            .draw(|f| {
                render_context_menu(f, f.area(), &mut menu, &theme);
            })
            .unwrap();

        assert!(menu.rect.x + menu.rect.width <= 100);
        assert!(menu.rect.y + menu.rect.height <= 30);
        assert!(!menu.hitboxes.is_empty());
        assert_eq!(
            menu.selected_action(),
            Some(ContextAction::ReleaseDownloadTrack)
        );
    }

    #[test]
    fn layout_scrolled_menu_keeps_hovered_action_under_pointer() {
        let theme = ThemePalette::for_kind(ThemeKind::TokyoNight);
        let mut terminal = Terminal::new(TestBackend::new(60, 9)).unwrap();
        let mut menu = ContextMenuState::open(ContextTarget::AudioOutput, 0, 0);
        menu.move_up();
        terminal
            .draw(|f| render_context_menu(f, f.area(), &mut menu, &theme))
            .unwrap();
        assert!(menu.first_row > 0);
        let (rect, _, action) = menu.hitboxes[0].clone();
        assert!(menu.update_hover(rect.x, rect.y));
        terminal
            .draw(|f| render_context_menu(f, f.area(), &mut menu, &theme))
            .unwrap();
        assert_eq!(menu.hit_test(rect.x, rect.y), Some(action));
        menu.move_down();
        assert!(menu.selected_action().is_some());
    }

    #[test]
    fn test_context_menu_keyboard_navigation_and_hover() {
        let theme = ThemePalette::for_kind(ThemeKind::TokyoNight);
        let backend = TestBackend::new(120, 40);
        let mut terminal = Terminal::new(backend).unwrap();

        let mut menu = ContextMenuState::open(ContextTarget::DownloadJob(2), 10, 5);
        terminal
            .draw(|f| {
                render_context_menu(f, f.area(), &mut menu, &theme);
            })
            .unwrap();

        assert_eq!(menu.selected_action(), Some(ContextAction::JobPlayTrack(2)));
        menu.move_down();
        assert_eq!(menu.selected_action(), Some(ContextAction::JobSendToEq(2)));
        menu.move_up();
        assert_eq!(menu.selected_action(), Some(ContextAction::JobPlayTrack(2)));

        // Hover over the third hitbox
        let (third_rect, third_idx, third_action) = menu.hitboxes[2].clone();
        assert!(menu.update_hover(third_rect.x + 1, third_rect.y));
        assert_eq!(menu.cursor, third_idx);
        assert_eq!(
            menu.hit_test(third_rect.x + 1, third_rect.y),
            Some(third_action)
        );
    }

    #[test]
    fn test_streaming_context_menus_exclude_search_music() {
        let theme = ThemePalette::for_kind(ThemeKind::TokyoNight);

        for (target, expected_first) in [
            (
                ContextTarget::StreamingTrack(0),
                ContextAction::StreamingPlayTrack(0),
            ),
            (
                ContextTarget::StreamingCanvas,
                ContextAction::StreamingTogglePause,
            ),
        ] {
            let mut menu = ContextMenuState::open(target.clone(), 12, 6);
            assert_eq!(menu.selected_action(), Some(expected_first));

            for item in &menu.items {
                if let ContextMenuItem::Entry { label, .. } = item {
                    assert!(
                        !label.eq_ignore_ascii_case("Search Music"),
                        "Unexpected 'Search Music' item in {:?} context menu",
                        target
                    );
                }
            }

            let mut terminal = Terminal::new(TestBackend::new(100, 30)).unwrap();
            terminal
                .draw(|f| {
                    render_context_menu(f, f.area(), &mut menu, &theme);
                })
                .unwrap();

            let buf = terminal.backend().buffer();
            let rendered: String = (0..buf.area.height)
                .map(|y| {
                    (0..buf.area.width)
                        .map(|x| buf[(x, y)].symbol())
                        .collect::<String>()
                })
                .collect::<Vec<_>>()
                .join("\n");
            assert!(
                !rendered.contains("Search Music"),
                "Rendered {:?} menu must not contain 'Search Music':\n{}",
                target,
                rendered
            );
        }

        // Canvas menus include Settings… (`\`)
        for canvas in [ContextTarget::StreamingCanvas, ContextTarget::GlobalCanvas] {
            let menu = ContextMenuState::open(canvas.clone(), 12, 6);
            assert!(
                menu.items.iter().any(|item| matches!(
                    item,
                    ContextMenuItem::Entry {
                        action: ContextAction::OpenSettings,
                        ..
                    }
                )),
                "{:?} context menu must expose Settings…",
                canvas
            );
        }
    }
}
