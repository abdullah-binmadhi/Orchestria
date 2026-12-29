use super::super::App;
use crate::ui::context_menu::{ContextMenuState, ContextTarget};
use crate::ui::keybinds_modal::rect_contains;
use crate::ui::mode_modal::WorkstationMode;
use crossterm::event::{KeyCode, MouseButton, MouseEvent, MouseEventKind};

impl App {
    pub(super) fn handle_streaming_hub_mouse(&mut self, mouse: MouseEvent) {
        let col = mouse.column;
        let row = mouse.row;
        let shb = self.streaming_hub.hitboxes.clone();
        match mouse.kind {
            MouseEventKind::ScrollUp => {
                if rect_contains(shb.vol_bar, col, row)
                    || rect_contains(shb.btn_vol_down, col, row)
                    || rect_contains(shb.btn_vol_up, col, row)
                {
                    if let Some(ref p) = self.streaming_hub.player {
                        let v = p.adjust_volume_pct(5);
                        self.set_status(&format!("Stream Volume: {}%", v));
                    }
                } else {
                    self.streaming_hub.scroll_queue(-3);
                }
            }
            MouseEventKind::ScrollDown => {
                if rect_contains(shb.vol_bar, col, row)
                    || rect_contains(shb.btn_vol_down, col, row)
                    || rect_contains(shb.btn_vol_up, col, row)
                {
                    if let Some(ref p) = self.streaming_hub.player {
                        let v = p.adjust_volume_pct(-5);
                        self.set_status(&format!("Stream Volume: {}%", v));
                    }
                } else {
                    self.streaming_hub.scroll_queue(3);
                }
            }
            MouseEventKind::Down(MouseButton::Left) => {
                if rect_contains(shb.btn_paste_mode, col, row) {
                    self.streaming_hub.is_editing_search = false;
                    let mode = self.streaming_hub.account_modal.toggle_paste_mode();
                    self.set_status(&format!(
                        "Playlist paste mode: {} ({})",
                        mode.short_label(),
                        mode.description()
                    ));
                } else if rect_contains(shb.btn_import_playlist, col, row) {
                    self.streaming_hub.is_editing_search = false;
                    self.streaming_hub.saved_playlists_modal.close();
                    self.streaming_hub.account_modal.open_for_import();
                } else if rect_contains(shb.btn_saved_playlists, col, row) {
                    self.streaming_hub.is_editing_search = false;
                    self.streaming_hub.account_modal.is_open = false;
                    self.streaming_hub.saved_playlists_modal.youtube_browser =
                        self.streaming_hub.account_modal.selected_browser();
                    self.streaming_hub.saved_playlists_modal.deduplicate =
                        self.streaming_hub.account_modal.deduplicate;
                    self.streaming_hub.saved_playlists_modal.sort_mode =
                        self.streaming_hub.account_modal.sort_mode;
                    self.streaming_hub.saved_playlists_modal.open();
                } else if rect_contains(shb.btn_alt_match, col, row) {
                    self.streaming_hub.is_editing_search = false;
                    self.streaming_hub.open_match_picker();
                } else if rect_contains(shb.btn_queue_sort, col, row) {
                    self.streaming_hub.is_editing_search = false;
                    self.streaming_hub.toggle_sort_modal();
                } else if rect_contains(shb.search_bar, col, row) {
                    self.streaming_hub.is_editing_search = true;
                } else if rect_contains(shb.viz_area, col, row) {
                    self.streaming_hub.is_editing_search = false;
                    self.streaming_hub.cycle_viz_mode();
                    self.set_status(&format!(
                        "Visualizer switched to {}",
                        self.streaming_hub.viz_mode.label()
                    ));
                } else if rect_contains(shb.btn_prev, col, row) {
                    self.streaming_hub.is_editing_search = false;
                    self.streaming_hub.play_previous();
                } else if rect_contains(shb.btn_play_pause, col, row) {
                    self.streaming_hub.is_editing_search = false;
                    self.streaming_hub.handle_key(KeyCode::Char(' '));
                } else if rect_contains(shb.btn_next, col, row) {
                    self.streaming_hub.is_editing_search = false;
                    self.streaming_hub.play_next();
                } else if rect_contains(shb.btn_shuffle, col, row) {
                    self.streaming_hub.is_editing_search = false;
                    self.streaming_hub.handle_key(KeyCode::Char('z'));
                } else if rect_contains(shb.btn_loop, col, row) {
                    self.streaming_hub.is_editing_search = false;
                    self.streaming_hub.handle_key(KeyCode::Char('r'));
                } else if rect_contains(shb.btn_vol_down, col, row) {
                    self.streaming_hub.is_editing_search = false;
                    if let Some(ref p) = self.streaming_hub.player {
                        let v = p.adjust_volume_pct(-5);
                        self.set_status(&format!("Stream Volume: {}%", v));
                    }
                } else if rect_contains(shb.btn_vol_up, col, row) {
                    self.streaming_hub.is_editing_search = false;
                    if let Some(ref p) = self.streaming_hub.player {
                        let v = p.adjust_volume_pct(5);
                        self.set_status(&format!("Stream Volume: {}%", v));
                    }
                } else if rect_contains(shb.vol_bar, col, row) && shb.vol_bar.width > 1 {
                    self.streaming_hub.is_editing_search = false;
                    let rel = col.saturating_sub(shb.vol_bar.x) as f32
                        / shb.vol_bar.width.saturating_sub(1).max(1) as f32;
                    let pct = (rel.clamp(0.0, 1.0) * 100.0).round() as usize;
                    if let Some(ref p) = self.streaming_hub.player {
                        p.set_volume_pct(pct.min(100));
                        self.set_status(&format!("Stream Volume: {}%", pct.min(100)));
                    }
                } else if rect_contains(shb.progress_bar, col, row) && shb.progress_bar.width > 1 {
                    self.streaming_hub.is_editing_search = false;
                    let rel = col.saturating_sub(shb.progress_bar.x) as f32
                        / shb.progress_bar.width.saturating_sub(1).max(1) as f32;
                    if let Some((cur, total)) =
                        self.streaming_hub.player.as_ref().map(|p| p.position())
                    {
                        if total > 0.0 {
                            let target = rel.clamp(0.0, 1.0) * total;
                            self.streaming_hub.seek_active_track_by(target - cur);
                        }
                    }
                } else if rect_contains(shb.btn_preset_prev, col, row) {
                    self.streaming_hub.is_editing_search = false;
                    self.cycle_mastering_preset(false);
                    self.sync_dsp_telemetry();
                } else if rect_contains(shb.btn_preset_next, col, row) {
                    self.streaming_hub.is_editing_search = false;
                    self.cycle_mastering_preset(true);
                    self.sync_dsp_telemetry();
                } else if rect_contains(shb.btn_tune_eq, col, row) {
                    self.streaming_hub.is_editing_search = false;
                    self.active_mode = WorkstationMode::SystemEq;
                    self.active_tab = 1; // Sound Enhancer
                    self.set_status("Opened Sound Enhancer.");
                } else if rect_contains(shb.btn_toggle_bypass, col, row) {
                    self.streaming_hub.is_editing_search = false;
                    let toggled = if let Ok(mut pipe) = self.streamer.pipeline.lock() {
                        pipe.bypass = !pipe.bypass;
                        Some(pipe.bypass)
                    } else {
                        None
                    };
                    if let Some(bypassed) = toggled {
                        self.streamer.publish_pipeline_params();
                        self.sync_dsp_telemetry();
                        self.set_status(if bypassed {
                            "Sound Engine: Bypassed (Original Sound)"
                        } else {
                            "Sound Engine: Active"
                        });
                    }
                } else if let Some(idx) = self.streaming_hub.queue_row_at(col, row) {
                    self.streaming_hub.is_editing_search = false;
                    self.streaming_hub.selected_idx = idx;
                    self.streaming_hub.queue_list_state.select(Some(idx));
                    if self.is_double_click(col, row) {
                        self.streaming_hub.handle_key(KeyCode::Enter);
                    }
                }
            }
            MouseEventKind::Down(MouseButton::Right) => {
                if let Some(idx) = self.streaming_hub.queue_row_at(col, row) {
                    self.streaming_hub.selected_idx = idx;
                    self.streaming_hub.queue_list_state.select(Some(idx));
                    self.context_menu = Some(ContextMenuState::open(
                        ContextTarget::StreamingTrack(idx),
                        col,
                        row,
                    ));
                } else {
                    self.context_menu = Some(ContextMenuState::open(
                        ContextTarget::StreamingCanvas,
                        col,
                        row,
                    ));
                }
            }
            _ => {}
        }
    }
}
