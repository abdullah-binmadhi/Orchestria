//! Mouse hit-testing and click/scroll dispatch split by modal layer and workspace.

use super::actions::AppAction;
use super::App;
use crate::ui::keybinds_modal::rect_contains;
use crate::ui::mode_modal::WorkstationMode;
use crossterm::event::{MouseButton, MouseEvent, MouseEventKind};
use std::time::{Duration, Instant};

mod downloader;
mod modals;
mod streaming_hub;
mod system_eq;

impl App {
    fn is_double_click(&mut self, col: u16, row: u16) -> bool {
        let now = Instant::now();
        let hit = if let Some((prev_time, prev_col, prev_row)) = self.last_click {
            now.duration_since(prev_time) <= Duration::from_millis(450)
                && prev_col.abs_diff(col) <= 2
                && prev_row == row
        } else {
            false
        };
        if hit {
            self.last_click = None;
        } else {
            self.last_click = Some((now, col, row));
        }
        hit
    }

    /// Handles all mouse interactions (Left-Click, Right-Click Context Menus, Hover, Scroll Wheel).
    /// Returns `true` if the user clicked Quit.
    pub fn handle_mouse_event(&mut self, mouse: MouseEvent) -> bool {
        if self.layout_modal.is_none()
            && !matches!(mouse.kind, MouseEventKind::Moved | MouseEventKind::Up(_))
        {
            self.downloader.cancel_auto_open();
        }
        if let Some(quit) = self.handle_blocking_modal_mouse(mouse) {
            return quit;
        }
        if self.awaiting_live_frame {
            return false;
        }
        if self.handle_header_mouse(mouse) {
            return false;
        }
        if let Some((navigation, body)) = self.scaled_workspace {
            let in_body = rect_contains(body, mouse.column, mouse.row);
            let in_navigation = rect_contains(navigation, mouse.column, mouse.row);
            let in_gear_popup = self.active_mode == WorkstationMode::SystemEq
                && self.active_tab == 3
                && self.gear_dropdown_open
                && rect_contains(
                    self.system_eq_hitboxes.gear_dropdown_area,
                    mouse.column,
                    mouse.row,
                );
            let navigation_click =
                in_navigation && mouse.kind == MouseEventKind::Down(MouseButton::Left);
            if !in_body && !in_gear_popup && !navigation_click {
                return false;
            }
        }
        match self.active_mode {
            WorkstationMode::Downloader => self.handle_downloader_mouse(mouse),
            WorkstationMode::SystemEq => self.handle_system_eq_mouse(mouse),
            WorkstationMode::StreamingHub => self.handle_streaming_hub_mouse(mouse),
        }
        false
    }

    fn handle_blocking_modal_mouse(&mut self, mouse: MouseEvent) -> Option<bool> {
        self.handle_global_modal_mouse(mouse)
            .or_else(|| self.handle_account_and_mode_modal_mouse(mouse))
            .or_else(|| self.handle_settings_modal_mouse(mouse))
            .or_else(|| self.handle_download_modal_mouse(mouse))
            .or_else(|| self.handle_streaming_modal_mouse(mouse))
            .or_else(|| self.handle_unified_settings_modal_mouse(mouse))
    }

    fn handle_header_mouse(&mut self, mouse: MouseEvent) -> bool {
        let col = mouse.column;
        let row = mouse.row;
        // 6. Top Header Workspace Pills & Interactive Status Controls (Sound / DAC / Theme / DSP / Update)
        match mouse.kind {
            MouseEventKind::Down(MouseButton::Left) => {
                for &(rect, mode) in &self.header_mode_hitboxes {
                    if rect_contains(rect, col, row) {
                        self.dispatch_action(AppAction::SwitchWorkspace(mode));
                        return true;
                    }
                }
                if rect_contains(self.header_hitboxes.btn_sound_engine, col, row) {
                    self.dispatch_action(AppAction::ToggleInputCapture);
                    return true;
                }
                if rect_contains(self.header_hitboxes.btn_dac, col, row) {
                    self.dispatch_action(AppAction::CycleDacFlavor { forward: true });
                    return true;
                }
                if rect_contains(self.header_hitboxes.btn_theme, col, row) {
                    self.dispatch_action(AppAction::CycleTheme { forward: true });
                    return true;
                }
                if rect_contains(self.header_hitboxes.btn_dsp_status, col, row) {
                    self.dispatch_action(AppAction::ToggleDspBypass);
                    return true;
                }
                if rect_contains(self.header_hitboxes.btn_update, col, row) {
                    self.dispatch_action(AppAction::OpenUpdateModal);
                    return true;
                }
            }
            MouseEventKind::Down(MouseButton::Right) => {
                if rect_contains(self.header_hitboxes.btn_dac, col, row) {
                    self.dispatch_action(AppAction::CycleDacFlavor { forward: false });
                    return true;
                }
                if rect_contains(self.header_hitboxes.btn_theme, col, row) {
                    self.dispatch_action(AppAction::CycleTheme { forward: false });
                    return true;
                }
            }
            _ => {}
        }

        false
    }
}
