use super::super::App;
use crate::ui::context_menu::{ContextMenuState, ContextTarget};
use crate::ui::downloader::{DownloaderTab, JobPhase};
use crate::ui::keybinds_modal::rect_contains;
use crossterm::event::{KeyCode, MouseButton, MouseEvent, MouseEventKind};

impl App {
    pub(super) fn handle_downloader_mouse(&mut self, mouse: MouseEvent) {
        let col = mouse.column;
        let row = mouse.row;
        let hb = self.downloader.hitboxes.clone();
        // Secondary Downloader Modals (Seed Expansion & Query Override)
        if self.downloader.seed_expansion.is_open {
            if matches!(mouse.kind, MouseEventKind::Down(MouseButton::Left)) {
                if rect_contains(hb.seed_btn_expand, col, row) {
                    self.downloader.handle_key(KeyCode::Char('p'));
                } else if rect_contains(hb.seed_btn_use, col, row) {
                    self.downloader.handle_key(KeyCode::Char('u'));
                } else if rect_contains(hb.seed_btn_cancel, col, row)
                    || !rect_contains(hb.seed_modal_rect, col, row)
                {
                    self.downloader.handle_key(KeyCode::Esc);
                }
            }
            return;
        }
        if self.downloader.show_query_override_modal {
            if matches!(mouse.kind, MouseEventKind::Down(MouseButton::Left))
                && !rect_contains(hb.query_override_rect, col, row)
            {
                self.downloader.handle_key(KeyCode::Esc);
            }
            return;
        }

        if self.downloader.export_modal.is_open {
            if matches!(mouse.kind, MouseEventKind::Down(MouseButton::Left)) {
                if rect_contains(hb.export_confirm_btn, col, row) {
                    self.downloader.start_export();
                } else if rect_contains(hb.export_cancel_btn, col, row)
                    || !rect_contains(hb.export_modal_rect, col, row)
                {
                    self.downloader.export_modal.close();
                }
            }
            return;
        }

        match mouse.kind {
            MouseEventKind::ScrollUp => match self.downloader.active_tab {
                DownloaderTab::Queue => {
                    self.downloader.scroll_queue(-2);
                }
                DownloaderTab::Library => {
                    self.downloader.library.scroll(-2);
                }
                DownloaderTab::Eq => {
                    for (i, band_rect) in hb.eq_band_cols.iter().enumerate() {
                        if rect_contains(*band_rect, col, row) {
                            self.downloader.eq.selected_band = i;
                            break;
                        }
                    }
                    self.downloader.handle_key(KeyCode::Up);
                    self.sync_downloader_eq();
                }
                DownloaderTab::Editor => {
                    self.downloader.editor.zoom_in();
                }
                DownloaderTab::Visuals => {
                    self.downloader.handle_key(KeyCode::Up);
                }
            },
            MouseEventKind::ScrollDown => match self.downloader.active_tab {
                DownloaderTab::Queue => {
                    self.downloader.scroll_queue(2);
                }
                DownloaderTab::Library => {
                    self.downloader.library.scroll(2);
                }
                DownloaderTab::Eq => {
                    for (i, band_rect) in hb.eq_band_cols.iter().enumerate() {
                        if rect_contains(*band_rect, col, row) {
                            self.downloader.eq.selected_band = i;
                            break;
                        }
                    }
                    self.downloader.handle_key(KeyCode::Down);
                    self.sync_downloader_eq();
                }
                DownloaderTab::Editor => {
                    self.downloader.editor.zoom_out();
                }
                DownloaderTab::Visuals => {
                    self.downloader.handle_key(KeyCode::Down);
                }
            },
            MouseEventKind::Down(MouseButton::Left) => {
                if rect_contains(hb.tab_queue, col, row) {
                    self.downloader.active_tab = DownloaderTab::Queue;
                } else if rect_contains(hb.tab_library, col, row) {
                    self.downloader.active_tab = DownloaderTab::Library;
                    if self.downloader.library.root_dir.is_none() {
                        self.downloader.library.scan_directory(
                            &crate::ui::downloader::DownloaderState::downloads_directory(),
                        );
                    }
                } else if rect_contains(hb.tab_eq, col, row) {
                    self.downloader.active_tab = DownloaderTab::Eq;
                } else if rect_contains(hb.tab_editor, col, row) {
                    self.downloader.active_tab = DownloaderTab::Editor;
                } else if rect_contains(hb.tab_visuals, col, row) {
                    self.downloader.active_tab = DownloaderTab::Visuals;
                    if !self.downloader.player.has_loaded_audio() {
                        self.downloader.load_selected_track_into_player();
                    }
                } else if rect_contains(hb.btn_search_download, col, row) {
                    self.downloader.open_search_modal();
                } else if rect_contains(hb.btn_soulseek_account, col, row) {
                    self.nicotine_modal.open_accounts();
                    self.set_status("Opened Soulseek Account & Sharing settings.");
                } else {
                    match self.downloader.active_tab {
                        DownloaderTab::Queue => {
                            if let Some(idx) = self.downloader.queue_row_at(col, row) {
                                self.downloader.queue.selected_idx = idx;
                                self.downloader.queue.list_state.select(Some(idx));
                                if self.is_double_click(col, row) {
                                    if let Some(job) = self.downloader.queue.jobs.get(idx) {
                                        match &job.phase {
                                            JobPhase::AwaitingSelection(_, _) => {
                                                self.downloader.open_picker_for_job(idx);
                                            }
                                            JobPhase::Completed => {
                                                self.downloader.active_tab = DownloaderTab::Visuals;
                                                self.downloader.load_selected_track_into_player();
                                            }
                                            _ => {}
                                        }
                                    }
                                }
                            }
                        }
                        DownloaderTab::Library => {
                            if rect_contains(hb.mini_play_btn, col, row) {
                                self.downloader.player.toggle();
                            } else if rect_contains(hb.mini_seek_bar, col, row)
                                && hb.mini_seek_bar.width > 2
                            {
                                let rel = col.saturating_sub(hb.mini_seek_bar.x + 1) as f32
                                    / (hb.mini_seek_bar.width - 2).max(1) as f32;
                                let (_, total) = self.downloader.player.position();
                                if total > 0.0 {
                                    self.downloader
                                        .player
                                        .seek_to_secs(rel.clamp(0.0, 1.0) * total);
                                }
                            } else if rect_contains(hb.lib_refresh_btn, col, row) {
                                self.downloader.handle_key(KeyCode::Char('r'));
                            } else if let Some(row_idx) = self.downloader.lib_row_at(col, row) {
                                self.downloader.library.selected_row = row_idx;
                                self.downloader.library.list_state.select(Some(row_idx));
                                self.downloader.library.cancel_pending_delete();
                                if self.is_double_click(col, row) {
                                    self.downloader.handle_key(KeyCode::Enter);
                                }
                            }
                        }
                        DownloaderTab::Eq => {
                            if rect_contains(hb.mini_play_btn, col, row) {
                                self.downloader.handle_key(KeyCode::Char(' '));
                            } else if rect_contains(hb.eq_export_btn, col, row) {
                                self.downloader.open_export_modal_for_context();
                            } else if rect_contains(hb.mini_seek_bar, col, row)
                                && hb.mini_seek_bar.width > 2
                            {
                                let rel = col.saturating_sub(hb.mini_seek_bar.x + 1) as f32
                                    / (hb.mini_seek_bar.width - 2).max(1) as f32;
                                let (_, total) = self.downloader.player.position();
                                if total > 0.0 {
                                    self.downloader
                                        .player
                                        .seek_to_secs(rel.clamp(0.0, 1.0) * total);
                                }
                            } else if rect_contains(hb.eq_bypass_btn, col, row) {
                                self.downloader.handle_key(KeyCode::Char('b'));
                                self.sync_downloader_eq();
                            } else if rect_contains(hb.eq_hpf_btn, col, row) {
                                self.downloader.handle_key(KeyCode::Char('h'));
                                self.sync_downloader_eq();
                            } else if rect_contains(hb.eq_air_btn, col, row) {
                                self.downloader.handle_key(KeyCode::Char('a'));
                                self.sync_downloader_eq();
                            } else {
                                for (i, band_rect) in hb.eq_band_cols.iter().enumerate() {
                                    if rect_contains(*band_rect, col, row) {
                                        self.downloader.eq.selected_band = i;
                                        let track_top = band_rect.y.saturating_add(2);
                                        let track_bottom = band_rect
                                            .y
                                            .saturating_add(band_rect.height.saturating_sub(2));
                                        if row >= track_top && track_bottom > track_top {
                                            let norm = 1.0
                                                - ((row - track_top) as f32
                                                    / (track_bottom - track_top) as f32)
                                                    .clamp(0.0, 1.0);
                                            let raw_db = -12.0 + norm * 24.0;
                                            let snapped = (raw_db * 2.0).round() / 2.0;
                                            self.downloader.eq.band_gains[i] =
                                                snapped.clamp(-12.0, 12.0);
                                            self.sync_downloader_eq();
                                        }
                                        break;
                                    }
                                }
                            }
                        }
                        DownloaderTab::Editor => {
                            if rect_contains(hb.editor_style_btn, col, row) {
                                self.downloader.handle_key(KeyCode::Char('v'));
                            } else if rect_contains(hb.editor_waveform_area, col, row)
                                && self.downloader.editor.has_buffer()
                                && hb.editor_waveform_area.width > 0
                            {
                                let denom =
                                    hb.editor_waveform_area.width.saturating_sub(1).max(1) as f32;
                                let rel =
                                    col.saturating_sub(hb.editor_waveform_area.x) as f32 / denom;
                                let (r0, r1) = self.downloader.editor.visible_ratio_range();
                                let abs_ratio =
                                    (r0 + rel.clamp(0.0, 1.0) * (r1 - r0)).clamp(0.0, 1.0);
                                let target_secs =
                                    abs_ratio * self.downloader.editor.duration_secs();
                                self.downloader.player.seek_to_secs(target_secs);
                            } else if rect_contains(hb.editor_btn_in, col, row) {
                                self.downloader.handle_key(KeyCode::Char('a'));
                            } else if rect_contains(hb.editor_btn_out, col, row) {
                                self.downloader.handle_key(KeyCode::Char('b'));
                            } else if rect_contains(hb.editor_btn_trim, col, row) {
                                self.downloader.handle_key(KeyCode::Char('t'));
                            } else if rect_contains(hb.editor_btn_cut, col, row) {
                                self.downloader.handle_key(KeyCode::Char('d'));
                            } else if rect_contains(hb.editor_btn_loop_preview, col, row) {
                                self.downloader.handle_key(KeyCode::Char('l'));
                            } else if rect_contains(hb.editor_btn_loop_bake, col, row) {
                                self.downloader.handle_key(KeyCode::Char('o'));
                            } else if rect_contains(hb.editor_btn_fade, col, row) {
                                self.downloader.handle_key(KeyCode::Char('f'));
                            } else if rect_contains(hb.editor_btn_norm, col, row) {
                                self.downloader.handle_key(KeyCode::Char('n'));
                            } else if rect_contains(hb.editor_btn_export, col, row) {
                                self.downloader.open_export_modal_for_context();
                            } else if rect_contains(hb.editor_btn_undo, col, row) {
                                self.downloader.handle_key(KeyCode::Char('u'));
                            } else if rect_contains(hb.editor_btn_redo, col, row) {
                                self.downloader.handle_key(KeyCode::Char('y'));
                            } else if rect_contains(hb.editor_btn_merge, col, row) {
                                self.downloader.bake_merge_queue();
                            } else if rect_contains(hb.editor_transition_btn, col, row) {
                                self.downloader.handle_key(KeyCode::Char('g'));
                            } else {
                                for &(mr, idx) in &hb.editor_merge_rows {
                                    if rect_contains(mr, col, row) {
                                        self.downloader.editor.merge_selected_idx = idx;
                                        break;
                                    }
                                }
                            }
                        }
                        DownloaderTab::Visuals => {
                            if rect_contains(hb.player_state_btn, col, row) {
                                self.downloader.handle_key(KeyCode::Char(' '));
                            } else if rect_contains(hb.player_vol_btn, col, row) {
                                self.downloader.handle_key(KeyCode::Char('m'));
                            } else if rect_contains(hb.player_seek_bar, col, row)
                                && hb.player_seek_bar.width > 2
                            {
                                let rel = col.saturating_sub(hb.player_seek_bar.x + 1) as f32
                                    / (hb.player_seek_bar.width - 2).max(1) as f32;
                                let (cur, total) = self.downloader.player.position();
                                if total > 0.0 {
                                    let target = rel.clamp(0.0, 1.0) * total;
                                    self.downloader.player.seek_by(target - cur);
                                }
                            }
                        }
                    }
                }
            }
            MouseEventKind::Down(MouseButton::Right) => match self.downloader.active_tab {
                DownloaderTab::Library => {
                    if let Some(row_idx) = self.downloader.lib_row_at(col, row) {
                        self.downloader.library.selected_row = row_idx;
                        self.downloader.library.list_state.select(Some(row_idx));
                        if let Some(item) = self.downloader.library.selected_row_item() {
                            let target = match item {
                                crate::ui::downloader::LibraryRow::AlbumHeader(ai) => {
                                    ContextTarget::LibraryAlbum(ai)
                                }
                                _ => {
                                    if let Some(p) = self.downloader.library.selected_track_path() {
                                        ContextTarget::LibraryTrack(p)
                                    } else {
                                        ContextTarget::DownloaderCanvas
                                    }
                                }
                            };
                            self.context_menu = Some(ContextMenuState::open(target, col, row));
                        }
                    } else {
                        self.context_menu = Some(ContextMenuState::open(
                            ContextTarget::DownloaderCanvas,
                            col,
                            row,
                        ));
                    }
                }
                DownloaderTab::Eq => {
                    self.context_menu = Some(ContextMenuState::open(
                        ContextTarget::DownloaderEqCanvas,
                        col,
                        row,
                    ));
                }
                DownloaderTab::Visuals => {
                    self.context_menu = Some(ContextMenuState::open(
                        ContextTarget::DownloaderPlayerCanvas,
                        col,
                        row,
                    ));
                }
                DownloaderTab::Editor => {
                    let target = if rect_contains(hb.editor_waveform_area, col, row)
                        && self.downloader.editor.has_buffer()
                        && hb.editor_waveform_area.width > 0
                    {
                        let denom = hb.editor_waveform_area.width.saturating_sub(1).max(1) as f32;
                        let rel = col.saturating_sub(hb.editor_waveform_area.x) as f32 / denom;
                        let (r0, r1) = self.downloader.editor.visible_ratio_range();
                        let abs_ratio = (r0 + rel.clamp(0.0, 1.0) * (r1 - r0)).clamp(0.0, 1.0);
                        let frame = (abs_ratio * self.downloader.editor.samples.len() as f32)
                            .round() as usize;
                        ContextTarget::EditorWaveform(
                            frame.min(self.downloader.editor.samples.len()),
                        )
                    } else {
                        ContextTarget::EditorCanvas
                    };
                    self.context_menu = Some(ContextMenuState::open(target, col, row));
                }
                _ => {
                    if let Some(idx) = self.downloader.queue_row_at(col, row) {
                        self.downloader.queue.selected_idx = idx;
                        self.downloader.queue.list_state.select(Some(idx));
                        self.context_menu = Some(ContextMenuState::open(
                            ContextTarget::DownloadJob(idx),
                            col,
                            row,
                        ));
                    } else {
                        self.context_menu = Some(ContextMenuState::open(
                            ContextTarget::DownloaderCanvas,
                            col,
                            row,
                        ));
                    }
                }
            },
            _ => {}
        }
    }
}
