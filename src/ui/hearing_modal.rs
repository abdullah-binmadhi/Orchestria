//! Compact Hearing Safety & Listening Comfort popup modal.
//!
//! Plain-English, zero-jargon UI with full keyboard and mouse click support.
//! Strict transparency invariant: `Color::Reset` background and zero `Modifier::UNDERLINED`.

use crossterm::event::{KeyCode, MouseButton, MouseEventKind};
use ratatui::layout::{Constraint, Direction, Layout, Rect};
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, BorderType, Borders, Clear, Paragraph};
use ratatui::Frame;

use crate::dsp::hearing_safety::{
    GearDriveProfile, HearingLevelZone, HearingSafetyTracker, SAFE_LIMIT_PRESETS,
};
use crate::ui::keybinds_modal::rect_contains;
use crate::ui::theme::ThemePalette;

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum HearingModalAction {
    None,
    Close,
    SetSafeLimit(u8),
    AdjustSafeLimit(i8),
    SetGearDrive(GearDriveProfile),
    CalibrateNormal70Db,
    AdjustOffset(f32),
    ResetOffset,
    ToggleCrossTabWarn,
    ToggleDigitalView,
    LowerToSafe,
}

#[derive(Debug, Clone, Default)]
pub struct HearingModalHitboxes {
    pub modal_rect: Rect,
    pub limit_pills: [(u8, Rect); 5],
    pub btn_limit_minus: Rect,
    pub btn_limit_plus: Rect,
    pub drive_rows: [(GearDriveProfile, Rect); 4],
    pub btn_calibrate_70: Rect,
    pub btn_offset_minus: Rect,
    pub btn_offset_plus: Rect,
    pub btn_offset_reset: Rect,
    pub btn_toggle_cross_tab: Rect,
    pub btn_toggle_view: Rect,
    pub btn_lower_to_safe: Rect,
    pub btn_close: Rect,
}

#[derive(Debug, Clone)]
pub struct HearingSafetyModal {
    pub is_open: bool,
    pub selected_row: usize,
    pub feedback_msg: Option<String>,
    pub hitboxes: HearingModalHitboxes,
}

impl Default for HearingSafetyModal {
    fn default() -> Self {
        Self::new()
    }
}

impl HearingSafetyModal {
    pub fn new() -> Self {
        Self {
            is_open: false,
            selected_row: 0,
            feedback_msg: None,
            hitboxes: HearingModalHitboxes::default(),
        }
    }

    pub fn open(&mut self) {
        self.is_open = true;
        self.feedback_msg = None;
    }

    pub fn close(&mut self) {
        self.is_open = false;
        self.feedback_msg = None;
    }

    pub fn handle_key(&mut self, code: KeyCode) -> HearingModalAction {
        match code {
            KeyCode::Esc
            | KeyCode::Char('h')
            | KeyCode::Char('H')
            | KeyCode::Char('q')
            | KeyCode::Char('Q') => {
                self.close();
                HearingModalAction::Close
            }
            KeyCode::Up | KeyCode::Char('k') => {
                self.selected_row = if self.selected_row == 0 {
                    4
                } else {
                    self.selected_row - 1
                };
                HearingModalAction::None
            }
            KeyCode::Down | KeyCode::Char('j') | KeyCode::Tab => {
                self.selected_row = (self.selected_row + 1) % 5;
                HearingModalAction::None
            }
            KeyCode::Left | KeyCode::Char('-') => match self.selected_row {
                0 => HearingModalAction::AdjustSafeLimit(-1),
                2 => HearingModalAction::AdjustOffset(-1.0),
                _ => HearingModalAction::None,
            },
            KeyCode::Right | KeyCode::Char('+') | KeyCode::Char('=') => match self.selected_row {
                0 => HearingModalAction::AdjustSafeLimit(1),
                2 => HearingModalAction::AdjustOffset(1.0),
                _ => HearingModalAction::None,
            },
            KeyCode::Char('1') => HearingModalAction::SetSafeLimit(SAFE_LIMIT_PRESETS[0]),
            KeyCode::Char('2') => HearingModalAction::SetSafeLimit(SAFE_LIMIT_PRESETS[1]),
            KeyCode::Char('3') => HearingModalAction::SetSafeLimit(SAFE_LIMIT_PRESETS[2]),
            KeyCode::Char('4') => HearingModalAction::SetSafeLimit(SAFE_LIMIT_PRESETS[3]),
            KeyCode::Char('5') => HearingModalAction::SetSafeLimit(SAFE_LIMIT_PRESETS[4]),
            KeyCode::Char('l') | KeyCode::Char('L') => HearingModalAction::LowerToSafe,
            KeyCode::Char('c') | KeyCode::Char('C') => HearingModalAction::CalibrateNormal70Db,
            KeyCode::Char('r') | KeyCode::Char('R') => HearingModalAction::ResetOffset,
            KeyCode::Char('v') | KeyCode::Char('V') => HearingModalAction::ToggleDigitalView,
            KeyCode::Enter | KeyCode::Char(' ') => match self.selected_row {
                2 => HearingModalAction::CalibrateNormal70Db,
                3 => HearingModalAction::ToggleCrossTabWarn,
                4 => HearingModalAction::ToggleDigitalView,
                _ => HearingModalAction::None,
            },
            _ => HearingModalAction::None,
        }
    }

    pub fn handle_mouse(&mut self, col: u16, row: u16, kind: MouseEventKind) -> HearingModalAction {
        let hb = self.hitboxes.clone();
        match kind {
            MouseEventKind::ScrollUp => HearingModalAction::AdjustSafeLimit(1),
            MouseEventKind::ScrollDown => HearingModalAction::AdjustSafeLimit(-1),
            MouseEventKind::Down(MouseButton::Right) => {
                self.close();
                HearingModalAction::Close
            }
            MouseEventKind::Down(MouseButton::Left) => {
                if !rect_contains(hb.modal_rect, col, row) || rect_contains(hb.btn_close, col, row)
                {
                    self.close();
                    return HearingModalAction::Close;
                }
                if rect_contains(hb.btn_lower_to_safe, col, row) {
                    return HearingModalAction::LowerToSafe;
                }
                for (val, rect) in hb.limit_pills {
                    if rect_contains(rect, col, row) {
                        self.selected_row = 0;
                        return HearingModalAction::SetSafeLimit(val);
                    }
                }
                if rect_contains(hb.btn_limit_minus, col, row) {
                    self.selected_row = 0;
                    return HearingModalAction::AdjustSafeLimit(-1);
                }
                if rect_contains(hb.btn_limit_plus, col, row) {
                    self.selected_row = 0;
                    return HearingModalAction::AdjustSafeLimit(1);
                }
                for (prof, rect) in hb.drive_rows {
                    if rect_contains(rect, col, row) {
                        self.selected_row = 1;
                        return HearingModalAction::SetGearDrive(prof);
                    }
                }
                if rect_contains(hb.btn_calibrate_70, col, row) {
                    self.selected_row = 2;
                    return HearingModalAction::CalibrateNormal70Db;
                }
                if rect_contains(hb.btn_offset_minus, col, row) {
                    self.selected_row = 2;
                    return HearingModalAction::AdjustOffset(-1.0);
                }
                if rect_contains(hb.btn_offset_plus, col, row) {
                    self.selected_row = 2;
                    return HearingModalAction::AdjustOffset(1.0);
                }
                if rect_contains(hb.btn_offset_reset, col, row) {
                    self.selected_row = 2;
                    return HearingModalAction::ResetOffset;
                }
                if rect_contains(hb.btn_toggle_cross_tab, col, row) {
                    self.selected_row = 3;
                    return HearingModalAction::ToggleCrossTabWarn;
                }
                if rect_contains(hb.btn_toggle_view, col, row) {
                    self.selected_row = 4;
                    return HearingModalAction::ToggleDigitalView;
                }
                HearingModalAction::None
            }
            _ => HearingModalAction::None,
        }
    }

    pub fn render(
        &mut self,
        f: &mut Frame,
        area: Rect,
        theme: &ThemePalette,
        tracker: &HearingSafetyTracker,
        device_name: &str,
        gear_profile: &crate::dsp::enhancer::AcousticGearProfile,
        os_volume_scalar: f32,
    ) {
        self.hitboxes = HearingModalHitboxes::default();

        let width = area.width.saturating_sub(4).clamp(44, 78);
        let height = area.height.saturating_sub(2).clamp(18, 22);
        let x = area.x + area.width.saturating_sub(width) / 2;
        let y = area.y + area.height.saturating_sub(height) / 2;
        let modal = Rect::new(x, y, width, height);
        self.hitboxes.modal_rect = modal;

        f.render_widget(Clear, modal);
        let block = Block::default()
            .title(" LISTENING LEVEL ESTIMATE & COMFORT ")
            .borders(Borders::ALL)
            .border_type(BorderType::Rounded)
            .border_style(Style::default().fg(match tracker.zone {
                HearingLevelZone::TooLoud => theme.error,
                HearingLevelZone::GettingLoud => theme.warning,
                _ => theme.primary,
            }));
        let inner = block.inner(modal);
        f.render_widget(block, modal);

        let rows = Layout::default()
            .direction(Direction::Vertical)
            .constraints([
                Constraint::Length(3), // Output + current estimate + optional Lower volume button
                Constraint::Length(3), // 1. Safe Limit
                Constraint::Length(5), // 2. Gear Power (4 rows)
                Constraint::Length(3), // 3. Optional 1-Click Ear Match
                Constraint::Length(2), // 4. Preferences (cross-tab warn + view toggle)
                Constraint::Min(1),    // Feedback / Footer
            ])
            .split(inner);

        let active_cal = tracker.active_calibration(device_name, gear_profile);
        let vol_pct = (os_volume_scalar.clamp(0.0, 1.5) * 100.0).round() as usize;
        let (lvl_text, lvl_color) = match tracker.smoothed_spl_db {
            Some(spl) => (
                format!("~{:.0} dB est. ({})", spl.round(), tracker.zone.label()),
                match tracker.zone {
                    HearingLevelZone::TooLoud => theme.error,
                    HearingLevelZone::GettingLoud => theme.warning,
                    _ => theme.success,
                },
            ),
            None => ("Quiet (play music to estimate)".to_string(), theme.text_dim),
        };

        let close_lbl = "[ Close ]";
        let close_w = close_lbl.chars().count() as u16;
        let close_x = rows[0].x + rows[0].width.saturating_sub(close_w + 1);
        self.hitboxes.btn_close = Rect::new(close_x, rows[0].y, close_w, 1);

        let dev_max = rows[0].width.saturating_sub(28).max(12) as usize;
        let dev_friendly = super::app::friendly_device_name(device_name);
        let dev_short: String = if dev_friendly.chars().count() > dev_max {
            format!(
                "{}…",
                dev_friendly
                    .chars()
                    .take(dev_max.saturating_sub(1))
                    .collect::<String>()
            )
        } else {
            dev_friendly
        };
        let mut status_spans = vec![
            Span::styled("  Estimated Level: ", Style::default().fg(theme.text_dim)),
            Span::styled(
                lvl_text,
                Style::default().fg(lvl_color).add_modifier(Modifier::BOLD),
            ),
            Span::styled(
                format!("  ·  Vol {}%", vol_pct),
                Style::default().fg(theme.text_dim),
            ),
        ];

        let over_limit = tracker.excess_db() > 0.5 && tracker.smoothed_spl_db.is_some();
        if over_limit {
            let lower_lbl = "[ Lower volume ]";
            let lw = lower_lbl.chars().count() as u16;
            let used_w: u16 = status_spans
                .iter()
                .map(|s| s.content.chars().count() as u16)
                .sum();
            if used_w + 2 + lw < rows[0].width {
                let lx = rows[0].x + used_w + 2;
                self.hitboxes.btn_lower_to_safe = Rect::new(lx, rows[0].y + 1, lw, 1);
                status_spans.push(Span::raw("  "));
                status_spans.push(Span::styled(
                    lower_lbl,
                    Style::default()
                        .fg(theme.accent)
                        .add_modifier(Modifier::BOLD),
                ));
            }
        }

        let top_gap = close_x.saturating_sub(rows[0].x + 17 + dev_short.chars().count() as u16);
        let cal_tag = if active_cal.is_calibrated() {
            format!("Calibrated {:+.0} dB", active_cal.personal_offset_db)
        } else {
            "Uncalibrated · estimated".to_string()
        };
        let assumption_note = format!(
            "  {} · {} ({:.0} dB SPL @ 0 LUFS, 100% OS vol)",
            cal_tag,
            active_cal.drive_profile.short_label(),
            active_cal.drive_profile.full_scale_spl_db(),
        );
        let top_lines = vec![
            Line::from(vec![
                Span::styled("  Active Output : ", Style::default().fg(theme.text_dim)),
                Span::styled(
                    dev_short,
                    Style::default()
                        .fg(theme.accent)
                        .add_modifier(Modifier::BOLD),
                ),
                Span::raw(" ".repeat(top_gap as usize)),
                Span::styled(close_lbl, Style::default().fg(theme.text_dim)),
            ]),
            Line::from(status_spans),
            Line::from(Span::styled(
                assumption_note,
                Style::default().fg(theme.text_dim),
            )),
        ];
        f.render_widget(Paragraph::new(top_lines), rows[0]);

        // 1. Safe Limit
        let limit_val = tracker.config.safe_limit_db;
        let sec1_color = if self.selected_row == 0 {
            theme.accent
        } else {
            theme.secondary
        };
        let mut pill_spans = vec![Span::raw("  ")];
        let mut px = rows[1].x + 2;
        for (idx, &val) in SAFE_LIMIT_PRESETS.iter().enumerate() {
            let lbl = if val == 75 {
                if limit_val == val {
                    format!("[* {} dB Default]", val)
                } else {
                    format!("[ {} dB Default ]", val)
                }
            } else if val == 70 {
                if limit_val == val {
                    format!("[* {} dB Gentle]", val)
                } else {
                    format!("[ {} dB Gentle ]", val)
                }
            } else if limit_val == val {
                format!("[* {} dB]", val)
            } else {
                format!("[ {} dB ]", val)
            };
            let w = lbl.chars().count() as u16;
            self.hitboxes.limit_pills[idx] = (val, Rect::new(px, rows[1].y + 1, w, 1));
            pill_spans.push(Span::styled(
                lbl,
                if limit_val == val {
                    Style::default()
                        .fg(theme.success)
                        .add_modifier(Modifier::BOLD)
                } else {
                    Style::default().fg(theme.text_dim)
                },
            ));
            pill_spans.push(Span::raw(" "));
            px = px.saturating_add(w + 1);
        }

        let minus_lbl = "[ -1 ]";
        let plus_lbl = "[ +1 ]";
        let cur_lbl = format!("  {} dB ", limit_val);
        let fx = rows[1].x + 14;
        self.hitboxes.btn_limit_minus = Rect::new(fx, rows[1].y + 2, minus_lbl.len() as u16, 1);
        self.hitboxes.btn_limit_plus = Rect::new(
            fx + minus_lbl.len() as u16 + cur_lbl.len() as u16,
            rows[1].y + 2,
            plus_lbl.len() as u16,
            1,
        );

        let sec1 = vec![
            Line::from(Span::styled(
                "  1. COMFORT TARGET (estimated dB SPL — advisory only)",
                Style::default().fg(sec1_color).add_modifier(Modifier::BOLD),
            )),
            Line::from(pill_spans),
            Line::from(vec![
                Span::styled("  Fine-tune:  ", Style::default().fg(theme.text_dim)),
                Span::styled(
                    minus_lbl,
                    Style::default()
                        .fg(theme.primary)
                        .add_modifier(Modifier::BOLD),
                ),
                Span::styled(
                    cur_lbl,
                    Style::default().fg(theme.text).add_modifier(Modifier::BOLD),
                ),
                Span::styled(
                    plus_lbl,
                    Style::default()
                        .fg(theme.primary)
                        .add_modifier(Modifier::BOLD),
                ),
                Span::styled("   (65 - 95 dB)", Style::default().fg(theme.text_dim)),
            ]),
        ];
        f.render_widget(Paragraph::new(sec1), rows[1]);

        // 2. Gear Power (saved per device)
        let sec2_color = if self.selected_row == 1 {
            theme.accent
        } else {
            theme.secondary
        };
        let mut sec2 = vec![Line::from(Span::styled(
            "  2. YOUR GEAR POWER (saved separately for this device)",
            Style::default().fg(sec2_color).add_modifier(Modifier::BOLD),
        ))];
        for (idx, prof) in GearDriveProfile::ALL.iter().enumerate() {
            let selected = active_cal.drive_profile == *prof;
            let ry = rows[2].y + 1 + idx as u16;
            self.hitboxes.drive_rows[idx] = (
                *prof,
                Rect::new(rows[2].x + 2, ry, rows[2].width.saturating_sub(4), 1),
            );
            let radio = if selected { "> [*]" } else { "  [ ]" };
            sec2.push(Line::from(vec![
                Span::raw("  "),
                Span::styled(
                    format!("{} {:<14} ", radio, prof.label()),
                    if selected {
                        Style::default()
                            .fg(theme.success)
                            .add_modifier(Modifier::BOLD)
                    } else {
                        Style::default().fg(theme.text)
                    },
                ),
                Span::styled(prof.description(), Style::default().fg(theme.text_dim)),
            ]));
        }
        f.render_widget(Paragraph::new(sec2), rows[2]);

        // 3. Optional 1-click ear match
        let sec3_color = if self.selected_row == 2 {
            theme.accent
        } else {
            theme.secondary
        };
        let cal_lbl = "[ This Feels Normal (~70 dB) ]";
        let off_str = format!("  Offset: {:+.0} dB  ", active_cal.personal_offset_db);
        let om_lbl = "[ -1 ]";
        let op_lbl = "[ +1 ]";
        let rst_lbl = "[ Reset ]";
        let mut ox = rows[3].x + 2;
        let oy = rows[3].y + 2;
        self.hitboxes.btn_calibrate_70 = Rect::new(ox, oy, cal_lbl.len() as u16, 1);
        ox = ox.saturating_add(cal_lbl.len() as u16 + off_str.len() as u16);
        self.hitboxes.btn_offset_minus = Rect::new(ox, oy, om_lbl.len() as u16, 1);
        ox = ox.saturating_add(om_lbl.len() as u16 + 1);
        self.hitboxes.btn_offset_plus = Rect::new(ox, oy, op_lbl.len() as u16, 1);
        ox = ox.saturating_add(op_lbl.len() as u16 + 2);
        self.hitboxes.btn_offset_reset = Rect::new(ox, oy, rst_lbl.len() as u16, 1);

        let sec3 = vec![
            Line::from(Span::styled(
                "  3. OPTIONAL 1-CLICK EAR MATCH (great for external amps)",
                Style::default().fg(sec3_color).add_modifier(Modifier::BOLD),
            )),
            Line::from(Span::styled(
                "  Play a normal song at your comfortable volume, then click:",
                Style::default().fg(theme.text_dim),
            )),
            Line::from(vec![
                Span::raw("  "),
                Span::styled(
                    cal_lbl,
                    Style::default()
                        .fg(theme.accent)
                        .add_modifier(Modifier::BOLD),
                ),
                Span::styled(off_str, Style::default().fg(theme.text)),
                Span::styled(
                    om_lbl,
                    Style::default()
                        .fg(theme.primary)
                        .add_modifier(Modifier::BOLD),
                ),
                Span::raw(" "),
                Span::styled(
                    op_lbl,
                    Style::default()
                        .fg(theme.primary)
                        .add_modifier(Modifier::BOLD),
                ),
                Span::raw("  "),
                Span::styled(rst_lbl, Style::default().fg(theme.text_dim)),
            ]),
        ];
        f.render_widget(Paragraph::new(sec3), rows[3]);

        // 4. Preferences
        let warn_mark = if tracker.config.warn_across_tabs {
            "[*]"
        } else {
            "[ ]"
        };
        let warn_lbl = format!(
            "{} Show calm warning in bottom bar on other tabs",
            warn_mark
        );
        self.hitboxes.btn_toggle_cross_tab =
            Rect::new(rows[4].x + 2, rows[4].y, warn_lbl.len() as u16, 1);

        let view_lbl = if tracker.config.show_digital_view {
            "[ View: Digital dB (click for Level Estimate) ]"
        } else {
            "[ View: Level Estimate (click for Digital dB) ]"
        };
        self.hitboxes.btn_toggle_view =
            Rect::new(rows[4].x + 2, rows[4].y + 1, view_lbl.len() as u16, 1);

        let sec4 = vec![
            Line::from(vec![
                Span::raw("  "),
                Span::styled(
                    warn_lbl,
                    Style::default().fg(if self.selected_row == 3 {
                        theme.accent
                    } else {
                        theme.text
                    }),
                ),
            ]),
            Line::from(vec![
                Span::raw("  "),
                Span::styled(
                    view_lbl,
                    Style::default().fg(if self.selected_row == 4 {
                        theme.accent
                    } else {
                        theme.secondary
                    }),
                ),
            ]),
        ];
        f.render_widget(Paragraph::new(sec4), rows[4]);

        // Footer / Feedback
        let footer = if let Some(ref msg) = self.feedback_msg {
            Line::from(vec![
                Span::raw("  "),
                Span::styled(
                    msg.clone(),
                    Style::default()
                        .fg(theme.success)
                        .add_modifier(Modifier::BOLD),
                ),
            ])
        } else {
            Line::from(vec![
                Span::raw("  "),
                Span::styled(
                    "Click any option · [Up/Down] Select · [Left/Right] Adjust · [L] Lower volume · [Esc] Done",
                    Style::default().fg(theme.text_dim),
                ),
            ])
        };
        f.render_widget(Paragraph::new(vec![footer]), rows[5]);
    }
}
