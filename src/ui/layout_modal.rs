//! Per-tab layout editor. The draft stays local until the user applies it.

use super::keybinds_modal::rect_contains;
use super::layout_settings::{Alignment, LayoutPreference, LayoutTarget, Preset};
use super::theme::ThemePalette;
use crate::dsp::hearing_safety::HearingLevelZone;
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers, MouseButton, MouseEvent, MouseEventKind};
use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};
use ratatui::widgets::{Block, BorderType, Borders, Clear, Paragraph};
use ratatui::Frame;

const PRESETS: [(Preset, &str); 6] = [
    (Preset::Original, "Original"),
    (Preset::Auto, "Auto"),
    (Preset::Balanced, "Balanced"),
    (Preset::Compact, "Compact"),
    (Preset::Full, "Full"),
    (Preset::Custom, "Custom"),
];
const ALIGNMENTS: [(Alignment, &str); 2] = [(Alignment::Center, "Center"), (Alignment::Top, "Top")];

#[derive(Clone, Copy, PartialEq, Eq)]
enum Field {
    Workstation,
    Tab,
    Preset,
    Width,
    Height,
    Alignment,
    Preview,
    Reset,
    Cancel,
    Apply,
    Discard,
    Stay,
}

const FIELDS: [Field; 10] = [
    Field::Workstation,
    Field::Tab,
    Field::Preset,
    Field::Width,
    Field::Height,
    Field::Alignment,
    Field::Preview,
    Field::Reset,
    Field::Cancel,
    Field::Apply,
];
const CONFIRM: [Field; 3] = [Field::Apply, Field::Discard, Field::Stay];

#[derive(Clone, Copy)]
enum Hit {
    Field(Field, i16),
    Choice(usize),
    Back,
    Hearing,
}

pub(super) enum LayoutAction {
    None,
    Cancel,
    Apply(Option<LayoutPreference>),
    Switch(LayoutTarget),
    Hearing,
}

pub(super) struct LayoutModal {
    pub target: LayoutTarget,
    pub pending: Option<LayoutTarget>,
    pub draft: LayoutPreference,
    saved: LayoutPreference,
    pub error: Option<String>,
    reset: bool,
    previewing: bool,
    focus: Field,
    dropdown: Option<usize>,
    available: Rect,
    effective: Rect,
    scroll: usize,
    hits: Vec<(Rect, Hit)>,
}

impl LayoutModal {
    pub fn new(target: LayoutTarget, draft: LayoutPreference, warning: Option<&str>) -> Self {
        Self {
            target,
            pending: None,
            draft,
            saved: draft,
            error: warning.map(str::to_owned),
            reset: false,
            previewing: false,
            focus: Field::Preset,
            dropdown: None,
            available: Rect::default(),
            effective: Rect::default(),
            scroll: 0,
            hits: Vec::new(),
        }
    }

    pub fn preview(&self) -> Option<LayoutPreference> {
        self.previewing.then_some(self.draft)
    }

    pub fn update_size(&mut self, available: Rect, effective: Rect) {
        self.available = available;
        self.effective = effective;
    }

    fn choice(&self) -> usize {
        match self.focus {
            Field::Workstation => LayoutTarget::WORKSTATIONS
                .iter()
                .position(|&mode| mode == self.target.workstation())
                .unwrap(),
            Field::Tab => self.target.tab_index(),
            Field::Preset => self.preset_index(),
            Field::Alignment => self.alignment_index(),
            _ => 0,
        }
    }

    fn preset_index(&self) -> usize {
        self.presets()
            .iter()
            .position(|(p, _)| *p == self.draft.preset)
            .unwrap_or(0)
    }

    fn presets(&self) -> &[(Preset, &'static str)] {
        if self.target == LayoutTarget::AudioOutput {
            &PRESETS
        } else {
            // Auto and Full use the native body on these tabs.
            const NATIVE: [(Preset, &str); 4] = [
                (Preset::Original, "Original"),
                (Preset::Balanced, "Balanced"),
                (Preset::Compact, "Compact"),
                (Preset::Custom, "Custom"),
            ];
            &NATIVE
        }
    }

    fn choices(&self) -> Vec<&'static str> {
        match self.focus {
            Field::Workstation => LayoutTarget::WORKSTATIONS
                .iter()
                .map(|&mode| LayoutTarget::workstation_label(mode))
                .collect(),
            Field::Tab => LayoutTarget::tabs(self.target.workstation())
                .iter()
                .map(|tab| tab.label())
                .collect(),
            Field::Preset => self.presets().iter().map(|(_, label)| *label).collect(),
            Field::Alignment => ALIGNMENTS.iter().map(|(_, label)| *label).collect(),
            _ => Vec::new(),
        }
    }

    fn alignment_index(&self) -> usize {
        ALIGNMENTS
            .iter()
            .position(|(a, _)| *a == self.draft.alignment)
            .unwrap()
    }

    fn select(&mut self, index: usize) -> LayoutAction {
        self.dropdown = None;
        let target = match self.focus {
            Field::Workstation => LayoutTarget::tabs(LayoutTarget::WORKSTATIONS[index])[0],
            Field::Tab => LayoutTarget::tabs(self.target.workstation())[index],
            Field::Preset => {
                self.draft.preset = self.presets()[index].0;
                self.reset = false;
                return LayoutAction::None;
            }
            Field::Alignment => {
                self.draft.alignment = ALIGNMENTS[index].0;
                self.reset = false;
                return LayoutAction::None;
            }
            _ => return LayoutAction::None,
        };
        if target == self.target
            || (self.focus == Field::Workstation
                && target.workstation() == self.target.workstation())
        {
            return LayoutAction::None;
        }
        if self.draft != self.saved || self.reset {
            self.pending = Some(target);
            self.focus = Field::Stay;
            return LayoutAction::None;
        }
        LayoutAction::Switch(target)
    }

    pub fn switch(&mut self, target: LayoutTarget, draft: LayoutPreference, warning: Option<&str>) {
        let focus = if target == LayoutTarget::StreamMain {
            Field::Preset
        } else {
            Field::Tab
        };
        *self = Self::new(target, draft, warning);
        self.focus = focus;
    }

    fn stay(&mut self) {
        self.pending = None;
        self.focus = Field::Preset;
    }

    fn visible(&self, field: Field) -> bool {
        field != Field::Alignment || self.draft.preset != Preset::Original
    }

    fn editable(&self, field: Field) -> bool {
        self.visible(field) && !(field == Field::Tab && self.target == LayoutTarget::StreamMain)
    }

    fn change_size(&mut self, field: Field, delta: i16) {
        if self.draft.preset != Preset::Custom {
            let (width, height) = self.percentages();
            self.draft.width_percent = width;
            self.draft.height_percent = height;
            self.draft.preset = Preset::Custom;
        }
        let percent = if field == Field::Width {
            &mut self.draft.width_percent
        } else {
            &mut self.draft.height_percent
        };
        *percent = (*percent as i16 + delta * 5).clamp(50, 100) as u16;
        self.reset = false;
    }

    fn rounded_percent(size: u16, available: u16) -> u16 {
        if available == 0 {
            return 100;
        }
        let steps = (u32::from(size) * 20 + u32::from(available) / 2) / u32::from(available);
        (steps as u16 * 5).clamp(50, 100)
    }

    fn percentages(&self) -> (u16, u16) {
        if self.draft.preset == Preset::Custom {
            return (self.draft.width_percent, self.draft.height_percent);
        }
        (
            Self::rounded_percent(self.effective.width, self.available.width),
            Self::rounded_percent(self.effective.height, self.available.height),
        )
    }

    fn change(&mut self, field: Field, delta: i16) -> LayoutAction {
        match field {
            Field::Width | Field::Height => self.change_size(field, delta),
            Field::Workstation | Field::Tab | Field::Preset | Field::Alignment => {
                let count = self.choices().len();
                let index = (self.dropdown.unwrap_or_else(|| self.choice()) as i16 + delta)
                    .rem_euclid(count as i16) as usize;
                if self.dropdown.is_some() {
                    self.dropdown = Some(index);
                } else {
                    return self.select(index);
                }
            }
            Field::Apply | Field::Discard | Field::Stay if self.pending.is_some() => {
                self.move_focus(delta);
            }
            _ => {}
        }
        LayoutAction::None
    }

    fn move_focus(&mut self, step: i16) {
        let fields: &[Field] = if self.pending.is_some() {
            &CONFIRM
        } else {
            &FIELDS
        };
        let mut index = fields
            .iter()
            .position(|field| *field == self.focus)
            .unwrap() as i16;
        loop {
            index = (index + step).rem_euclid(fields.len() as i16);
            self.focus = fields[index as usize];
            if self.editable(self.focus) {
                break;
            }
        }
    }

    fn activate(&mut self) -> LayoutAction {
        match self.focus {
            Field::Workstation | Field::Tab | Field::Preset | Field::Alignment => {
                if let Some(index) = self.dropdown {
                    return self.select(index);
                } else {
                    self.dropdown = Some(self.choice());
                }
            }
            Field::Width | Field::Height => self.move_focus(1),
            Field::Preview => self.previewing = true,
            Field::Reset => {
                self.draft = LayoutPreference::default();
                self.reset = true;
            }
            Field::Cancel => return LayoutAction::Cancel,
            Field::Stay => self.stay(),
            Field::Discard => {
                if let Some(target) = self.pending {
                    return LayoutAction::Switch(target);
                }
            }
            Field::Apply => return LayoutAction::Apply((!self.reset).then_some(self.draft)),
        }
        LayoutAction::None
    }

    pub fn handle_key(&mut self, key: KeyEvent) -> LayoutAction {
        if key.code == KeyCode::Esc {
            if self.dropdown.take().is_some() {
                return LayoutAction::None;
            }
            if self.pending.is_some() {
                self.stay();
                return LayoutAction::None;
            }
            if self.previewing {
                self.previewing = false;
                return LayoutAction::None;
            }
            return LayoutAction::Cancel;
        }
        if matches!(key.code, KeyCode::Char('h' | 'H')) {
            return LayoutAction::Hearing;
        }
        if self.previewing {
            match key.code {
                KeyCode::Left => self.change_size(Field::Width, -1),
                KeyCode::Right => self.change_size(Field::Width, 1),
                KeyCode::Up => self.change_size(Field::Height, 1),
                KeyCode::Down => self.change_size(Field::Height, -1),
                _ => {}
            }
        } else {
            match key.code {
                KeyCode::Tab | KeyCode::BackTab => {
                    self.dropdown = None;
                    let reverse =
                        key.code == KeyCode::BackTab || key.modifiers.contains(KeyModifiers::SHIFT);
                    self.move_focus(if reverse { -1 } else { 1 });
                }
                KeyCode::Left | KeyCode::Up => return self.change(self.focus, -1),
                KeyCode::Right | KeyCode::Down => return self.change(self.focus, 1),
                KeyCode::Enter => return self.activate(),
                _ => {}
            }
        }
        LayoutAction::None
    }

    pub fn handle_mouse(&mut self, mouse: MouseEvent) -> LayoutAction {
        let hit = self
            .hits
            .iter()
            .find(|(rect, _)| rect_contains(*rect, mouse.column, mouse.row))
            .map(|(_, hit)| *hit);
        match (mouse.kind, hit) {
            (MouseEventKind::Down(MouseButton::Left), Some(Hit::Back)) => self.previewing = false,
            (MouseEventKind::Down(MouseButton::Left), Some(Hit::Hearing)) => {
                return LayoutAction::Hearing;
            }
            (MouseEventKind::Down(MouseButton::Left), Some(Hit::Choice(index))) => {
                return self.select(index);
            }
            (MouseEventKind::Down(MouseButton::Left), Some(Hit::Field(field, delta))) => {
                self.focus = field;
                if delta == 0 {
                    return self.activate();
                }
                return self.change(field, delta);
            }
            (MouseEventKind::ScrollUp | MouseEventKind::ScrollDown, Some(hit)) => {
                let focused = match hit {
                    Hit::Field(field, _) => field == self.focus,
                    Hit::Choice(index) => self.dropdown == Some(index),
                    _ => false,
                };
                if focused {
                    let step = if mouse.kind == MouseEventKind::ScrollUp {
                        1
                    } else {
                        -1
                    };
                    return self.change(self.focus, step);
                }
            }
            (MouseEventKind::Down(MouseButton::Left), None) => self.dropdown = None,
            _ => {}
        }
        LayoutAction::None
    }

    fn field_label(&self, field: Field) -> String {
        let (width, height) = self.percentages();
        match field {
            Field::Workstation => format!(
                "Workstation [ {} ▾ ]",
                LayoutTarget::workstation_label(self.target.workstation())
            ),
            Field::Tab if self.target == LayoutTarget::StreamMain => "Tab         Main view".into(),
            Field::Tab => format!("Tab         [ {} ▾ ]", self.target.label()),
            Field::Preset => format!("Layout     [ {} ▾ ]", self.presets()[self.preset_index()].1),
            Field::Width => format!("Width      [−] {width:>3}% [+]"),
            Field::Height => format!("Height     [−] {height:>3}% [+]"),
            Field::Alignment => {
                format!("Alignment  [ {} ▾ ]", ALIGNMENTS[self.alignment_index()].1)
            }
            Field::Preview => "[ Preview ]".into(),
            Field::Reset if self.reset => "[ Reset pending ]".into(),
            Field::Reset => "[ Reset this tab · Original ]".into(),
            Field::Cancel => "[ Cancel ]".into(),
            Field::Apply => "[ Apply ]".into(),
            Field::Discard => "[ Discard ]".into(),
            Field::Stay => "[ Stay ]".into(),
        }
    }

    pub fn render(
        &mut self,
        f: &mut Frame,
        status: Rect,
        theme: &ThemePalette,
        zone: HearingLevelZone,
    ) {
        self.hits.clear();
        let warning = match zone {
            HearingLevelZone::TooLoud => Some(("Too loud · H Hearing", theme.error)),
            HearingLevelZone::GettingLoud => Some(("Getting loud · H Hearing", theme.warning)),
            _ => None,
        };
        if self.previewing {
            let size = if self.draft.preset == Preset::Custom {
                format!(
                    "{}% × {}%",
                    self.draft.width_percent, self.draft.height_percent
                )
            } else {
                self.presets()[self.preset_index()].1.to_owned()
            };
            let bar = format!(
                "[Esc Back] {} · {size}  ←→ Width  ↑↓ Height",
                self.target.label()
            );
            f.render_widget(Clear, status);
            f.render_widget(
                Paragraph::new(bar).style(Style::default().fg(theme.accent)),
                status,
            );
            let back = Rect::new(status.x, status.y, 10.min(status.width), 1);
            self.hits.push((back, Hit::Back));
            if let Some((text, color)) = warning {
                let width = (text.chars().count() as u16).min(status.width.saturating_sub(11));
                let rect = Rect::new(status.right() - width, status.y, width, 1);
                f.render_widget(Paragraph::new(text).style(Style::default().fg(color)), rect);
                self.hits.push((rect, Hit::Hearing));
            }
            return;
        }

        let area = f.area();
        let width = area.width.min(56);
        let height = area.height.min(18);
        let rect = Rect::new(
            area.x + (area.width - width) / 2,
            area.y + (area.height - height) / 2,
            width,
            height,
        );
        let block = Block::default()
            .title(" Layout & Scaling ")
            .borders(Borders::ALL)
            .border_type(BorderType::Rounded)
            .border_style(Style::default().fg(theme.primary))
            .style(Style::default().bg(theme.surface).fg(theme.text));
        let inner = block.inner(rect);
        f.render_widget(Clear, rect);
        f.render_widget(block, rect);
        let mut rows = Vec::new();
        let mut selected = 0;
        if let Some(index) = self.dropdown {
            for (idx, choice) in self.choices().iter().enumerate() {
                rows.push((choice.to_string(), Some(Hit::Choice(idx))));
            }
            selected = index;
        } else {
            let fields: &[Field] = if let Some(target) = self.pending {
                rows.push((format!("Save changes to {}?", self.target.label()), None));
                rows.push((
                    format!(
                        "Switch to {} / {}",
                        LayoutTarget::workstation_label(target.workstation()),
                        target.label()
                    ),
                    None,
                ));
                &CONFIRM
            } else {
                &FIELDS
            };
            for &field in fields {
                if !self.visible(field) {
                    continue;
                }
                if self.focus == field {
                    selected = rows.len();
                }
                rows.push((
                    self.field_label(field),
                    self.editable(field).then_some(Hit::Field(field, 0)),
                ));
            }
        }
        let mut info = vec![(
            format!(
                "Available {} × {}   Effective {} × {} cells",
                self.available.width,
                self.available.height,
                self.effective.width,
                self.effective.height
            ),
            theme.text_dim,
            None,
        )];
        if self.draft.preset == Preset::Custom {
            let (w, h) = self
                .draft
                .requested_size(self.available.width, self.available.height);
            if self.effective.width > w || self.effective.height > h {
                info.push((
                    format!(
                        "Minimum size applied to keep controls visible ({} × {})",
                        self.effective.width, self.effective.height
                    ),
                    theme.warning,
                    None,
                ));
            }
        }
        if let Some(error) = &self.error {
            info.push((error.clone(), theme.error, None));
        }
        if let Some((text, color)) = warning {
            info.push((text.into(), color, Some(Hit::Hearing)));
        }
        info.push((
            "Tab / Shift+Tab  ·  Arrows  ·  Enter  ·  Esc".into(),
            theme.text_dim,
            None,
        ));
        let reserved = info.len().min(inner.height.saturating_sub(1) as usize);
        if reserved < info.len() {
            // Keep warnings and save errors visible even when the form has to scroll.
            info.sort_by_key(|(_, color, hit)| {
                if hit.is_some() {
                    0
                } else if *color == theme.error {
                    1
                } else {
                    2
                }
            });
        }
        let visible = inner.height as usize - reserved;
        self.scroll = self
            .scroll
            .min(selected)
            .max((selected + 1).saturating_sub(visible));
        self.scroll = self.scroll.min(rows.len().saturating_sub(visible));
        for (i, (label, hit)) in rows.iter().enumerate().skip(self.scroll).take(visible) {
            let row = Rect::new(inner.x, inner.y + (i - self.scroll) as u16, inner.width, 1);
            let active = i == selected;
            let marker = if active { "▸ " } else { "  " };
            let style = if active {
                Style::default()
                    .fg(theme.accent)
                    .add_modifier(Modifier::BOLD)
            } else {
                Style::default().fg(theme.text)
            };
            f.render_widget(Paragraph::new(format!("{marker}{label}")).style(style), row);
            if let Some(hit) = hit {
                if let Hit::Field(field @ (Field::Width | Field::Height), _) = *hit {
                    for (offset, delta) in [(13, -1), (22, 1)] {
                        if row.width >= offset + 3 {
                            let button = Rect::new(row.x + offset, row.y, 3, 1);
                            self.hits.push((button, Hit::Field(field, delta)));
                        }
                    }
                }
                self.hits.push((row, *hit));
            }
        }
        for (i, (label, color, hit)) in info.into_iter().take(reserved).enumerate() {
            let y = inner.bottom() - reserved as u16 + i as u16;
            let row = Rect::new(inner.x, y, inner.width, 1);
            f.render_widget(Paragraph::new(label).style(Style::default().fg(color)), row);
            if let Some(hit) = hit {
                self.hits.push((row, hit));
            }
        }
    }
}
