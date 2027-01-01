//! Advanced Audio Settings modal for Automatic/Manual buffering, latency preference,
//! and resampling selection. Draft edits stay local until the user explicitly chooses Apply.

use crossterm::event::{KeyCode, KeyEvent, MouseButton, MouseEvent, MouseEventKind};
use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, BorderType, Borders, Clear, Paragraph};
use ratatui::Frame;

use crate::dsp::servo::ResamplingMode;
use crate::dsp::streamer::buffering::{
    resolve_policy_target, scaled_ladder, BufferingMode, BufferingPolicy, BufferingPreference,
    RouteConstraints, BUFFERING_SCHEMA_VERSION,
};
use crate::dsp::streamer::EngineSnapshot;

use super::keybinds_modal::rect_contains;
use super::theme::ThemePalette;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Field {
    Mode,
    PreferenceOrManual,
    Resampling,
    RestoreDefaults,
    Details,
    Cancel,
    Apply,
}

const FIELDS: [Field; 7] = [
    Field::Mode,
    Field::PreferenceOrManual,
    Field::Resampling,
    Field::RestoreDefaults,
    Field::Details,
    Field::Cancel,
    Field::Apply,
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Hit {
    Field(Field),
    Choice(usize),
}

/// Action returned by [`AudioSettingsModal`] to the parent `App`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AudioSettingsAction {
    None,
    Cancel,
    OpenDetails,
    Apply {
        dialog_id: u64,
        policy: BufferingPolicy,
        restore_defaults_cleared_hints: bool,
    },
}

/// Interactive draft editor for audio buffering and resampling settings.
pub struct AudioSettingsModal {
    pub dialog_id: u64,
    pub draft: BufferingPolicy,
    saved: BufferingPolicy,
    restore_defaults_pending: bool,
    focus: Field,
    dropdown: Option<usize>,
    pub pending_submit: bool,
    pub error: Option<String>,
    pub route_changed_notice: Option<String>,
    last_device: String,
    last_input_sr: u32,
    last_output_sr: u32,
    modal_rect: Rect,
    hits: Vec<(Rect, Hit)>,
}

impl AudioSettingsModal {
    pub fn new(dialog_id: u64, snapshot: &EngineSnapshot) -> Self {
        Self {
            dialog_id,
            draft: snapshot.policy,
            saved: snapshot.policy,
            restore_defaults_pending: false,
            focus: Field::Mode,
            dropdown: None,
            pending_submit: false,
            error: snapshot.storage_warning.clone(),
            route_changed_notice: None,
            last_device: snapshot.active_output_name.clone(),
            last_input_sr: snapshot.input_sample_rate,
            last_output_sr: snapshot.output_sample_rate,
            modal_rect: Rect::default(),
            hits: Vec::new(),
        }
    }

    /// Synchronizes live route/sample-rate metadata while the dialog is open.
    /// If output device or sample rate changes mid-edit, flags a review notice before Apply.
    pub fn sync_snapshot(&mut self, snapshot: &EngineSnapshot) {
        if snapshot.active_output_name != self.last_device
            || snapshot.input_sample_rate != self.last_input_sr
            || snapshot.output_sample_rate != self.last_output_sr
        {
            self.last_device = snapshot.active_output_name.clone();
            self.last_input_sr = snapshot.input_sample_rate;
            self.last_output_sr = snapshot.output_sample_rate;
            self.route_changed_notice = Some(format!(
                "Route updated ({} · {} kHz) — review values before Apply.",
                snapshot.active_output_name,
                format_khz(snapshot.output_sample_rate)
            ));
        }
    }

    fn manual_steps(&self, snapshot: &EngineSnapshot) -> Vec<usize> {
        let steps = scaled_ladder(snapshot.input_sample_rate, 32_768);
        if steps.is_empty() {
            vec![256, 512, 1024, 2048, 4096]
        } else {
            steps
        }
    }

    fn choices_for_focus(&self, snapshot: &EngineSnapshot) -> Vec<String> {
        match self.focus {
            Field::Mode => vec!["Automatic".to_string(), "Manual".to_string()],
            Field::PreferenceOrManual => match self.draft.mode {
                BufferingMode::Automatic => BufferingPreference::ALL
                    .iter()
                    .map(|p| p.detail_label().to_string())
                    .collect(),
                BufferingMode::Manual => {
                    let sr = snapshot.input_sample_rate.max(8_000) as f32;
                    let khz = format_khz(snapshot.input_sample_rate);
                    self.manual_steps(snapshot)
                        .into_iter()
                        .map(|f| {
                            format!(
                                "{}f · {:.1} ms at {} kHz",
                                format_frames(f),
                                f as f32 * 1000.0 / sr,
                                khz
                            )
                        })
                        .collect()
                }
            },
            Field::Resampling => vec![
                "High Precision (Sinc)".to_string(),
                "Fast Low-Latency (Hermite)".to_string(),
            ],
            _ => Vec::new(),
        }
    }

    fn current_choice_index(&self, snapshot: &EngineSnapshot) -> usize {
        match self.focus {
            Field::Mode => match self.draft.mode {
                BufferingMode::Automatic => 0,
                BufferingMode::Manual => 1,
            },
            Field::PreferenceOrManual => match self.draft.mode {
                BufferingMode::Automatic => BufferingPreference::ALL
                    .iter()
                    .position(|&p| p == self.draft.preference)
                    .unwrap_or(1),
                BufferingMode::Manual => {
                    let steps = self.manual_steps(snapshot);
                    steps
                        .iter()
                        .enumerate()
                        .min_by_key(|(_, &f)| f.abs_diff(self.draft.manual_frames))
                        .map(|(i, _)| i)
                        .unwrap_or(0)
                }
            },
            Field::Resampling => match self.draft.resampling {
                ResamplingMode::AudiophileSinc => 0,
                ResamplingMode::FastHermite => 1,
            },
            _ => 0,
        }
    }

    fn apply_choice(&mut self, index: usize, snapshot: &EngineSnapshot) {
        self.dropdown = None;
        self.restore_defaults_pending = false;
        self.route_changed_notice = None;
        self.error = None;
        match self.focus {
            Field::Mode => {
                self.draft.mode = if index == 0 {
                    BufferingMode::Automatic
                } else {
                    BufferingMode::Manual
                };
            }
            Field::PreferenceOrManual => match self.draft.mode {
                BufferingMode::Automatic => {
                    if let Some(&pref) = BufferingPreference::ALL.get(index) {
                        self.draft.preference = pref;
                    }
                }
                BufferingMode::Manual => {
                    let steps = self.manual_steps(snapshot);
                    if let Some(&f) = steps.get(index) {
                        self.draft.manual_frames = f;
                    }
                }
            },
            Field::Resampling => {
                self.draft.resampling = if index == 0 {
                    ResamplingMode::AudiophileSinc
                } else {
                    ResamplingMode::FastHermite
                };
            }
            _ => {}
        }
    }

    fn is_dropdown_field(field: Field) -> bool {
        matches!(
            field,
            Field::Mode | Field::PreferenceOrManual | Field::Resampling
        )
    }

    fn move_focus(&mut self, step: isize) {
        self.dropdown = None;
        let idx = FIELDS.iter().position(|&f| f == self.focus).unwrap_or(0) as isize;
        let next = (idx + step).rem_euclid(FIELDS.len() as isize) as usize;
        self.focus = FIELDS[next];
    }

    fn step_choice(&mut self, delta: isize, snapshot: &EngineSnapshot) {
        let count = self.choices_for_focus(snapshot).len();
        if count == 0 {
            return;
        }
        let cur = self
            .dropdown
            .unwrap_or_else(|| self.current_choice_index(snapshot)) as isize;
        let next = (cur + delta).rem_euclid(count as isize) as usize;
        if self.dropdown.is_some() {
            self.dropdown = Some(next);
        } else {
            self.apply_choice(next, snapshot);
        }
    }

    fn activate_focused(&mut self, snapshot: &EngineSnapshot) -> AudioSettingsAction {
        if let Some(idx) = self.dropdown {
            self.apply_choice(idx, snapshot);
            return AudioSettingsAction::None;
        }
        match self.focus {
            Field::Mode | Field::PreferenceOrManual | Field::Resampling => {
                self.dropdown = Some(self.current_choice_index(snapshot));
                AudioSettingsAction::None
            }
            Field::RestoreDefaults => {
                self.draft = BufferingPolicy::default();
                self.restore_defaults_pending = true;
                self.route_changed_notice = None;
                self.error = None;
                AudioSettingsAction::None
            }
            Field::Details => AudioSettingsAction::OpenDetails,
            Field::Cancel => {
                self.draft = self.saved;
                AudioSettingsAction::Cancel
            }
            Field::Apply => {
                if self.pending_submit {
                    return AudioSettingsAction::None;
                }
                if self.route_changed_notice.is_some() {
                    // First Apply after a mid-edit route change acknowledges the updated limits;
                    // second Apply commits so the user reviews the new rate/device bounds.
                    self.route_changed_notice = None;
                    return AudioSettingsAction::None;
                }
                self.pending_submit = true;
                let mut policy = self.draft;
                policy.version = BUFFERING_SCHEMA_VERSION;
                AudioSettingsAction::Apply {
                    dialog_id: self.dialog_id,
                    policy,
                    restore_defaults_cleared_hints: self.restore_defaults_pending,
                }
            }
        }
    }

    pub fn handle_key(&mut self, key: KeyEvent, snapshot: &EngineSnapshot) -> AudioSettingsAction {
        match key.code {
            KeyCode::Esc => {
                if self.dropdown.is_some() {
                    self.dropdown = None;
                    AudioSettingsAction::None
                } else {
                    AudioSettingsAction::Cancel
                }
            }
            KeyCode::Tab => {
                self.move_focus(1);
                AudioSettingsAction::None
            }
            KeyCode::BackTab => {
                self.move_focus(-1);
                AudioSettingsAction::None
            }
            KeyCode::Up => {
                if self.dropdown.is_some() {
                    self.step_choice(-1, snapshot);
                } else {
                    self.move_focus(-1);
                }
                AudioSettingsAction::None
            }
            KeyCode::Down => {
                if self.dropdown.is_some() {
                    self.step_choice(1, snapshot);
                } else {
                    self.move_focus(1);
                }
                AudioSettingsAction::None
            }
            KeyCode::Left => {
                if Self::is_dropdown_field(self.focus) {
                    self.step_choice(-1, snapshot);
                } else {
                    self.move_focus(-1);
                }
                AudioSettingsAction::None
            }
            KeyCode::Right => {
                if Self::is_dropdown_field(self.focus) {
                    self.step_choice(1, snapshot);
                } else {
                    self.move_focus(1);
                }
                AudioSettingsAction::None
            }
            KeyCode::Enter | KeyCode::Char(' ') => self.activate_focused(snapshot),
            KeyCode::Char('d') | KeyCode::Char('D') => AudioSettingsAction::OpenDetails,
            _ => AudioSettingsAction::None,
        }
    }

    pub fn handle_mouse(
        &mut self,
        mouse: MouseEvent,
        snapshot: &EngineSnapshot,
    ) -> AudioSettingsAction {
        let col = mouse.column;
        let row = mouse.row;
        match mouse.kind {
            MouseEventKind::Down(MouseButton::Left) => {
                // Reverse iteration ensures open dropdown choices (pushed last) take
                // priority over underlying field rows they visually overlap.
                for &(rect, hit) in self.hits.iter().rev() {
                    if rect_contains(rect, col, row) {
                        return match hit {
                            Hit::Choice(idx) => {
                                self.apply_choice(idx, snapshot);
                                AudioSettingsAction::None
                            }
                            Hit::Field(field) => {
                                if self.focus == field && self.dropdown.is_some() {
                                    self.dropdown = None;
                                    AudioSettingsAction::None
                                } else {
                                    self.focus = field;
                                    self.dropdown = None;
                                    self.activate_focused(snapshot)
                                }
                            }
                        };
                    }
                }
                if self.dropdown.is_some() {
                    self.dropdown = None;
                    return AudioSettingsAction::None;
                }
                if !rect_contains(self.modal_rect, col, row) {
                    return AudioSettingsAction::Cancel;
                }
                AudioSettingsAction::None
            }
            MouseEventKind::Down(MouseButton::Right) => {
                if self.dropdown.is_some() {
                    self.dropdown = None;
                    AudioSettingsAction::None
                } else {
                    AudioSettingsAction::Cancel
                }
            }
            MouseEventKind::ScrollUp => {
                if self.dropdown.is_some() || Self::is_dropdown_field(self.focus) {
                    self.step_choice(-1, snapshot);
                }
                AudioSettingsAction::None
            }
            MouseEventKind::ScrollDown => {
                if self.dropdown.is_some() || Self::is_dropdown_field(self.focus) {
                    self.step_choice(1, snapshot);
                }
                AudioSettingsAction::None
            }
            _ => AudioSettingsAction::None,
        }
    }

    pub fn render(
        &mut self,
        f: &mut Frame,
        area: Rect,
        theme: &ThemePalette,
        snap: &EngineSnapshot,
    ) {
        self.hits.clear();
        let w = area.width.saturating_sub(4).clamp(44, 66).min(area.width);
        let h = area.height.saturating_sub(2).clamp(15, 22).min(area.height);
        let x = area.x + area.width.saturating_sub(w) / 2;
        let y = area.y + area.height.saturating_sub(h) / 2;
        let modal = Rect::new(x, y, w, h);
        self.modal_rect = modal;
        if modal.width < 4 || modal.height < 4 {
            return;
        }

        f.render_widget(Clear, modal);
        let block = Block::default()
            .title(" Advanced Audio Settings ")
            .borders(Borders::ALL)
            .border_type(BorderType::Rounded)
            .border_style(Style::default().fg(theme.accent));
        let inner = block.inner(modal);
        f.render_widget(block, modal);

        if inner.width < 20 || inner.height < 10 {
            return;
        }

        let constraints = RouteConstraints {
            input_sample_rate: snap.input_sample_rate,
            output_sample_rate: snap.output_sample_rate,
            platform_floor_frames: 256,
            observed_hw_frames: snap.observed_hw_frames.max(64),
            producer_block_frames: 256,
            ring_capacity_frames: 32_768,
            game_mode_active: snap.game_mode_active,
        };
        let preview = resolve_policy_target(&self.draft, &constraints).ok();
        let sr_clean = format_khz(snap.output_sample_rate);
        let ch_lbl = if snap.channels <= 2 {
            "Stereo"
        } else {
            "Multi"
        };

        let mut lines: Vec<Line> = Vec::new();
        let mut row_y = inner.y;

        // Row 0: Output
        lines.push(Line::from(vec![
            Span::styled(" Output       ", Style::default().fg(theme.text_dim)),
            Span::styled(
                format!(
                    "{} ({} kHz · {})",
                    snap.active_output_name, sr_clean, ch_lbl
                ),
                Style::default().fg(theme.text).add_modifier(Modifier::BOLD),
            ),
        ]));
        row_y = row_y.saturating_add(1);

        // Row 1: Buffering Mode dropdown
        let mode_lbl = format!("[ {:<38} ▾ ]", self.draft.mode.label());
        let mode_style = field_style(self.focus == Field::Mode, theme);
        self.hits.push((
            Rect::new(
                inner.x.saturating_add(14),
                row_y,
                (mode_lbl.chars().count() as u16).min(inner.width.saturating_sub(14)),
                1,
            ),
            Hit::Field(Field::Mode),
        ));
        lines.push(Line::from(vec![
            Span::styled(" Buffering    ", Style::default().fg(theme.text_dim)),
            Span::styled(mode_lbl, mode_style),
        ]));
        row_y = row_y.saturating_add(1);

        // Row 2: Preference (Automatic) OR Software step (Manual)
        let (field2_key, field2_val) = match self.draft.mode {
            BufferingMode::Automatic => (
                " Preference   ",
                format!("[ {:<38} ▾ ]", self.draft.preference.detail_label()),
            ),
            BufferingMode::Manual => {
                let ms = self.draft.manual_frames as f32 * 1000.0
                    / snap.input_sample_rate.max(8_000) as f32;
                (
                    " Software     ",
                    format!(
                        "[ {:<38} ▾ ]",
                        format!(
                            "{}f · {:.1} ms at {} kHz",
                            format_frames(self.draft.manual_frames),
                            ms,
                            sr_clean
                        )
                    ),
                )
            }
        };
        self.hits.push((
            Rect::new(
                inner.x.saturating_add(14),
                row_y,
                (field2_val.chars().count() as u16).min(inner.width.saturating_sub(14)),
                1,
            ),
            Hit::Field(Field::PreferenceOrManual),
        ));
        lines.push(Line::from(vec![
            Span::styled(field2_key, Style::default().fg(theme.text_dim)),
            Span::styled(
                field2_val,
                field_style(self.focus == Field::PreferenceOrManual, theme),
            ),
        ]));
        row_y = row_y.saturating_add(1);

        // Row 3: Resampling dropdown
        let resamp_name = match self.draft.resampling {
            ResamplingMode::AudiophileSinc => "High Precision (Sinc)",
            ResamplingMode::FastHermite => "Fast Low-Latency (Hermite)",
        };
        let resamp_val = format!("[ {:<38} ▾ ]", resamp_name);
        self.hits.push((
            Rect::new(
                inner.x.saturating_add(14),
                row_y,
                (resamp_val.chars().count() as u16).min(inner.width.saturating_sub(14)),
                1,
            ),
            Hit::Field(Field::Resampling),
        ));
        lines.push(Line::from(vec![
            Span::styled(" Resampling   ", Style::default().fg(theme.text_dim)),
            Span::styled(
                resamp_val,
                field_style(self.focus == Field::Resampling, theme),
            ),
        ]));
        row_y = row_y.saturating_add(1);

        lines.push(Line::from(""));
        row_y = row_y.saturating_add(1);

        // Hardware & Effective Software readouts
        let hw_str = match snap.observed_hw_ms {
            Some(ms) => format!(
                "OS managed · observed {}f ({:.1} ms)",
                format_frames(snap.observed_hw_frames),
                ms
            ),
            None => "OS managed · callback size pending".to_string(),
        };
        lines.push(Line::from(vec![
            Span::styled(" Hardware     ", Style::default().fg(theme.text_dim)),
            Span::styled(hw_str, Style::default().fg(theme.text)),
        ]));
        row_y = row_y.saturating_add(1);

        if let Some(ref res) = preview {
            let eff_ms =
                res.effective_frames as f32 * 1000.0 / snap.input_sample_rate.max(8_000) as f32;
            let sw_text = if snap.direct_player_bypass {
                "Direct local player active (bypasses capture ring)".to_string()
            } else if let Some(ref clamp_reason) = res.clamped_reason {
                format!(
                    "{}f · {:.1} ms ({})",
                    format_frames(res.effective_frames),
                    eff_ms,
                    clamp_reason
                )
            } else if self.draft.mode == BufferingMode::Automatic {
                format!(
                    "{}f · {:.1} ms (auto range {}–{}f)",
                    format_frames(res.effective_frames),
                    eff_ms,
                    format_frames(res.min_frames),
                    format_frames(res.max_frames)
                )
            } else {
                format!(
                    "{}f · {:.1} ms (fixed software buffer)",
                    format_frames(res.effective_frames),
                    eff_ms
                )
            };
            lines.push(Line::from(vec![
                Span::styled(" Effective    ", Style::default().fg(theme.text_dim)),
                Span::styled(sw_text, Style::default().fg(theme.secondary)),
            ]));
            row_y = row_y.saturating_add(1);
        }

        // Contextual banners: Game Mode overlay, route change notice, or save error
        if snap.game_mode_active {
            let gm_ms = snap.game_mode_cap_frames as f32 * 1000.0
                / snap.input_sample_rate.max(8_000) as f32;
            lines.push(Line::from(Span::styled(
                format!(
                    " i Game Mode ON: capped at {}f ({:.1}ms) + Hermite; saved resumes off.",
                    format_frames(snap.game_mode_cap_frames),
                    gm_ms
                ),
                Style::default().fg(theme.accent),
            )));
            row_y = row_y.saturating_add(1);
        }
        if let Some(ref notice) = self.route_changed_notice {
            lines.push(Line::from(Span::styled(
                format!(" ! {}", notice),
                Style::default()
                    .fg(theme.warning)
                    .add_modifier(Modifier::BOLD),
            )));
            row_y = row_y.saturating_add(1);
        } else if let Some(ref err) = self.error {
            lines.push(Line::from(Span::styled(
                format!(" ! {}", err),
                Style::default()
                    .fg(theme.error)
                    .add_modifier(Modifier::BOLD),
            )));
            row_y = row_y.saturating_add(1);
        } else {
            lines.push(Line::from(""));
            lines.push(Line::from(Span::styled(
                " Automatic adds buffering smoothly on jitter & lowers via PLL.",
                Style::default().fg(theme.text_dim),
            )));
            lines.push(Line::from(Span::styled(
                " Changes take effect live (zero restart) when you choose Apply.",
                Style::default().fg(theme.text_dim),
            )));
            row_y = row_y.saturating_add(3);
        }

        // Pad down to footer action bar
        let footer_idx = inner.height.saturating_sub(1) as usize;
        while lines.len() < footer_idx {
            lines.push(Line::from(""));
        }
        lines.truncate(footer_idx);
        let btn_y = inner.y.saturating_add(footer_idx as u16);

        let restore_lbl = "[ Restore Defaults ]";
        let details_lbl = "[ Details ]";
        let cancel_lbl = "[ Cancel ]";
        let apply_lbl = if self.pending_submit {
            "[ Applying... ]"
        } else {
            "[ Apply ]"
        };

        let left_w = 1 + restore_lbl.len();
        let right_w = details_lbl.len() + 1 + cancel_lbl.len() + 1 + apply_lbl.len() + 1;
        let gap = (inner.width as usize).saturating_sub(left_w + right_w);

        let mut bx = inner.x.saturating_add(1);
        self.hits.push((
            Rect::new(bx, btn_y, restore_lbl.len() as u16, 1),
            Hit::Field(Field::RestoreDefaults),
        ));
        bx = bx.saturating_add((restore_lbl.len() + gap) as u16);
        self.hits.push((
            Rect::new(bx, btn_y, details_lbl.len() as u16, 1),
            Hit::Field(Field::Details),
        ));
        bx = bx.saturating_add(details_lbl.len() as u16 + 1);
        self.hits.push((
            Rect::new(bx, btn_y, cancel_lbl.len() as u16, 1),
            Hit::Field(Field::Cancel),
        ));
        bx = bx.saturating_add(cancel_lbl.len() as u16 + 1);
        self.hits.push((
            Rect::new(bx, btn_y, apply_lbl.len() as u16, 1),
            Hit::Field(Field::Apply),
        ));

        lines.push(Line::from(vec![
            Span::raw(" "),
            Span::styled(
                restore_lbl,
                button_style(self.focus == Field::RestoreDefaults, theme.secondary, theme),
            ),
            Span::raw(" ".repeat(gap)),
            Span::styled(
                details_lbl,
                button_style(self.focus == Field::Details, theme.primary, theme),
            ),
            Span::raw(" "),
            Span::styled(
                cancel_lbl,
                button_style(self.focus == Field::Cancel, theme.text_dim, theme),
            ),
            Span::raw(" "),
            Span::styled(
                apply_lbl,
                button_style(self.focus == Field::Apply, theme.success, theme),
            ),
        ]));

        let _ = row_y;
        f.render_widget(Paragraph::new(lines), inner);

        // Render active dropdown overlay on top if open
        if let Some(selected_idx) = self.dropdown {
            let choices = self.choices_for_focus(snap);
            if !choices.is_empty() {
                let anchor_offset = match self.focus {
                    Field::Mode => 2,
                    Field::PreferenceOrManual => 3,
                    Field::Resampling => 4,
                    _ => 2,
                };
                let dd_x = inner
                    .x
                    .saturating_add(14)
                    .min(area.right().saturating_sub(1));
                let dd_y = inner
                    .y
                    .saturating_add(anchor_offset)
                    .min(area.bottom().saturating_sub(1));
                let dd_w = 44u16
                    .min(inner.width.saturating_sub(14))
                    .min(area.right().saturating_sub(dd_x));
                let dd_h = (choices.len() as u16 + 2).min(area.bottom().saturating_sub(dd_y));
                if dd_w < 6 || dd_h < 3 {
                    return;
                }
                let dd_rect = Rect::new(dd_x, dd_y, dd_w, dd_h);
                f.render_widget(Clear, dd_rect);
                let dd_block = Block::default()
                    .borders(Borders::ALL)
                    .border_type(BorderType::Rounded)
                    .border_style(Style::default().fg(theme.accent));
                let dd_inner = dd_block.inner(dd_rect);
                f.render_widget(dd_block, dd_rect);

                let max_vis = dd_inner.height as usize;
                let scroll = selected_idx.saturating_sub(max_vis.saturating_sub(1));
                let mut dd_lines = Vec::new();
                for (vis_row, (idx, choice)) in choices
                    .iter()
                    .enumerate()
                    .skip(scroll)
                    .take(max_vis)
                    .enumerate()
                {
                    let is_sel = idx == selected_idx;
                    let cy = dd_inner.y.saturating_add(vis_row as u16);
                    self.hits.push((
                        Rect::new(dd_inner.x, cy, dd_inner.width, 1),
                        Hit::Choice(idx),
                    ));
                    let marker = if is_sel { "▸ " } else { "  " };
                    dd_lines.push(Line::from(Span::styled(
                        format!("{}{}", marker, choice),
                        if is_sel {
                            Style::default()
                                .fg(theme.accent)
                                .add_modifier(Modifier::BOLD | Modifier::REVERSED)
                        } else {
                            Style::default().fg(theme.text)
                        },
                    )));
                }
                f.render_widget(Paragraph::new(dd_lines), dd_inner);
            }
        }
    }
}

fn field_style(focused: bool, theme: &ThemePalette) -> Style {
    if focused {
        Style::default()
            .fg(theme.accent)
            .add_modifier(Modifier::BOLD | Modifier::REVERSED)
    } else {
        Style::default().fg(theme.text).add_modifier(Modifier::BOLD)
    }
}

fn button_style(focused: bool, base: ratatui::style::Color, theme: &ThemePalette) -> Style {
    if focused {
        Style::default()
            .fg(theme.accent)
            .add_modifier(Modifier::BOLD | Modifier::REVERSED)
    } else {
        Style::default().fg(base).add_modifier(Modifier::BOLD)
    }
}

/// Formats frame counts with clean thousands separators (e.g. `1,024`, `3,072`).
pub fn format_frames(frames: usize) -> String {
    let s = frames.to_string();
    let mut out = String::with_capacity(s.len() + 2);
    for (i, ch) in s.chars().rev().enumerate() {
        if i > 0 && i % 3 == 0 {
            out.push(',');
        }
        out.push(ch);
    }
    out.chars().rev().collect()
}

/// Formats sample rates cleanly in kHz without truncating 44.1 / 88.2 kHz.
pub fn format_khz(sample_rate_hz: u32) -> String {
    let formatted = format!("{:.1}", sample_rate_hz as f32 / 1000.0);
    formatted
        .strip_suffix(".0")
        .unwrap_or(&formatted)
        .to_string()
}
