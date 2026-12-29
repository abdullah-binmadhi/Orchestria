use super::*;

impl UpdateModalState {
    /// Handles keyboard input when `self.is_visible()` is true.
    pub fn handle_key(&mut self, key: KeyEvent) -> UpdateModalAction {
        // Shared scrolling & tab switching across scrollable modes
        match key.code {
            KeyCode::Up | KeyCode::Char('k') => {
                self.scroll = self.scroll.saturating_sub(1);
                return UpdateModalAction::None;
            }
            KeyCode::Down | KeyCode::Char('j') => {
                self.scroll = self.scroll.saturating_add(1);
                return UpdateModalAction::None;
            }
            KeyCode::PageUp => {
                self.scroll = self.scroll.saturating_sub(6);
                return UpdateModalAction::None;
            }
            KeyCode::PageDown => {
                self.scroll = self.scroll.saturating_add(6);
                return UpdateModalAction::None;
            }
            KeyCode::Tab | KeyCode::Left | KeyCode::Right
                if matches!(
                    self.mode,
                    UpdateModalMode::Available(_)
                        | UpdateModalMode::PostUpdateWelcome { .. }
                        | UpdateModalMode::Idle { .. }
                ) =>
            {
                self.active_tab = (self.active_tab + 1) % 2;
                self.scroll = 0;
                return UpdateModalAction::None;
            }
            KeyCode::Char('m') | KeyCode::Char('M')
                if matches!(
                    self.mode,
                    UpdateModalMode::Idle { .. }
                        | UpdateModalMode::Available(_)
                        | UpdateModalMode::PostUpdateWelcome { .. }
                ) =>
            {
                return self.cycle_auto_update_mode();
            }
            _ => {}
        }

        match &self.mode {
            UpdateModalMode::Hidden => UpdateModalAction::None,
            UpdateModalMode::Idle { .. } => match key.code {
                KeyCode::Char('c') | KeyCode::Char('C') | KeyCode::Enter => {
                    self.open_or_check_now()
                }
                KeyCode::Char('r') | KeyCode::Char('R') => self.trigger_rollback(),
                KeyCode::Esc | KeyCode::Char('q') | KeyCode::Char('Q') => {
                    self.mode = UpdateModalMode::Hidden;
                    UpdateModalAction::Close
                }
                _ => UpdateModalAction::None,
            },
            UpdateModalMode::Available(info) => {
                let info_clone = info.clone();
                match key.code {
                    KeyCode::Enter | KeyCode::Char('u') | KeyCode::Char('U') => {
                        if info_clone.is_externally_managed() && !info_clone.is_homebrew {
                            let hint = info_clone.external_upgrade_hint().unwrap_or_else(|| {
                                "Update via your system package manager.".to_string()
                            });
                            UpdateModalAction::StatusUpdate(hint)
                        } else {
                            self.start_update_install(info_clone, false)
                        }
                    }
                    KeyCode::Char('b') | KeyCode::Char('B')
                        if !info_clone.is_externally_managed() =>
                    {
                        self.start_update_install(info_clone, true)
                    }
                    KeyCode::Esc | KeyCode::Char('q') | KeyCode::Char('Q') => {
                        let id = info_clone.display_version();
                        self.dismissed_version = Some(id.clone());
                        self.pending_update = Some(info_clone);
                        self.mode = UpdateModalMode::Hidden;
                        UpdateModalAction::StatusUpdate(format!(
                            "Update {} snoozed. Press Ctrl+U or click [↑ Update Ready] anytime.",
                            id
                        ))
                    }
                    _ => UpdateModalAction::None,
                }
            }
            UpdateModalMode::Downloading {
                info, background, ..
            } => match key.code {
                KeyCode::Char('b') | KeyCode::Char('B') if !*background => {
                    let info_clone = info.clone();
                    if let UpdateModalMode::Downloading { background: bg, .. } = &mut self.mode {
                        *bg = true;
                    }
                    UpdateModalAction::StatusUpdate(format!(
                        "Downloading Orchestria {} in the background...",
                        info_clone.display_version()
                    ))
                }
                KeyCode::Esc => {
                    let tr = self.machine.cancel();
                    self.mode = UpdateModalMode::Hidden;
                    UpdateModalAction::StatusUpdate(tr.user_message)
                }
                _ => UpdateModalAction::None,
            },
            UpdateModalMode::ReadyToRestart { .. } => match key.code {
                KeyCode::Enter | KeyCode::Char('r') | KeyCode::Char('R') => {
                    self.auto_relaunch_at = None;
                    self.deferred_auto_relaunch = false;
                    UpdateModalAction::RestartIntoNewBinary
                }
                KeyCode::Esc | KeyCode::Char('q') | KeyCode::Char('Q') => {
                    self.auto_relaunch_at = None;
                    self.deferred_auto_relaunch = false;
                    self.mode = UpdateModalMode::Hidden;
                    UpdateModalAction::StatusUpdate(
                        "Update installed! Restart Orchestria anytime to use the new version."
                            .to_string(),
                    )
                }
                _ => UpdateModalAction::None,
            },
            UpdateModalMode::PostUpdateWelcome { .. } => match key.code {
                KeyCode::Enter | KeyCode::Esc | KeyCode::Char(' ') | KeyCode::Char('q') => {
                    self.mode = UpdateModalMode::Hidden;
                    UpdateModalAction::Close
                }
                _ => UpdateModalAction::None,
            },
            UpdateModalMode::Failed { info, .. } => match key.code {
                KeyCode::Enter | KeyCode::Char('r') | KeyCode::Char('R') => {
                    if let Some(info_clone) = info.clone() {
                        self.start_update_install(info_clone, false)
                    } else {
                        self.mode = UpdateModalMode::Hidden;
                        self.open_or_check_now()
                    }
                }
                KeyCode::Esc | KeyCode::Char('q') | KeyCode::Char('Q') => {
                    self.mode = UpdateModalMode::Hidden;
                    UpdateModalAction::Close
                }
                _ => UpdateModalAction::None,
            },
        }
    }

    /// Handles full mouse interaction (left-click tabs/buttons, wheel scroll, right-click close).
    pub fn handle_mouse(&mut self, mouse: MouseEvent) -> UpdateModalAction {
        if !self.is_visible() {
            return UpdateModalAction::None;
        }
        let col = mouse.column;
        let row = mouse.row;
        let hb = self.hitboxes;

        match mouse.kind {
            MouseEventKind::ScrollUp => {
                self.scroll = self.scroll.saturating_sub(2);
                UpdateModalAction::None
            }
            MouseEventKind::ScrollDown => {
                self.scroll = self.scroll.saturating_add(2);
                UpdateModalAction::None
            }
            MouseEventKind::Down(MouseButton::Right) => self.handle_key(KeyCode::Esc.into()),
            MouseEventKind::Down(MouseButton::Left) => {
                // Click outside modal closes it (except during foreground download)
                if hb.modal_area.width > 0
                    && !rect_contains(hb.modal_area, col, row)
                    && !matches!(self.mode, UpdateModalMode::Downloading { .. })
                {
                    return self.handle_key(KeyCode::Esc.into());
                }

                if rect_contains(hb.tab_whats_new, col, row) {
                    self.active_tab = 0;
                    self.scroll = 0;
                    return UpdateModalAction::None;
                }
                if rect_contains(hb.tab_controls, col, row) {
                    self.active_tab = 1;
                    self.scroll = 0;
                    return UpdateModalAction::None;
                }
                if rect_contains(hb.btn_mode_cycle, col, row) {
                    return self.cycle_auto_update_mode();
                }
                if rect_contains(hb.btn_check_now, col, row) {
                    return self.open_or_check_now();
                }
                if rect_contains(hb.btn_rollback, col, row) {
                    return self.trigger_rollback();
                }

                if rect_contains(hb.btn_primary, col, row) {
                    return match &self.mode {
                        UpdateModalMode::Available(_) => self.handle_key(KeyCode::Enter.into()),
                        UpdateModalMode::Downloading { .. } => {
                            self.handle_key(KeyCode::Char('b').into())
                        }
                        UpdateModalMode::ReadyToRestart { .. } => {
                            self.handle_key(KeyCode::Enter.into())
                        }
                        UpdateModalMode::PostUpdateWelcome { .. } => {
                            self.handle_key(KeyCode::Enter.into())
                        }
                        UpdateModalMode::Failed { .. } => self.handle_key(KeyCode::Enter.into()),
                        UpdateModalMode::Idle { .. } => self.open_or_check_now(),
                        UpdateModalMode::Hidden => UpdateModalAction::None,
                    };
                }
                if rect_contains(hb.btn_secondary, col, row) {
                    return match &self.mode {
                        UpdateModalMode::Available(info) => {
                            if info.is_externally_managed() {
                                self.handle_key(KeyCode::Esc.into())
                            } else {
                                self.handle_key(KeyCode::Char('b').into())
                            }
                        }
                        UpdateModalMode::Downloading { .. }
                        | UpdateModalMode::ReadyToRestart { .. }
                        | UpdateModalMode::Failed { .. } => self.handle_key(KeyCode::Esc.into()),
                        UpdateModalMode::Idle { .. } => self.trigger_rollback(),
                        _ => UpdateModalAction::None,
                    };
                }
                if rect_contains(hb.btn_tertiary, col, row) {
                    return self.handle_key(KeyCode::Esc.into());
                }

                UpdateModalAction::None
            }
            _ => UpdateModalAction::None,
        }
    }
}

fn rect_contains(rect: Rect, col: u16, row: u16) -> bool {
    rect.width > 0
        && rect.height > 0
        && col >= rect.x
        && col < rect.x.saturating_add(rect.width)
        && row >= rect.y
        && row < rect.y.saturating_add(rect.height)
}
