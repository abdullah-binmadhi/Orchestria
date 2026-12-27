//! Dedicated 2-Pane Saved Playlists Library Popup for Streaming Hub.
//!
//! Strictly separates explicitly saved playlists (`LinkBankStore`) from the
//! `[ + Import Playlist ]` preview/play modal. Supports multi-select checkboxes,
//! `/` filtering, live background track preview, play/queue, refresh, remove,
//! and an empty state shortcut back to Import Playlist.
//!
//! Transparent terminal aesthetic: every cell uses `Color::Reset` bg, zero underlines.

use std::collections::{HashMap, HashSet};
use std::sync::mpsc::{channel, Receiver, Sender};

use crossterm::event::{KeyCode, MouseButton, MouseEventKind};
use ratatui::layout::{Alignment, Constraint, Direction, Layout, Rect};
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, BorderType, Borders, Clear, List, ListItem, ListState, Paragraph};

use crate::harvest::library_sync::{
    DiscoveredCollection, DiscoveredTrackItem, LibrarySyncEngine, TrackSortMode,
};
use crate::harvest::link_bank::LinkBankStore;
use crate::harvest::StreamingService;
use crate::ui::account_modal::PendingPlaylistAction;
use crate::ui::keybinds_modal::rect_contains;
use crate::ui::streaming_hub::{pad_display_str, truncate_display_str};
use crate::ui::theme::ThemePalette;

#[derive(Debug, Clone, PartialEq)]
pub enum SavedPlaylistsAction {
    PlayTracksNow(Vec<DiscoveredTrackItem>, bool, TrackSortMode),
    AddTracksToQueue(Vec<DiscoveredTrackItem>, bool, TrackSortMode),
    OpenImportPlaylist,
    SavedListChanged,
    Close,
}

#[derive(Debug, Clone, Default)]
pub struct SavedPlaylistsHitboxes {
    pub modal_rect: Rect,
    pub btn_close: Rect,
    pub filter_bar: Rect,
    pub btn_all: Rect,
    pub btn_none: Rect,
    pub btn_refresh: Rect,
    pub btn_remove: Rect,
    pub playlist_list_area: Rect,
    pub playlist_checkbox_rects: Vec<(Rect, usize)>,
    pub playlist_rows: Vec<(Rect, usize)>,
    pub track_list_area: Rect,
    pub track_rows: Vec<(Rect, usize)>,
    pub btn_tracks_all: Rect,
    pub btn_tracks_clear: Rect,
    pub btn_sort: Rect,
    pub btn_play_selected: Rect,
    pub btn_add_queue: Rect,
    pub btn_import_new: Rect,
    pub btn_empty_import: Rect,
}

pub struct SavedPlaylistsModal {
    pub is_open: bool,
    pub collections: Vec<DiscoveredCollection>,
    pub filter_query: String,
    pub is_filtering: bool,
    pub focused_pane: usize, // 0 = playlists left, 1 = tracks right
    pub selected_collection_idx: usize,
    pub collection_list_state: ListState,
    pub tracks_cache: HashMap<String, Vec<DiscoveredTrackItem>>,
    pub current_tracks: Vec<DiscoveredTrackItem>,
    pub selected_track_idx: usize,
    pub track_list_state: ListState,
    pub active_fetches: HashSet<String>,
    pub track_loader_tx: Sender<(String, Vec<DiscoveredTrackItem>)>,
    pub track_loader_rx: Receiver<(String, Vec<DiscoveredTrackItem>)>,
    pub pending_action: Option<PendingPlaylistAction>,
    pub pending_wait_ids: HashSet<String>,
    pub deduplicate: bool,
    pub sort_mode: TrackSortMode,
    pub youtube_browser: String,
    pub status_message: String,
    pub hitboxes: SavedPlaylistsHitboxes,
}

impl Default for SavedPlaylistsModal {
    fn default() -> Self {
        Self::new()
    }
}

impl SavedPlaylistsModal {
    pub fn new() -> Self {
        let (tx, rx) = channel();
        Self {
            is_open: false,
            collections: Vec::new(),
            filter_query: String::new(),
            is_filtering: false,
            focused_pane: 0,
            selected_collection_idx: 0,
            collection_list_state: ListState::default(),
            tracks_cache: HashMap::new(),
            current_tracks: Vec::new(),
            selected_track_idx: 0,
            track_list_state: ListState::default(),
            active_fetches: HashSet::new(),
            track_loader_tx: tx,
            track_loader_rx: rx,
            pending_action: None,
            pending_wait_ids: HashSet::new(),
            deduplicate: true,
            sort_mode: TrackSortMode::ArtistAZ,
            youtube_browser: "chrome".to_string(),
            status_message: "Select saved playlists to preview, mix, or play.".to_string(),
            hitboxes: SavedPlaylistsHitboxes::default(),
        }
    }

    pub fn open(&mut self) {
        self.reload_from_store();
        self.is_open = true;
        self.is_filtering = false;
        self.focused_pane = 0;
        if !self.collections.is_empty() {
            self.selected_collection_idx =
                self.selected_collection_idx.min(self.collections.len() - 1);
            self.collection_list_state
                .select(Some(self.selected_collection_idx));
            self.load_tracks_for_selected();
        }
    }

    pub fn close(&mut self) {
        self.is_open = false;
        self.is_filtering = false;
        self.pending_action = None;
        self.pending_wait_ids.clear();
    }

    pub fn reload_from_store(&mut self) {
        let store = LinkBankStore::load();
        let prev_selected: HashMap<String, bool> = self
            .collections
            .iter()
            .map(|c| (c.url.to_lowercase(), c.is_selected))
            .collect();
        self.collections = store
            .active_entries()
            .into_iter()
            .map(|e| {
                let prefix = match e.service {
                    StreamingService::Spotify => "saved_sp",
                    StreamingService::AppleMusic => "saved_apple",
                    StreamingService::YouTubeMusic => "saved_yt",
                    StreamingService::LocalM3u => "saved_m3u",
                    StreamingService::Unknown => "saved_other",
                };
                let is_selected = prev_selected
                    .get(&e.url.to_lowercase())
                    .copied()
                    .unwrap_or(true);
                DiscoveredCollection {
                    id: format!("{}_{}", prefix, e.id),
                    title: e.title.clone(),
                    service: e.service,
                    track_count: e.track_count,
                    url: e.url.clone(),
                    is_selected,
                }
            })
            .collect();
        if self.collections.is_empty() {
            self.selected_collection_idx = 0;
            self.collection_list_state.select(None);
            self.current_tracks.clear();
        } else if self.selected_collection_idx >= self.collections.len() {
            self.selected_collection_idx = self.collections.len() - 1;
            self.collection_list_state
                .select(Some(self.selected_collection_idx));
        }
    }

    fn filtered_indices(&self) -> Vec<usize> {
        let q = self.filter_query.trim().to_lowercase();
        self.collections
            .iter()
            .enumerate()
            .filter(|(_, c)| {
                q.is_empty()
                    || c.title.to_lowercase().contains(&q)
                    || c.service.label().to_lowercase().contains(&q)
            })
            .map(|(i, _)| i)
            .collect()
    }

    pub fn load_tracks_for_selected(&mut self) {
        let Some(col) = self.collections.get(self.selected_collection_idx).cloned() else {
            self.current_tracks.clear();
            return;
        };
        if let Some(cached) = self.tracks_cache.get(&col.id) {
            self.current_tracks = cached.clone();
            LibrarySyncEngine::sort_track_items(&mut self.current_tracks, self.sort_mode);
            self.selected_track_idx = 0;
            self.track_list_state
                .select(if self.current_tracks.is_empty() {
                    None
                } else {
                    Some(0)
                });
            return;
        }
        self.current_tracks.clear();
        if self.active_fetches.contains(&col.id) {
            return;
        }
        self.active_fetches.insert(col.id.clone());
        let tx = self.track_loader_tx.clone();
        let browser = self.youtube_browser.clone();
        let col_id = col.id.clone();
        std::thread::spawn(move || {
            let items = LibrarySyncEngine::fetch_track_items_for_collection(&col, &browser);
            let _ = tx.send((col_id, items));
        });
    }

    pub fn select_collection(&mut self, idx: usize) {
        if idx >= self.collections.len() {
            return;
        }
        if let Some(prev) = self.collections.get(self.selected_collection_idx) {
            if !self.current_tracks.is_empty() {
                self.tracks_cache
                    .insert(prev.id.clone(), self.current_tracks.clone());
            }
        }
        self.selected_collection_idx = idx;
        self.collection_list_state.select(Some(idx));
        self.focused_pane = 0;
        self.load_tracks_for_selected();
    }

    pub fn toggle_collection_checked(&mut self, idx: usize) {
        if let Some(col) = self.collections.get_mut(idx) {
            col.is_selected = !col.is_selected;
            let (cnt, songs) = self.checked_summary();
            self.status_message = format!("{} playlist(s) checked ({} songs).", cnt, songs);
        }
    }

    pub fn set_all_collections_checked(&mut self, checked: bool) {
        for col in &mut self.collections {
            col.is_selected = checked;
        }
        let (cnt, songs) = self.checked_summary();
        self.status_message = if checked {
            format!("Selected all {} saved playlists ({} songs).", cnt, songs)
        } else {
            "Cleared playlist selection.".to_string()
        };
    }

    pub fn checked_summary(&self) -> (usize, usize) {
        let mut count = 0usize;
        let mut songs = 0usize;
        for (idx, col) in self.collections.iter().enumerate() {
            if !col.is_selected {
                continue;
            }
            count += 1;
            if idx == self.selected_collection_idx && !self.current_tracks.is_empty() {
                songs += self.current_tracks.iter().filter(|t| t.is_selected).count();
            } else if let Some(cached) = self.tracks_cache.get(&col.id) {
                songs += cached.iter().filter(|t| t.is_selected).count();
            } else {
                songs += col.track_count;
            }
        }
        (count, songs)
    }

    pub fn refresh_selected_playlist(&mut self) {
        let Some(col) = self.collections.get(self.selected_collection_idx) else {
            return;
        };
        let id = col.id.clone();
        let title = col.title.clone();
        self.tracks_cache.remove(&id);
        self.active_fetches.remove(&id);
        self.load_tracks_for_selected();
        self.status_message = format!("Refreshing tracks for '{}'...", title);
    }

    pub fn remove_selected_playlist(&mut self) -> bool {
        if self.collections.is_empty() || self.selected_collection_idx >= self.collections.len() {
            return false;
        }
        let removed = self.collections.remove(self.selected_collection_idx);
        self.tracks_cache.remove(&removed.id);
        self.active_fetches.remove(&removed.id);

        let mut store = LinkBankStore::load();
        if let Some(pos) = store
            .entries
            .iter()
            .position(|e| e.url.trim().eq_ignore_ascii_case(removed.url.trim()))
        {
            store.remove_at(pos);
        }

        if self.collections.is_empty() {
            self.selected_collection_idx = 0;
            self.collection_list_state.select(None);
            self.current_tracks.clear();
        } else {
            self.selected_collection_idx =
                self.selected_collection_idx.min(self.collections.len() - 1);
            self.collection_list_state
                .select(Some(self.selected_collection_idx));
            self.load_tracks_for_selected();
        }
        self.status_message = format!("Removed '{}' from Saved Playlists.", removed.title);
        true
    }

    fn collect_selected_tracks(&mut self) -> Vec<DiscoveredTrackItem> {
        if let Some(col) = self.collections.get(self.selected_collection_idx) {
            if !self.current_tracks.is_empty() {
                self.tracks_cache
                    .insert(col.id.clone(), self.current_tracks.clone());
            }
        }
        let checked: Vec<DiscoveredCollection> = self
            .collections
            .iter()
            .filter(|c| c.is_selected)
            .cloned()
            .collect();
        let mut out = Vec::new();
        if !checked.is_empty() {
            for c in &checked {
                if let Some(cached) = self.tracks_cache.get(&c.id) {
                    out.extend(cached.iter().filter(|t| t.is_selected).cloned());
                }
            }
        } else {
            out.extend(
                self.current_tracks
                    .iter()
                    .filter(|t| t.is_selected)
                    .cloned(),
            );
        }
        out
    }

    fn enqueue_missing_checked(&mut self) -> Vec<String> {
        let mut waiting = Vec::new();
        let missing: Vec<DiscoveredCollection> = self
            .collections
            .iter()
            .filter(|c| c.is_selected && !self.tracks_cache.contains_key(&c.id))
            .cloned()
            .collect();
        for col in missing {
            waiting.push(col.id.clone());
            if !self.active_fetches.contains(&col.id) {
                self.active_fetches.insert(col.id.clone());
                let tx = self.track_loader_tx.clone();
                let browser = self.youtube_browser.clone();
                let col_id = col.id.clone();
                std::thread::spawn(move || {
                    let items = LibrarySyncEngine::fetch_track_items_for_collection(&col, &browser);
                    let _ = tx.send((col_id, items));
                });
            }
        }
        waiting
    }

    fn trigger_action(&mut self, kind: PendingPlaylistAction) -> Option<SavedPlaylistsAction> {
        if self.collections.is_empty() {
            return None;
        }
        let waiting = self.enqueue_missing_checked();
        if !waiting.is_empty() {
            self.pending_action = Some(kind);
            self.pending_wait_ids = waiting.into_iter().collect();
            self.status_message = format!(
                "Loading {} selected playlist(s) before starting...",
                self.pending_wait_ids.len()
            );
            return None;
        }
        let tracks = self.collect_selected_tracks();
        if tracks.is_empty() {
            self.status_message = "No songs loaded for selected playlist(s) yet.".to_string();
            return None;
        }
        self.is_open = false;
        Some(match kind {
            PendingPlaylistAction::PlayNow => {
                SavedPlaylistsAction::PlayTracksNow(tracks, self.deduplicate, self.sort_mode)
            }
            PendingPlaylistAction::AddToQueue => {
                SavedPlaylistsAction::AddTracksToQueue(tracks, self.deduplicate, self.sort_mode)
            }
        })
    }

    pub fn poll_background_sync_action(&mut self) -> Option<SavedPlaylistsAction> {
        while let Ok((col_id, items)) = self.track_loader_rx.try_recv() {
            self.active_fetches.remove(&col_id);
            self.pending_wait_ids.remove(&col_id);
            if !items.is_empty() {
                if let Some(col) = self.collections.iter_mut().find(|c| c.id == col_id) {
                    col.track_count = items.len();
                    let mut store = LinkBankStore::load();
                    store.update_metadata(&col.url, &col.title, items.len());
                }
                let is_active = self
                    .collections
                    .get(self.selected_collection_idx)
                    .map(|c| c.id == col_id)
                    .unwrap_or(false);
                self.tracks_cache.insert(col_id, items.clone());
                if is_active {
                    self.current_tracks = items;
                    LibrarySyncEngine::sort_track_items(&mut self.current_tracks, self.sort_mode);
                    self.selected_track_idx = 0;
                    self.track_list_state
                        .select(if self.current_tracks.is_empty() {
                            None
                        } else {
                            Some(0)
                        });
                }
            }
        }
        if self.pending_action.is_some() && self.pending_wait_ids.is_empty() {
            let kind = self.pending_action.take()?;
            let tracks = self.collect_selected_tracks();
            if !tracks.is_empty() {
                self.is_open = false;
                return Some(match kind {
                    PendingPlaylistAction::PlayNow => SavedPlaylistsAction::PlayTracksNow(
                        tracks,
                        self.deduplicate,
                        self.sort_mode,
                    ),
                    PendingPlaylistAction::AddToQueue => SavedPlaylistsAction::AddTracksToQueue(
                        tracks,
                        self.deduplicate,
                        self.sort_mode,
                    ),
                });
            }
        }
        None
    }

    pub fn handle_key(&mut self, code: KeyCode) -> Option<SavedPlaylistsAction> {
        if self.is_filtering {
            match code {
                KeyCode::Esc | KeyCode::Enter => {
                    self.is_filtering = false;
                }
                KeyCode::Backspace => {
                    self.filter_query.pop();
                }
                KeyCode::Char(c) => {
                    self.filter_query.push(c);
                }
                _ => {}
            }
            return None;
        }

        match code {
            KeyCode::Esc => {
                self.close();
                return Some(SavedPlaylistsAction::Close);
            }
            KeyCode::Char('/') => {
                self.is_filtering = true;
            }
            KeyCode::Tab | KeyCode::BackTab => {
                self.focused_pane = 1 - self.focused_pane;
            }
            KeyCode::Up | KeyCode::Char('k') => {
                if self.focused_pane == 0 {
                    let vis = self.filtered_indices();
                    if let Some(pos) = vis.iter().position(|&i| i == self.selected_collection_idx) {
                        if pos > 0 {
                            self.select_collection(vis[pos - 1]);
                        }
                    } else if let Some(&first) = vis.first() {
                        self.select_collection(first);
                    }
                } else if self.selected_track_idx > 0 {
                    self.selected_track_idx -= 1;
                    self.track_list_state.select(Some(self.selected_track_idx));
                }
            }
            KeyCode::Down | KeyCode::Char('j') => {
                if self.focused_pane == 0 {
                    let vis = self.filtered_indices();
                    if let Some(pos) = vis.iter().position(|&i| i == self.selected_collection_idx) {
                        if pos + 1 < vis.len() {
                            self.select_collection(vis[pos + 1]);
                        }
                    } else if let Some(&first) = vis.first() {
                        self.select_collection(first);
                    }
                } else if self.selected_track_idx + 1 < self.current_tracks.len() {
                    self.selected_track_idx += 1;
                    self.track_list_state.select(Some(self.selected_track_idx));
                }
            }
            KeyCode::Char(' ') => {
                if self.focused_pane == 0 {
                    self.toggle_collection_checked(self.selected_collection_idx);
                } else if let Some(t) = self.current_tracks.get_mut(self.selected_track_idx) {
                    t.is_selected = !t.is_selected;
                }
            }
            KeyCode::Enter => {
                if self.collections.is_empty() {
                    self.close();
                    return Some(SavedPlaylistsAction::OpenImportPlaylist);
                }
                return self.trigger_action(PendingPlaylistAction::PlayNow);
            }
            KeyCode::Char('i') | KeyCode::Char('I') => {
                self.close();
                return Some(SavedPlaylistsAction::OpenImportPlaylist);
            }
            KeyCode::Char('r') | KeyCode::Char('R') => {
                self.refresh_selected_playlist();
            }
            KeyCode::Char('d') | KeyCode::Delete => {
                if self.remove_selected_playlist() {
                    return Some(SavedPlaylistsAction::SavedListChanged);
                }
            }
            KeyCode::Char('o') | KeyCode::Char('O') => {
                self.sort_mode = self.sort_mode.next();
                LibrarySyncEngine::sort_track_items(&mut self.current_tracks, self.sort_mode);
            }
            _ => {}
        }
        None
    }

    pub fn handle_mouse(
        &mut self,
        col: u16,
        row: u16,
        kind: MouseEventKind,
        is_double_click: bool,
    ) -> Option<SavedPlaylistsAction> {
        let hb = self.hitboxes.clone();
        match kind {
            MouseEventKind::ScrollUp => {
                if rect_contains(hb.track_list_area, col, row) {
                    self.focused_pane = 1;
                } else if rect_contains(hb.playlist_list_area, col, row) {
                    self.focused_pane = 0;
                }
                self.handle_key(KeyCode::Up)
            }
            MouseEventKind::ScrollDown => {
                if rect_contains(hb.track_list_area, col, row) {
                    self.focused_pane = 1;
                } else if rect_contains(hb.playlist_list_area, col, row) {
                    self.focused_pane = 0;
                }
                self.handle_key(KeyCode::Down)
            }
            MouseEventKind::Down(MouseButton::Right) => {
                self.close();
                Some(SavedPlaylistsAction::Close)
            }
            MouseEventKind::Down(MouseButton::Left) => {
                if rect_contains(hb.btn_close, col, row)
                    || (hb.modal_rect.width > 0 && !rect_contains(hb.modal_rect, col, row))
                {
                    self.close();
                    return Some(SavedPlaylistsAction::Close);
                }
                if rect_contains(hb.btn_empty_import, col, row)
                    || rect_contains(hb.btn_import_new, col, row)
                {
                    self.close();
                    return Some(SavedPlaylistsAction::OpenImportPlaylist);
                }
                if rect_contains(hb.filter_bar, col, row) {
                    self.is_filtering = true;
                    return None;
                }
                if rect_contains(hb.btn_all, col, row) {
                    self.set_all_collections_checked(true);
                } else if rect_contains(hb.btn_none, col, row) {
                    self.set_all_collections_checked(false);
                } else if rect_contains(hb.btn_refresh, col, row) {
                    self.refresh_selected_playlist();
                } else if rect_contains(hb.btn_remove, col, row) {
                    if self.remove_selected_playlist() {
                        return Some(SavedPlaylistsAction::SavedListChanged);
                    }
                } else if rect_contains(hb.btn_tracks_all, col, row) {
                    for t in &mut self.current_tracks {
                        t.is_selected = true;
                    }
                } else if rect_contains(hb.btn_tracks_clear, col, row) {
                    for t in &mut self.current_tracks {
                        t.is_selected = false;
                    }
                } else if rect_contains(hb.btn_sort, col, row) {
                    self.sort_mode = self.sort_mode.next();
                    LibrarySyncEngine::sort_track_items(&mut self.current_tracks, self.sort_mode);
                } else if rect_contains(hb.btn_play_selected, col, row) {
                    return self.trigger_action(PendingPlaylistAction::PlayNow);
                } else if rect_contains(hb.btn_add_queue, col, row) {
                    return self.trigger_action(PendingPlaylistAction::AddToQueue);
                } else if let Some((_, idx)) = hb
                    .playlist_checkbox_rects
                    .iter()
                    .find(|(r, _)| rect_contains(*r, col, row))
                {
                    self.toggle_collection_checked(*idx);
                } else if let Some((_, idx)) = hb
                    .playlist_rows
                    .iter()
                    .find(|(r, _)| rect_contains(*r, col, row))
                {
                    let idx = *idx;
                    self.select_collection(idx);
                    if is_double_click {
                        return self.trigger_action(PendingPlaylistAction::PlayNow);
                    }
                } else if let Some((_, idx)) = hb
                    .track_rows
                    .iter()
                    .find(|(r, _)| rect_contains(*r, col, row))
                {
                    let idx = *idx;
                    self.focused_pane = 1;
                    self.selected_track_idx = idx;
                    self.track_list_state.select(Some(idx));
                    if let Some(t) = self.current_tracks.get_mut(idx) {
                        t.is_selected = !t.is_selected;
                    }
                }
                None
            }
            _ => None,
        }
    }

    pub fn render(&mut self, f: &mut ratatui::Frame, area: Rect, theme: &ThemePalette) {
        if !self.is_open || area.width < 40 || area.height < 12 {
            return;
        }
        let modal_w = (area.width.saturating_sub(6)).clamp(48, 108);
        let modal_h = (area.height.saturating_sub(4)).clamp(12, 28);
        let modal_x = area.x + area.width.saturating_sub(modal_w) / 2;
        let modal_y = area.y + area.height.saturating_sub(modal_h) / 2;
        let modal_rect = Rect::new(modal_x, modal_y, modal_w, modal_h);

        self.hitboxes = SavedPlaylistsHitboxes::default();
        self.hitboxes.modal_rect = modal_rect;

        f.render_widget(Clear, modal_rect);

        let block = Block::default()
            .title(Span::styled(
                format!(" Saved Playlists ({}) ", self.collections.len()),
                Style::default()
                    .fg(theme.accent)
                    .add_modifier(Modifier::BOLD),
            ))
            .borders(Borders::ALL)
            .border_type(BorderType::Rounded)
            .border_style(Style::default().fg(theme.accent));
        let inner = block.inner(modal_rect);
        f.render_widget(block, modal_rect);

        if self.collections.is_empty() {
            let empty_chunks = Layout::default()
                .direction(Direction::Vertical)
                .constraints([
                    Constraint::Min(3),
                    Constraint::Length(2),
                    Constraint::Length(1),
                    Constraint::Min(2),
                ])
                .split(inner);

            let msg = vec![
                Line::from(Span::styled(
                    "No saved playlists yet.",
                    Style::default().fg(theme.text).add_modifier(Modifier::BOLD),
                )),
                Line::from(Span::styled(
                    "Open [ + Import Playlist ] and click [ Save ] to build your library.",
                    Style::default().fg(theme.text_dim),
                )),
            ];
            f.render_widget(
                Paragraph::new(msg).alignment(Alignment::Center),
                empty_chunks[1],
            );

            let btn_lbl = "[ + Import Playlist ]";
            let bw = btn_lbl.chars().count() as u16;
            let bx = empty_chunks[2].x + empty_chunks[2].width.saturating_sub(bw) / 2;
            self.hitboxes.btn_empty_import = Rect::new(bx, empty_chunks[2].y, bw, 1);
            f.render_widget(
                Paragraph::new(Span::styled(
                    btn_lbl,
                    Style::default()
                        .fg(theme.success)
                        .add_modifier(Modifier::BOLD),
                ))
                .alignment(Alignment::Center),
                empty_chunks[2],
            );
            return;
        }

        let sections = Layout::default()
            .direction(Direction::Vertical)
            .constraints([
                Constraint::Length(1), // Filter & bulk actions toolbar
                Constraint::Min(5),    // 2-pane library body
                Constraint::Length(2), // Footer actions + status
            ])
            .split(inner);

        // Top toolbar
        let filter_disp = if self.is_filtering {
            format!("[ / {}_ ]", self.filter_query)
        } else if self.filter_query.is_empty() {
            "[ / Filter saved... ]".to_string()
        } else {
            format!("[ / {} ]", self.filter_query)
        };
        let all_lbl = "[ All ]";
        let none_lbl = "[ None ]";
        let ref_lbl = "[ Refresh ]";
        let rm_lbl = "[ Remove ]";
        let mut tx = sections[0].x + 1;
        let max_tx = sections[0].x + sections[0].width;
        let fw = filter_disp.chars().count() as u16;
        self.hitboxes.filter_bar =
            Rect::new(tx, sections[0].y, fw.min(max_tx.saturating_sub(tx)), 1);
        tx = tx.saturating_add(fw + 2);
        let aw = all_lbl.chars().count() as u16;
        if tx + aw <= max_tx {
            self.hitboxes.btn_all = Rect::new(tx, sections[0].y, aw, 1);
            tx += aw + 1;
        }
        let nw = none_lbl.chars().count() as u16;
        if tx + nw <= max_tx {
            self.hitboxes.btn_none = Rect::new(tx, sections[0].y, nw, 1);
            tx += nw + 1;
        }
        let rw = ref_lbl.chars().count() as u16;
        if tx + rw <= max_tx {
            self.hitboxes.btn_refresh = Rect::new(tx, sections[0].y, rw, 1);
            tx += rw + 1;
        }
        let dw = rm_lbl.chars().count() as u16;
        if tx + dw <= max_tx {
            self.hitboxes.btn_remove = Rect::new(tx, sections[0].y, dw, 1);
        }

        let top_line = Line::from(vec![
            Span::raw(" "),
            Span::styled(
                filter_disp,
                Style::default().fg(if self.is_filtering {
                    theme.accent
                } else {
                    theme.text_dim
                }),
            ),
            Span::raw("  "),
            Span::styled(
                all_lbl,
                Style::default()
                    .fg(theme.success)
                    .add_modifier(Modifier::BOLD),
            ),
            Span::raw(" "),
            Span::styled(none_lbl, Style::default().fg(theme.text_dim)),
            Span::raw(" "),
            Span::styled(
                ref_lbl,
                Style::default()
                    .fg(theme.secondary)
                    .add_modifier(Modifier::BOLD),
            ),
            Span::raw(" "),
            Span::styled(
                rm_lbl,
                Style::default()
                    .fg(theme.error)
                    .add_modifier(Modifier::BOLD),
            ),
        ]);
        f.render_widget(Paragraph::new(top_line), sections[0]);

        // 2-pane split
        let panes = Layout::default()
            .direction(Direction::Horizontal)
            .constraints([Constraint::Percentage(42), Constraint::Percentage(58)])
            .split(sections[1]);

        let left_block = Block::default()
            .title(Span::styled(
                " Library ",
                Style::default()
                    .fg(if self.focused_pane == 0 {
                        theme.accent
                    } else {
                        theme.secondary
                    })
                    .add_modifier(Modifier::BOLD),
            ))
            .borders(Borders::ALL)
            .border_type(BorderType::Rounded)
            .border_style(Style::default().fg(if self.focused_pane == 0 {
                theme.accent
            } else {
                theme.border
            }));
        let left_inner = left_block.inner(panes[0]);
        f.render_widget(left_block, panes[0]);
        self.hitboxes.playlist_list_area = left_inner;

        let filtered = self.filtered_indices();
        let lw = left_inner.width as usize;
        let items: Vec<ListItem> = filtered
            .iter()
            .map(|&idx| {
                let col = &self.collections[idx];
                let is_sel = idx == self.selected_collection_idx;
                let chk = if col.is_selected { "[x]" } else { "[ ]" };
                let badge = match col.service {
                    StreamingService::Spotify => "[SP]",
                    StreamingService::AppleMusic => "[AM]",
                    StreamingService::YouTubeMusic => "[YT]",
                    StreamingService::LocalM3u => "[M3]",
                    StreamingService::Unknown => "[--]",
                };
                let count_s = format!("({})", col.track_count);
                let name_w = lw.saturating_sub(13 + count_s.len());
                let name = pad_display_str(&col.title, name_w);
                ListItem::new(Line::from(vec![
                    Span::styled(
                        if is_sel { "> " } else { "  " },
                        Style::default().fg(theme.accent),
                    ),
                    Span::styled(
                        format!("{} ", chk),
                        Style::default()
                            .fg(if col.is_selected {
                                theme.success
                            } else {
                                theme.text_dim
                            })
                            .add_modifier(Modifier::BOLD),
                    ),
                    Span::styled(format!("{} ", badge), Style::default().fg(theme.primary)),
                    Span::styled(
                        name,
                        if is_sel {
                            Style::default()
                                .fg(theme.accent)
                                .add_modifier(Modifier::BOLD)
                        } else {
                            Style::default().fg(theme.text)
                        },
                    ),
                    Span::styled(format!(" {}", count_s), Style::default().fg(theme.text_dim)),
                ]))
            })
            .collect();
        f.render_stateful_widget(
            List::new(items),
            left_inner,
            &mut self.collection_list_state,
        );
        let post_off = self.collection_list_state.offset();
        for row_i in 0..(left_inner.height as usize) {
            if let Some(&real_idx) = filtered.get(post_off + row_i) {
                let row_rect = Rect::new(
                    left_inner.x,
                    left_inner.y + row_i as u16,
                    left_inner.width,
                    1,
                );
                let chk_rect = Rect::new(left_inner.x + 2, left_inner.y + row_i as u16, 4, 1);
                self.hitboxes.playlist_rows.push((row_rect, real_idx));
                self.hitboxes
                    .playlist_checkbox_rects
                    .push((chk_rect, real_idx));
            }
        }

        // Right pane: track preview
        let active_title = self
            .collections
            .get(self.selected_collection_idx)
            .map(|c| truncate_display_str(&c.title, 26))
            .unwrap_or_else(|| "Preview".to_string());
        let right_block = Block::default()
            .title(Span::styled(
                format!(" {} ({} songs) ", active_title, self.current_tracks.len()),
                Style::default()
                    .fg(if self.focused_pane == 1 {
                        theme.accent
                    } else {
                        theme.secondary
                    })
                    .add_modifier(Modifier::BOLD),
            ))
            .borders(Borders::ALL)
            .border_type(BorderType::Rounded)
            .border_style(Style::default().fg(if self.focused_pane == 1 {
                theme.accent
            } else {
                theme.border
            }));
        let right_inner = right_block.inner(panes[1]);
        f.render_widget(right_block, panes[1]);

        let right_chunks = Layout::default()
            .direction(Direction::Vertical)
            .constraints([Constraint::Min(3), Constraint::Length(1)])
            .split(right_inner);
        self.hitboxes.track_list_area = right_chunks[0];

        let is_fetching = self
            .collections
            .get(self.selected_collection_idx)
            .map(|c| self.active_fetches.contains(&c.id))
            .unwrap_or(false);

        if is_fetching && self.current_tracks.is_empty() {
            f.render_widget(
                Paragraph::new("Loading tracks in background...")
                    .alignment(Alignment::Center)
                    .style(Style::default().fg(theme.accent)),
                right_chunks[0],
            );
        } else if self.current_tracks.is_empty() {
            f.render_widget(
                Paragraph::new("No cached tracks yet. Press [R] to refresh.")
                    .alignment(Alignment::Center)
                    .style(Style::default().fg(theme.text_dim)),
                right_chunks[0],
            );
        } else {
            let rw = right_chunks[0].width as usize;
            let rem = rw.saturating_sub(15);
            let t_w = (rem * 58) / 100;
            let a_w = rem.saturating_sub(t_w);
            let track_items: Vec<ListItem> = self
                .current_tracks
                .iter()
                .enumerate()
                .map(|(i, t)| {
                    let is_sel = i == self.selected_track_idx;
                    let chk = if t.is_selected { "[x]" } else { "[ ]" };
                    let dur = t
                        .duration_secs
                        .map(|d| format!("{:02}:{:02}", d / 60, d % 60))
                        .unwrap_or_else(|| "--:--".to_string());
                    ListItem::new(Line::from(vec![
                        Span::styled(
                            if is_sel { "> " } else { "  " },
                            Style::default().fg(theme.accent),
                        ),
                        Span::styled(
                            format!("{} ", chk),
                            Style::default().fg(if t.is_selected {
                                theme.success
                            } else {
                                theme.text_dim
                            }),
                        ),
                        Span::styled(
                            pad_display_str(&t.title, t_w),
                            Style::default().fg(theme.text),
                        ),
                        Span::raw("  "),
                        Span::styled(
                            pad_display_str(&t.artist, a_w),
                            Style::default().fg(theme.text_dim),
                        ),
                        Span::raw("  "),
                        Span::styled(dur, Style::default().fg(theme.primary)),
                    ]))
                })
                .collect();
            f.render_stateful_widget(
                List::new(track_items),
                right_chunks[0],
                &mut self.track_list_state,
            );
            let t_off = self.track_list_state.offset();
            for row_i in 0..(right_chunks[0].height as usize) {
                let real_idx = t_off + row_i;
                if real_idx < self.current_tracks.len() {
                    self.hitboxes.track_rows.push((
                        Rect::new(
                            right_chunks[0].x,
                            right_chunks[0].y + row_i as u16,
                            right_chunks[0].width,
                            1,
                        ),
                        real_idx,
                    ));
                }
            }
        }

        // Track mini-toolbar
        let ta = "[ All Songs ]";
        let tc = "[ Clear ]";
        let ts = format!("[ Sort: {} ]", self.sort_mode.short_label());
        let mut rx = right_chunks[1].x + 1;
        let max_rx = right_chunks[1].x + right_chunks[1].width;
        let taw = ta.chars().count() as u16;
        if rx + taw <= max_rx {
            self.hitboxes.btn_tracks_all = Rect::new(rx, right_chunks[1].y, taw, 1);
            rx += taw + 2;
        }
        let tcw = tc.chars().count() as u16;
        if rx + tcw <= max_rx {
            self.hitboxes.btn_tracks_clear = Rect::new(rx, right_chunks[1].y, tcw, 1);
            rx += tcw + 2;
        }
        let tsw = ts.chars().count() as u16;
        if rx + tsw <= max_rx {
            self.hitboxes.btn_sort = Rect::new(rx, right_chunks[1].y, tsw, 1);
        }
        f.render_widget(
            Paragraph::new(Line::from(vec![
                Span::raw(" "),
                Span::styled(ta, Style::default().fg(theme.success)),
                Span::raw("  "),
                Span::styled(tc, Style::default().fg(theme.text_dim)),
                Span::raw("  "),
                Span::styled(ts, Style::default().fg(theme.secondary)),
            ])),
            right_chunks[1],
        );

        // Footer
        let (chk_cnt, chk_songs) = self.checked_summary();
        let play_lbl = format!("[ Play Selected ({}) ]", chk_cnt);
        let q_lbl = "[ + Add to Queue ]";
        let imp_lbl = "[ + Import New ]";
        let cls_lbl = "[ Close ]";
        let mut fx = sections[2].x + 1;
        let max_fx = sections[2].x + sections[2].width;
        let pw = play_lbl.chars().count() as u16;
        if fx + pw <= max_fx {
            self.hitboxes.btn_play_selected = Rect::new(fx, sections[2].y, pw, 1);
            fx += pw + 2;
        }
        let qw = q_lbl.chars().count() as u16;
        if fx + qw <= max_fx {
            self.hitboxes.btn_add_queue = Rect::new(fx, sections[2].y, qw, 1);
            fx += qw + 2;
        }
        let iw = imp_lbl.chars().count() as u16;
        if fx + iw <= max_fx {
            self.hitboxes.btn_import_new = Rect::new(fx, sections[2].y, iw, 1);
            fx += iw + 2;
        }
        let cw = cls_lbl.chars().count() as u16;
        if fx + cw <= max_fx {
            self.hitboxes.btn_close = Rect::new(fx, sections[2].y, cw, 1);
        }

        let footer = vec![
            Line::from(vec![
                Span::raw(" "),
                Span::styled(
                    play_lbl,
                    Style::default()
                        .fg(theme.success)
                        .add_modifier(Modifier::BOLD),
                ),
                Span::raw("  "),
                Span::styled(
                    q_lbl,
                    Style::default()
                        .fg(theme.accent)
                        .add_modifier(Modifier::BOLD),
                ),
                Span::raw("  "),
                Span::styled(
                    imp_lbl,
                    Style::default()
                        .fg(theme.primary)
                        .add_modifier(Modifier::BOLD),
                ),
                Span::raw("  "),
                Span::styled(cls_lbl, Style::default().fg(theme.text_dim)),
            ]),
            Line::from(Span::styled(
                format!(
                    " {} selected ({} songs)  |  {}",
                    chk_cnt,
                    chk_songs,
                    truncate_display_str(
                        &self.status_message,
                        (inner.width as usize).saturating_sub(28)
                    )
                ),
                Style::default().fg(theme.text_dim),
            )),
        ];
        f.render_widget(Paragraph::new(footer), sections[2]);
    }
}

#[cfg(test)]
mod tests {
    use ratatui::backend::TestBackend;
    use ratatui::style::Color;
    use ratatui::Terminal;

    use crate::ui::theme::ThemeKind;

    use super::*;

    #[test]
    fn test_saved_playlists_empty_state_and_import_button() {
        let mut modal = SavedPlaylistsModal::new();
        modal.is_open = true;
        let theme = ThemePalette::for_kind(ThemeKind::CyberpunkNeon);
        let mut terminal = Terminal::new(TestBackend::new(100, 26)).unwrap();
        terminal
            .draw(|f| {
                modal.render(f, f.area(), &theme);
            })
            .unwrap();

        let buf = terminal.backend().buffer();
        let mut text = String::new();
        for y in 0..26 {
            for x in 0..100 {
                assert_eq!(buf[(x, y)].bg, Color::Reset);
                assert!(!buf[(x, y)].modifier.contains(Modifier::UNDERLINED));
                text.push_str(buf[(x, y)].symbol());
            }
        }
        assert!(text.contains("No saved playlists yet"));
        assert!(text.contains("[ + Import Playlist ]"));
        let btn = modal.hitboxes.btn_empty_import;
        assert!(btn.width > 0);
        let act = modal.handle_mouse(
            btn.x + 1,
            btn.y,
            MouseEventKind::Down(MouseButton::Left),
            false,
        );
        assert_eq!(act, Some(SavedPlaylistsAction::OpenImportPlaylist));
    }

    #[test]
    fn test_saved_playlists_populated_selection_filter_and_transparency() {
        let mut modal = SavedPlaylistsModal::new();
        modal.is_open = true;
        modal.collections = vec![
            DiscoveredCollection {
                id: "s1".to_string(),
                title: "Neon Drive".to_string(),
                service: StreamingService::Spotify,
                track_count: 1,
                url: "https://open.spotify.com/playlist/nd1".to_string(),
                is_selected: true,
            },
            DiscoveredCollection {
                id: "s2".to_string(),
                title: "Rainy Jazz".to_string(),
                service: StreamingService::AppleMusic,
                track_count: 0,
                url: "https://music.apple.com/us/playlist/rj/pl.123".to_string(),
                is_selected: false,
            },
        ];
        modal.current_tracks = vec![DiscoveredTrackItem {
            id: "t1".to_string(),
            title: "Nightcall".to_string(),
            artist: "Kavinsky".to_string(),
            album: "OutRun".to_string(),
            duration_secs: Some(258),
            is_selected: true,
            library_name: "Neon Drive".to_string(),
            service: StreamingService::Spotify,
            added_order: 1,
        }];
        let theme = ThemePalette::for_kind(ThemeKind::CyberpunkNeon);
        let mut terminal = Terminal::new(TestBackend::new(110, 28)).unwrap();
        terminal
            .draw(|f| {
                modal.render(f, f.area(), &theme);
            })
            .unwrap();
        let buf = terminal.backend().buffer();
        let mut text = String::new();
        for y in 0..28 {
            for x in 0..110 {
                assert_eq!(buf[(x, y)].bg, Color::Reset);
                assert!(!buf[(x, y)].modifier.contains(Modifier::UNDERLINED));
                text.push_str(buf[(x, y)].symbol());
            }
        }
        assert!(text.contains("Neon Drive"));
        assert!(text.contains("Rainy Jazz"));
        assert!(text.contains("Nightcall"));

        modal.toggle_collection_checked(1);
        assert!(modal.collections[1].is_selected);
        modal.filter_query = "jazz".to_string();
        assert_eq!(modal.filtered_indices(), vec![1]);
    }
}
