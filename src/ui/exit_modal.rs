use crossterm::event::{KeyCode, KeyModifiers, MouseButton, MouseEventKind};
use ratatui::layout::{Alignment, Constraint, Direction, Layout, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, BorderType, Borders, Clear, Paragraph};
use ratatui::Frame;

use crate::ui::keybinds_modal::rect_contains;
use crate::ui::theme::ThemePalette;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ExitConfirmContext {
    pub audio_playing: bool,
    pub active_downloads: usize,
    pub system_eq_active: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExitConfirmAction {
    None,
    Cancel,
    ConfirmExit,
}

#[derive(Debug, Clone)]
pub struct ExitConfirmState {
    pub is_open: bool,
    /// Stay, quit, or explicitly leave the native share online.
    pub sharing: Option<String>,
    pub keep_sharing: bool,
    sharing_rect: Rect,
    pub cursor: usize,
    pub context: ExitConfirmContext,
    pub modal_rect: Rect,
    pub cancel_rect: Rect,
    pub exit_rect: Rect,
}

impl Default for ExitConfirmState {
    fn default() -> Self {
        Self::new()
    }
}

impl ExitConfirmState {
    pub fn new() -> Self {
        Self {
            is_open: false,
            cursor: 0,
            context: ExitConfirmContext::default(),
            sharing: None,
            keep_sharing: false,
            sharing_rect: Rect::default(),
            modal_rect: Rect::default(),
            cancel_rect: Rect::default(),
            exit_rect: Rect::default(),
        }
    }

    pub fn open(&mut self, context: ExitConfirmContext) {
        self.is_open = true;
        self.cursor = 0; // Default to safe Cancel · Stay
        self.context = context;
        self.keep_sharing = false;
        self.sharing = None;
    }

    pub fn close(&mut self) {
        self.is_open = false;
        self.cursor = 0;
        self.modal_rect = Rect::default();
        self.cancel_rect = Rect::default();
        self.exit_rect = Rect::default();
        self.sharing_rect = Rect::default();
    }

    fn confirm_sharing(&mut self) -> ExitConfirmAction {
        self.keep_sharing = true;
        self.close();
        ExitConfirmAction::ConfirmExit
    }

    pub fn handle_key(&mut self, code: KeyCode, modifiers: KeyModifiers) -> ExitConfirmAction {
        if !self.is_open {
            return ExitConfirmAction::None;
        }
        if modifiers.contains(KeyModifiers::CONTROL)
            && matches!(code, KeyCode::Char('c') | KeyCode::Char('C'))
        {
            return ExitConfirmAction::ConfirmExit;
        }
        match code {
            KeyCode::Esc
            | KeyCode::Char('q')
            | KeyCode::Char('Q')
            | KeyCode::Char('n')
            | KeyCode::Char('N') => {
                self.close();
                ExitConfirmAction::Cancel
            }
            KeyCode::Char('b' | 'B') if self.sharing.is_some() => self.confirm_sharing(),
            KeyCode::Char('y') | KeyCode::Char('Y') => {
                self.close();
                ExitConfirmAction::ConfirmExit
            }
            KeyCode::Left
            | KeyCode::Right
            | KeyCode::Tab
            | KeyCode::BackTab
            | KeyCode::Up
            | KeyCode::Down
            | KeyCode::Char('h')
            | KeyCode::Char('l')
            | KeyCode::Char('j')
            | KeyCode::Char('k') => {
                let count = if self.sharing.is_some() { 3 } else { 2 };
                let backwards = matches!(
                    code,
                    KeyCode::Left | KeyCode::Up | KeyCode::BackTab | KeyCode::Char('h' | 'k')
                );
                self.cursor = (self.cursor + if backwards { count - 1 } else { 1 }) % count;
                ExitConfirmAction::None
            }
            KeyCode::Enter | KeyCode::Char(' ') => {
                if self.cursor == 2 && self.sharing.is_some() {
                    return self.confirm_sharing();
                }
                let confirm = self.cursor == 1;
                self.close();
                if confirm {
                    ExitConfirmAction::ConfirmExit
                } else {
                    ExitConfirmAction::Cancel
                }
            }
            _ => ExitConfirmAction::None,
        }
    }

    pub fn handle_mouse(&mut self, col: u16, row: u16, kind: MouseEventKind) -> ExitConfirmAction {
        if !self.is_open {
            return ExitConfirmAction::None;
        }
        match kind {
            MouseEventKind::Moved => {
                if rect_contains(self.cancel_rect, col, row) {
                    self.cursor = 0;
                } else if rect_contains(self.exit_rect, col, row) {
                    self.cursor = 1;
                } else if rect_contains(self.sharing_rect, col, row) {
                    self.cursor = 2;
                }
                ExitConfirmAction::None
            }
            MouseEventKind::Down(MouseButton::Left) => {
                if rect_contains(self.cancel_rect, col, row) {
                    self.close();
                    ExitConfirmAction::Cancel
                } else if rect_contains(self.exit_rect, col, row) {
                    self.close();
                    ExitConfirmAction::ConfirmExit
                } else if rect_contains(self.sharing_rect, col, row) {
                    self.confirm_sharing()
                } else if !rect_contains(self.modal_rect, col, row) {
                    self.close();
                    ExitConfirmAction::Cancel
                } else {
                    ExitConfirmAction::None
                }
            }
            MouseEventKind::Down(MouseButton::Right) => {
                self.close();
                ExitConfirmAction::Cancel
            }
            _ => ExitConfirmAction::None,
        }
    }

    pub fn compute_modal_rect(area: Rect) -> Rect {
        let w = area.width.min(60).max(34u16.min(area.width));
        let h = area.height.min(11).max(7u16.min(area.height));
        let x = area.x.saturating_add(area.width.saturating_sub(w) / 2);
        let y = area.y.saturating_add(area.height.saturating_sub(h) / 2);
        Rect::new(x, y, w, h)
    }

    pub fn render(&mut self, f: &mut Frame, area: Rect, theme: &ThemePalette) {
        if !self.is_open || area.width < 12 || area.height < 6 {
            return;
        }

        self.sharing_rect = Rect::default();
        let rect = Self::compute_modal_rect(area);
        self.modal_rect = rect;

        f.render_widget(Clear, rect);

        let block = Block::default()
            .title(Line::from(vec![Span::styled(
                " ◈ EXIT ORCHESTRIA? ",
                Style::default()
                    .fg(theme.secondary)
                    .add_modifier(Modifier::BOLD),
            )]))
            .title_alignment(Alignment::Center)
            .borders(Borders::ALL)
            .border_type(BorderType::Rounded)
            .border_style(Style::default().fg(theme.secondary));

        let inner = block.inner(rect);
        f.render_widget(block, rect);

        if inner.width < 10 || inner.height < 4 {
            return;
        }

        let rows = Layout::default()
            .direction(Direction::Vertical)
            .constraints([
                Constraint::Min(2),
                Constraint::Length(3),
                Constraint::Length(1),
            ])
            .split(inner);

        let (context_msg, context_color) = if self.context.audio_playing {
            (
                "Audio playback is currently running.".to_string(),
                theme.warning,
            )
        } else if self.context.active_downloads > 0 {
            (
                format!(
                    "{} download(s) currently active.",
                    self.context.active_downloads
                ),
                theme.warning,
            )
        } else if self.context.system_eq_active {
            (
                "System EQ engine is active. Exiting stops audio routing.".to_string(),
                theme.text_dim,
            )
        } else {
            (
                "Ready to close Orchestria cleanly.".to_string(),
                theme.text_dim,
            )
        };

        if self.sharing.is_some() {
            let body_lines = if rows[0].height > 2 {
                vec![
                    Line::from(Span::styled(
                        context_msg,
                        Style::default().fg(context_color),
                    )),
                    Line::from(Span::styled(
                        self.sharing.as_deref().unwrap_or_default(),
                        Style::default().fg(theme.text).add_modifier(Modifier::BOLD),
                    )),
                ]
            } else {
                vec![Line::from(Span::styled(
                    self.sharing.as_deref().unwrap_or(&context_msg),
                    Style::default().fg(theme.text).add_modifier(Modifier::BOLD),
                ))]
            };
            let text_rows = body_lines.len() as u16;
            f.render_widget(
                Paragraph::new(body_lines).alignment(Alignment::Center),
                Rect::new(
                    rows[0].x,
                    rows[0].y,
                    rows[0].width,
                    text_rows.min(rows[0].height),
                ),
            );

            let btn_h = rows[0].height.saturating_sub(text_rows);
            if btn_h > 0 {
                let selected = self.cursor == 2;
                let base_label = if inner.width >= 38 {
                    "[B] Keep sharing in background"
                } else {
                    "[B] Keep sharing"
                };
                let label = if selected {
                    format!("▸ {base_label}")
                } else {
                    base_label.to_string()
                };
                let width = (label.chars().count() as u16 + 2).min(inner.width);
                self.sharing_rect = Rect::new(
                    inner.x + (inner.width - width) / 2,
                    rows[0].y + text_rows,
                    width,
                    btn_h,
                );
                let mut style = Style::default().fg(if selected {
                    theme.accent
                } else {
                    theme.text_dim
                });
                if selected {
                    style = style.add_modifier(Modifier::BOLD);
                }
                let mut button = Paragraph::new(label)
                    .alignment(Alignment::Center)
                    .style(style);
                if self.sharing_rect.height >= 3 {
                    button = button.block(
                        Block::default()
                            .borders(Borders::ALL)
                            .border_type(BorderType::Rounded)
                            .border_style(style),
                    );
                }
                f.render_widget(button, self.sharing_rect);
            }
        } else {
            let body = Paragraph::new(vec![
                Line::from(Span::styled(
                    context_msg,
                    Style::default().fg(context_color),
                )),
                Line::from(Span::styled(
                    "Are you sure you want to leave?",
                    Style::default().fg(theme.text).add_modifier(Modifier::BOLD),
                )),
            ])
            .alignment(Alignment::Center);
            f.render_widget(body, rows[0]);
        }

        let btn_cols = Layout::default()
            .direction(Direction::Horizontal)
            .constraints([Constraint::Percentage(50), Constraint::Percentage(50)])
            .split(rows[1]);

        let cancel_box = Rect::new(
            btn_cols[0].x.saturating_add(1),
            btn_cols[0].y,
            btn_cols[0].width.saturating_sub(2).max(1),
            btn_cols[0].height,
        );
        let exit_box = Rect::new(
            btn_cols[1].x.saturating_add(1),
            btn_cols[1].y,
            btn_cols[1].width.saturating_sub(2).max(1),
            btn_cols[1].height,
        );
        self.cancel_rect = cancel_box;
        self.exit_rect = exit_box;

        let cancel_selected = self.cursor == 0;
        let cancel_fg = if cancel_selected {
            theme.success
        } else {
            theme.text_dim
        };
        let cancel_style = if cancel_selected {
            Style::default().fg(cancel_fg).add_modifier(Modifier::BOLD)
        } else {
            Style::default().fg(cancel_fg)
        };
        let cancel_label = if cancel_selected {
            "▸ Cancel · Stay"
        } else {
            "Cancel · Stay"
        };
        let cancel_widget = Paragraph::new(Line::from(Span::styled(cancel_label, cancel_style)))
            .alignment(Alignment::Center)
            .block(
                Block::default()
                    .borders(Borders::ALL)
                    .border_type(BorderType::Rounded)
                    .border_style(Style::default().fg(cancel_fg)),
            );
        f.render_widget(cancel_widget, cancel_box);

        let exit_selected = self.cursor == 1;
        let exit_fg = if exit_selected {
            Color::LightRed
        } else {
            Color::Red
        };
        let exit_style = if exit_selected {
            Style::default().fg(exit_fg).add_modifier(Modifier::BOLD)
        } else {
            Style::default().fg(exit_fg)
        };
        let exit_label = if self.sharing.is_some() {
            if exit_selected {
                "▸ Stop sharing & quit (y)"
            } else {
                "Stop sharing & quit (y)"
            }
        } else if exit_selected {
            "▸ Exit Orchestria (y)"
        } else {
            "Exit Orchestria (y)"
        };
        let exit_widget = Paragraph::new(Line::from(Span::styled(exit_label, exit_style)))
            .alignment(Alignment::Center)
            .block(
                Block::default()
                    .borders(Borders::ALL)
                    .border_type(BorderType::Rounded)
                    .border_style(Style::default().fg(exit_fg)),
            );
        f.render_widget(exit_widget, exit_box);

        let hint = Paragraph::new(Line::from(Span::styled(
            if self.sharing.is_some() {
                "B Keep sharing · Y Stop & quit · Esc Stay"
            } else {
                "←/→ Switch · Enter Confirm · y Exit · n/Esc Stay"
            },
            Style::default().fg(theme.text_dim),
        )))
        .alignment(Alignment::Center);
        f.render_widget(hint, rows[2]);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ratatui::backend::TestBackend;
    use ratatui::Terminal;

    #[test]
    fn background_sharing_requires_an_explicit_choice() {
        let mut modal = ExitConfirmState::new();
        modal.open(ExitConfirmContext::default());
        assert_eq!(
            modal.handle_key(KeyCode::Char('b'), KeyModifiers::NONE),
            ExitConfirmAction::None
        );
        modal.sharing = Some("1 sending · 2 waiting".into());
        assert_eq!(
            modal.handle_key(KeyCode::Char('y'), KeyModifiers::NONE),
            ExitConfirmAction::ConfirmExit
        );
        assert!(!modal.keep_sharing);
        modal.open(ExitConfirmContext::default());
        modal.sharing = Some("1 sending · 2 waiting".into());
        assert_eq!(
            modal.handle_key(KeyCode::Char('b'), KeyModifiers::NONE),
            ExitConfirmAction::ConfirmExit
        );
        assert!(modal.keep_sharing);

        modal.open(ExitConfirmContext::default());
        assert!(!modal.keep_sharing);
        modal.sharing = Some("1 sending · 2 waiting".into());
        for height in [24u16, 8u16] {
            let mut terminal = Terminal::new(TestBackend::new(80, height)).unwrap();
            terminal
                .draw(|f| modal.render(f, f.area(), &ThemePalette::default()))
                .unwrap();
            assert!(
                modal.sharing_rect.width > 0 && modal.sharing_rect.height > 0,
                "Keep sharing button must stay visible and clickable at height {height}"
            );
        }
        let button = modal.sharing_rect;
        assert_eq!(
            modal.handle_mouse(button.x, button.y, MouseEventKind::Down(MouseButton::Left)),
            ExitConfirmAction::ConfirmExit
        );
        assert!(modal.keep_sharing);
    }

    #[test]
    fn test_v1_2_1_exit_modal_keyboard_navigation_and_actions() {
        let mut modal = ExitConfirmState::new();
        assert!(!modal.is_open);

        modal.open(ExitConfirmContext {
            audio_playing: true,
            active_downloads: 0,
            system_eq_active: true,
        });
        assert!(modal.is_open);
        assert_eq!(
            modal.cursor, 0,
            "Default selection must safely be Cancel · Stay"
        );

        // Esc / q / n cancel safely
        assert_eq!(
            modal.handle_key(KeyCode::Esc, KeyModifiers::NONE),
            ExitConfirmAction::Cancel
        );
        assert!(!modal.is_open);

        modal.open(ExitConfirmContext::default());
        assert_eq!(
            modal.handle_key(KeyCode::Char('n'), KeyModifiers::NONE),
            ExitConfirmAction::Cancel
        );

        // Right + Enter confirms exit
        modal.open(ExitConfirmContext::default());
        assert_eq!(
            modal.handle_key(KeyCode::Right, KeyModifiers::NONE),
            ExitConfirmAction::None
        );
        assert_eq!(modal.cursor, 1);
        assert_eq!(
            modal.handle_key(KeyCode::Enter, KeyModifiers::NONE),
            ExitConfirmAction::ConfirmExit
        );
        assert!(!modal.is_open);

        // Direct 'y' confirms exit immediately
        modal.open(ExitConfirmContext::default());
        assert_eq!(
            modal.handle_key(KeyCode::Char('y'), KeyModifiers::NONE),
            ExitConfirmAction::ConfirmExit
        );
    }

    #[test]
    fn test_v1_2_1_exit_modal_render_hitboxes_and_mouse_support() {
        let backend = TestBackend::new(100, 30);
        let mut terminal = Terminal::new(backend).unwrap();
        let theme = ThemePalette::default();
        let mut modal = ExitConfirmState::new();
        modal.open(ExitConfirmContext {
            audio_playing: false,
            active_downloads: 2,
            system_eq_active: false,
        });

        terminal
            .draw(|f| {
                modal.render(f, f.area(), &theme);
            })
            .unwrap();

        assert!(modal.modal_rect.width >= 34);
        assert!(modal.cancel_rect.width > 0 && modal.exit_rect.width > 0);

        // Hover over Exit button selects cursor=1
        let exit_x = modal.exit_rect.x + 1;
        let exit_y = modal.exit_rect.y + 1;
        assert_eq!(
            modal.handle_mouse(exit_x, exit_y, MouseEventKind::Moved),
            ExitConfirmAction::None
        );
        assert_eq!(modal.cursor, 1);

        // Left-click Cancel button cancels
        let cancel_x = modal.cancel_rect.x + 1;
        let cancel_y = modal.cancel_rect.y + 1;
        assert_eq!(
            modal.handle_mouse(cancel_x, cancel_y, MouseEventKind::Down(MouseButton::Left)),
            ExitConfirmAction::Cancel
        );
        assert!(!modal.is_open);

        // Left-click Exit button confirms exit
        modal.open(ExitConfirmContext::default());
        terminal
            .draw(|f| {
                modal.render(f, f.area(), &theme);
            })
            .unwrap();
        assert_eq!(
            modal.handle_mouse(exit_x, exit_y, MouseEventKind::Down(MouseButton::Left)),
            ExitConfirmAction::ConfirmExit
        );
        assert!(!modal.is_open);

        // Right-click anywhere cancels
        modal.open(ExitConfirmContext::default());
        assert_eq!(
            modal.handle_mouse(5, 5, MouseEventKind::Down(MouseButton::Right)),
            ExitConfirmAction::Cancel
        );
        assert!(!modal.is_open);
    }
}
