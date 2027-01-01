//! Audio Diagnostics & Recovery Details modal with bounded anonymized event ring
//! and one-click clipboard summary export.

use crossterm::event::{KeyCode, KeyEvent, MouseButton, MouseEvent, MouseEventKind};
use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, BorderType, Borders, Clear, Paragraph};
use ratatui::Frame;

use crate::dsp::streamer::buffering::BufferingMode;
use crate::dsp::streamer::recovery::CaptureStatus;
use crate::dsp::streamer::{monotonic_ms, EngineSnapshot};

use super::audio_settings_modal::{format_frames, format_khz};
use super::keybinds_modal::rect_contains;
use super::theme::ThemePalette;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AudioDiagnosticsAction {
    None,
    Close,
    CopySummary,
}

#[derive(Debug, Default)]
pub struct AudioDiagnosticsModal {
    pub is_open: bool,
    scroll: usize,
    modal_rect: Rect,
    btn_copy: Rect,
    btn_close: Rect,
}

impl AudioDiagnosticsModal {
    pub fn open(&mut self) {
        self.is_open = true;
        self.scroll = 0;
    }

    pub fn close(&mut self) {
        self.is_open = false;
        self.scroll = 0;
    }

    pub fn handle_key(&mut self, key: KeyEvent) -> AudioDiagnosticsAction {
        match key.code {
            KeyCode::Esc | KeyCode::Char('q') | KeyCode::Char('Q') | KeyCode::Enter => {
                self.close();
                AudioDiagnosticsAction::Close
            }
            KeyCode::Char('c') | KeyCode::Char('C') => AudioDiagnosticsAction::CopySummary,
            KeyCode::Up | KeyCode::Char('k') => {
                self.scroll = self.scroll.saturating_sub(1);
                AudioDiagnosticsAction::None
            }
            KeyCode::Down | KeyCode::Char('j') => {
                self.scroll = self.scroll.saturating_add(1);
                AudioDiagnosticsAction::None
            }
            KeyCode::PageUp => {
                self.scroll = self.scroll.saturating_sub(5);
                AudioDiagnosticsAction::None
            }
            KeyCode::PageDown => {
                self.scroll = self.scroll.saturating_add(5);
                AudioDiagnosticsAction::None
            }
            _ => AudioDiagnosticsAction::None,
        }
    }

    pub fn handle_mouse(&mut self, mouse: MouseEvent) -> AudioDiagnosticsAction {
        let col = mouse.column;
        let row = mouse.row;
        match mouse.kind {
            MouseEventKind::Down(MouseButton::Left) => {
                if rect_contains(self.btn_copy, col, row) {
                    AudioDiagnosticsAction::CopySummary
                } else if rect_contains(self.btn_close, col, row)
                    || !rect_contains(self.modal_rect, col, row)
                {
                    self.close();
                    AudioDiagnosticsAction::Close
                } else {
                    AudioDiagnosticsAction::None
                }
            }
            MouseEventKind::Down(MouseButton::Right) => {
                self.close();
                AudioDiagnosticsAction::Close
            }
            MouseEventKind::ScrollUp => {
                self.scroll = self.scroll.saturating_sub(1);
                AudioDiagnosticsAction::None
            }
            MouseEventKind::ScrollDown => {
                self.scroll = self.scroll.saturating_add(1);
                AudioDiagnosticsAction::None
            }
            _ => AudioDiagnosticsAction::None,
        }
    }

    pub fn render(
        &mut self,
        f: &mut Frame,
        area: Rect,
        theme: &ThemePalette,
        snap: &EngineSnapshot,
    ) {
        let w = area.width.saturating_sub(4).clamp(48, 72).min(area.width);
        let h = area.height.saturating_sub(2).clamp(15, 22).min(area.height);
        let x = area.x + area.width.saturating_sub(w) / 2;
        let y = area.y + area.height.saturating_sub(h) / 2;
        let modal = Rect::new(x, y, w, h);
        self.modal_rect = modal;
        self.btn_copy = Rect::default();
        self.btn_close = Rect::default();
        if modal.width < 4 || modal.height < 4 {
            return;
        }

        f.render_widget(Clear, modal);
        let block = Block::default()
            .title(" Audio Diagnostics & Recovery Details ")
            .borders(Borders::ALL)
            .border_type(BorderType::Rounded)
            .border_style(Style::default().fg(theme.primary));
        let inner = block.inner(modal);
        f.render_widget(block, modal);
        if inner.width < 24 || inner.height < 10 {
            return;
        }

        let pin_lbl = if snap.user_pinned_output {
            "Pinned"
        } else {
            "Auto-Pick"
        };
        let cap_lbl = match &snap.capture_status {
            CaptureStatus::Inactive => "App Only (Inactive)".to_string(),
            CaptureStatus::Active(k) => format!("Active ({})", k.label()),
            CaptureStatus::FallbackAppOnly(r) => format!("Fallback App Only ({})", r),
        };
        let buf_lbl = match snap.policy.mode {
            BufferingMode::Automatic => format!(
                "Automatic · {} · Req {}f / Eff {}f",
                snap.policy.preference.label(),
                format_frames(snap.requested_frames),
                format_frames(snap.effective_frames)
            ),
            BufferingMode::Manual => format!(
                "Manual · Req {}f / Eff {}f",
                format_frames(snap.requested_frames),
                format_frames(snap.effective_frames)
            ),
        };
        let cb_age = match snap.last_callback_age_ms {
            Some(ms) => format!("last {} ms ago", ms),
            None => "no callback yet".to_string(),
        };
        let hw_lbl = if snap.observed_hw_frames > 0 {
            format!("Observed {}f", format_frames(snap.observed_hw_frames))
        } else {
            "Observed unknown".to_string()
        };
        let rec_lbl = if snap.is_quarantined {
            format!(
                "Quarantined hung open · {}/{} attempts",
                snap.recovery_attempts_used, snap.recovery_max_attempts
            )
        } else if let Some(ref err) = snap.actionable_error {
            format!(
                "{} · {}/{} · {}",
                snap.phase.label(),
                snap.recovery_attempts_used,
                snap.recovery_max_attempts,
                err.summary()
            )
        } else {
            format!(
                "Idle · {}/{} attempts · {}",
                snap.recovery_attempts_used,
                snap.recovery_max_attempts,
                if snap.game_mode_active {
                    "Game Mode overlay ON"
                } else {
                    "Healthy"
                }
            )
        };

        let mut lines: Vec<Line> = vec![
            kv_line(
                " Engine      ",
                format!(
                    "{} · Gen #{} · {}",
                    snap.phase.label(),
                    snap.generation,
                    snap.backend_label()
                ),
                theme.text,
                theme,
            ),
            kv_line(
                " Output      ",
                format!(
                    "{} ({}) · {} kHz out / {} kHz in",
                    snap.active_output_name,
                    pin_lbl,
                    format_khz(snap.output_sample_rate),
                    format_khz(snap.input_sample_rate)
                ),
                theme.accent,
                theme,
            ),
            kv_line(
                " Capture     ",
                format!(
                    "{} · IPC {}",
                    cap_lbl,
                    if snap.ipc_ok { "OK" } else { "Failed" }
                ),
                theme.text,
                theme,
            ),
            kv_line(" Buffering   ", buf_lbl, theme.secondary, theme),
            kv_line(
                " Callbacks   ",
                format!("{} · {} · {} misses", hw_lbl, cb_age, snap.callback_misses),
                theme.text,
                theme,
            ),
            kv_line(
                " Counters    ",
                format!(
                    "Underruns {} (10s: {}) · Overflows {} · Drops {}",
                    snap.underruns_total,
                    snap.underruns_10s,
                    snap.overflows_total,
                    snap.dropped_frames
                ),
                theme.text,
                theme,
            ),
            kv_line(
                " Recovery    ",
                rec_lbl,
                if snap.actionable_error.is_some() {
                    theme.warning
                } else {
                    theme.success
                },
                theme,
            ),
            Line::from(""),
            Line::from(Span::styled(
                " Recent Events (anonymized, bounded)",
                Style::default()
                    .fg(theme.text_dim)
                    .add_modifier(Modifier::BOLD),
            )),
        ];

        let footer_idx = inner.height.saturating_sub(1) as usize;
        let max_event_rows = footer_idx.saturating_sub(lines.len());
        let now_mono = monotonic_ms();
        let rev_events: Vec<_> = snap.recent_events.iter().rev().collect();
        let max_scroll = rev_events.len().saturating_sub(max_event_rows);
        self.scroll = self.scroll.min(max_scroll);

        if rev_events.is_empty() {
            lines.push(Line::from(Span::styled(
                "  (No transitions recorded yet)",
                Style::default().fg(theme.text_dim),
            )));
        } else {
            for ev in rev_events.iter().skip(self.scroll).take(max_event_rows) {
                let ago_s = now_mono.saturating_sub(ev.mono_ms) / 1000;
                let ago = if ago_s >= 60 {
                    format!("-{}m{:02}s", ago_s / 60, ago_s % 60)
                } else {
                    format!("-{}s", ago_s)
                };
                lines.push(Line::from(vec![
                    Span::styled(
                        format!("  {:>6}  ", ago),
                        Style::default().fg(theme.text_dim),
                    ),
                    Span::styled(format!("{} ", ev.kind), Style::default().fg(theme.primary)),
                    Span::styled(ev.detail.clone(), Style::default().fg(theme.text)),
                ]));
            }
        }

        while lines.len() < footer_idx {
            lines.push(Line::from(""));
        }
        lines.truncate(footer_idx);

        let btn_y = inner.y.saturating_add(footer_idx as u16);
        let copy_lbl = "[ Copy Summary ]";
        let close_lbl = "[ Close (Esc) ]";
        let gap = (inner.width as usize).saturating_sub(1 + copy_lbl.len() + close_lbl.len() + 1);
        let copy_x = inner.x.saturating_add(1);
        let close_x = copy_x.saturating_add((copy_lbl.len() + gap) as u16);
        self.btn_copy = Rect::new(copy_x, btn_y, copy_lbl.len() as u16, 1);
        self.btn_close = Rect::new(close_x, btn_y, close_lbl.len() as u16, 1);

        lines.push(Line::from(vec![
            Span::raw(" "),
            Span::styled(
                copy_lbl,
                Style::default()
                    .fg(theme.accent)
                    .add_modifier(Modifier::BOLD),
            ),
            Span::raw(" ".repeat(gap)),
            Span::styled(
                close_lbl,
                Style::default()
                    .fg(theme.primary)
                    .add_modifier(Modifier::BOLD),
            ),
        ]));

        f.render_widget(Paragraph::new(lines), inner);
    }
}

fn kv_line<'a>(
    key: &'static str,
    val: String,
    val_col: ratatui::style::Color,
    theme: &ThemePalette,
) -> Line<'a> {
    Line::from(vec![
        Span::styled(key, Style::default().fg(theme.text_dim)),
        Span::styled(val, Style::default().fg(val_col)),
    ])
}
