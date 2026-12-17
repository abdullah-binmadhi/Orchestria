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
    SystemEqCanvas,
    ArchiverTrack(usize),
    ArchiverCanvas,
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
    JobOpenReleasePicker(usize),
    JobEnhanceQuality(usize),
    JobSearchSameTrackAgain(usize),
    JobCopyTrackTitle(usize),
    JobOpenDownloadsFolder,
    JobRemoveFromQueue(usize),

    // Downloader Canvas
    OpenSearchModal,
    OpenSoulseekAccount,
    ReconnectSoulseek,
    OpenDownloadsFolder,

    // System EQ & Sound
    ToggleSystemEq,
    SwitchDac,
    ToggleGameMode,
    ToggleTestSound,
    SavePreset,
    ResetEq,

    // Playlists / Archiver
    ArchiverPreviewTrack(usize),
    ArchiverToggleSelect(usize),
    ArchiverSelectAll,
    ArchiverDownloadSelected,
    ArchiverPastePlaylistLink,
    ArchiverOpenSaveFolder,
    ArchiverRemoveTrack(usize),

    // Streaming Hub
    StreamingPlayTrack(usize),
    StreamingTogglePause,
    StreamingNextTrack,
    StreamingPrevTrack,
    StreamingToggleShuffle,
    StreamingToggleLoop,
    StreamingOpenSearch,
    StreamingOpenAccounts,
    StreamingRemoveTrack(usize),

    // Global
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
    pub rect: Rect,
    /// `(row_rect, entry_index, action)` populated on render.
    pub hitboxes: Vec<(Rect, usize, ContextAction)>,
}

impl ContextMenuState {
    pub fn open(target: ContextTarget, anchor_x: u16, anchor_y: u16) -> Self {
        let (title, items) = build_items(&target);
        Self {
            title,
            target,
            anchor_x,
            anchor_y,
            items,
            cursor: 0,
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
                    "Enter",
                    ContextAction::JobPlayTrack(*idx),
                    EntryTone::Primary,
                ),
                entry(
                    "Pick Another Source",
                    "",
                    ContextAction::JobOpenReleasePicker(*idx),
                    EntryTone::Accent,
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
        ContextTarget::ArchiverTrack(idx) => (
            " Playlist Track ".to_string(),
            vec![
                entry(
                    "Preview Track",
                    "P",
                    ContextAction::ArchiverPreviewTrack(*idx),
                    EntryTone::Primary,
                ),
                entry(
                    "Select / Unselect Track",
                    "Space",
                    ContextAction::ArchiverToggleSelect(*idx),
                    EntryTone::Normal,
                ),
                entry(
                    "Select / Unselect All",
                    "A",
                    ContextAction::ArchiverSelectAll,
                    EntryTone::Normal,
                ),
                entry(
                    "Download All Selected",
                    "B",
                    ContextAction::ArchiverDownloadSelected,
                    EntryTone::Accent,
                ),
                ContextMenuItem::Divider,
                entry(
                    "Paste Playlist Link",
                    "U",
                    ContextAction::ArchiverPastePlaylistLink,
                    EntryTone::Normal,
                ),
                entry(
                    "Open Save Folder",
                    "",
                    ContextAction::ArchiverOpenSaveFolder,
                    EntryTone::Normal,
                ),
                entry(
                    "Remove Track",
                    "D",
                    ContextAction::ArchiverRemoveTrack(*idx),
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
        ContextTarget::ArchiverCanvas => (
            " Playlists ".to_string(),
            vec![
                entry(
                    "Paste Playlist Link",
                    "U",
                    ContextAction::ArchiverPastePlaylistLink,
                    EntryTone::Primary,
                ),
                entry(
                    "Download All Selected",
                    "B",
                    ContextAction::ArchiverDownloadSelected,
                    EntryTone::Accent,
                ),
                entry(
                    "Select / Unselect All",
                    "A",
                    ContextAction::ArchiverSelectAll,
                    EntryTone::Normal,
                ),
                entry(
                    "Open Save Folder",
                    "",
                    ContextAction::ArchiverOpenSaveFolder,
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
                    "Search Music",
                    "S",
                    ContextAction::StreamingOpenSearch,
                    EntryTone::Accent,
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
                    "Search Music",
                    "S",
                    ContextAction::StreamingOpenSearch,
                    EntryTone::Primary,
                ),
                entry(
                    "Play / Pause",
                    "Space",
                    ContextAction::StreamingTogglePause,
                    EntryTone::Normal,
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
    let mut entry_idx: usize = 0;

    for (row_offset, item) in menu.items.iter().enumerate() {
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
                let avail_label_w = inner_w
                    .saturating_sub(prefix.chars().count() + sc_len + if sc_len > 0 { 2 } else { 1 });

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
                    (sel_fg, Modifier::BOLD | Modifier::UNDERLINED)
                } else {
                    let item_fg = match tone {
                        EntryTone::Danger => theme.error,
                        EntryTone::Primary => theme.success,
                        EntryTone::Accent => theme.secondary,
                        EntryTone::Normal => theme.text,
                    };
                    (item_fg, Modifier::empty())
                };

                let sc_fg = if is_selected {
                    fg
                } else {
                    theme.text_dim
                };

                lines.push(Line::from(vec![
                    Span::styled(
                        format!("{}{}", prefix, trimmed_label),
                        Style::default().fg(fg).add_modifier(mod_flags),
                    ),
                    Span::raw(" ".repeat(gap)),
                    Span::styled(
                        format!("{} ", shortcut),
                        Style::default().fg(sc_fg).add_modifier(if is_selected { Modifier::BOLD } else { Modifier::empty() }),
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
        assert_eq!(
            menu.selected_action(),
            Some(ContextAction::JobOpenReleasePicker(2))
        );
        menu.move_up();
        assert_eq!(menu.selected_action(), Some(ContextAction::JobPlayTrack(2)));

        // Hover over the third hitbox
        let (third_rect, third_idx, third_action) = menu.hitboxes[2].clone();
        assert!(menu.update_hover(third_rect.x + 1, third_rect.y));
        assert_eq!(menu.cursor, third_idx);
        assert_eq!(menu.hit_test(third_rect.x + 1, third_rect.y), Some(third_action));
    }
}
