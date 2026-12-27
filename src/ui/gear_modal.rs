//! Redesigned 4-Step Plain-English Acoustic Gear Wizard with Live Preview & Mouse Support.
//!
//! Guides the listener through:
//! 1. Device Type (Over-Ear, On-Ear, In-Ear, Earbuds, Laptop Speakers, Desktop Speakers, Bone Conduction)
//! 2. Fit & Design (headphone enclosure or speaker placement)
//! 3. Natural Sound (Neutral, Bright, Warm, Bass-Heavy, Thin/Weak Bass, V-Shaped)
//! 4. Name, Auto-Link to Current Output Device & Save

use crate::dsp::enhancer::{
    AcousticGearProfile, GearCoupling, GearEnclosure, GearFormFactor, GearSourceAmp,
    GearTonalBalance, SpeakerCalibrationTarget, SpeakerPlacement,
};
use crate::ui::theme::ThemePalette;
use crossterm::event::KeyCode;
use ratatui::layout::{Alignment, Constraint, Direction, Layout, Rect};
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, BorderType, Borders, Clear, Paragraph, Wrap};

pub enum GearModalAction {
    None,
    PreviewChanged(AcousticGearProfile),
    Saved(AcousticGearProfile),
    Cancelled(AcousticGearProfile),
}

#[derive(Debug, Clone)]
pub struct GearWizardModal {
    pub is_open: bool,
    pub is_editing: bool,
    pub current_step: usize,
    pub selected_option: usize,
    pub gear_id: String,
    pub custom_name: String,
    pub current_output_device: String,
    pub link_to_current_device: bool,
    pub form_factor: GearFormFactor,
    pub enclosure: GearEnclosure,
    pub drivers: [bool; 6],
    pub coupling: GearCoupling,
    pub tonal_balance: GearTonalBalance,
    pub source_amp: GearSourceAmp,
    pub speaker_placement: SpeakerPlacement,
    pub speaker_target: SpeakerCalibrationTarget,
    pub original_gear: AcousticGearProfile,
    pub option_hitboxes: Vec<(usize, Rect)>,
    pub back_btn_rect: Rect,
    pub next_btn_rect: Rect,
    pub cancel_btn_rect: Rect,
    pub link_checkbox_rect: Rect,
    pub modal_area: Rect,
}

impl Default for GearWizardModal {
    fn default() -> Self {
        Self::new()
    }
}

impl GearWizardModal {
    pub fn new() -> Self {
        let def = AcousticGearProfile::default();
        Self {
            is_open: false,
            is_editing: false,
            current_step: 0,
            selected_option: 0,
            gear_id: String::new(),
            custom_name: def.name.clone(),
            current_output_device: String::new(),
            link_to_current_device: false,
            form_factor: def.form_factor,
            enclosure: def.enclosure,
            drivers: def.drivers,
            coupling: def.coupling,
            tonal_balance: def.tonal_balance,
            source_amp: def.source_amp,
            speaker_placement: def.speaker_placement,
            speaker_target: def.speaker_target,
            original_gear: def,
            option_hitboxes: Vec::new(),
            back_btn_rect: Rect::default(),
            next_btn_rect: Rect::default(),
            cancel_btn_rect: Rect::default(),
            link_checkbox_rect: Rect::default(),
            modal_area: Rect::default(),
        }
    }

    pub fn open(&mut self, current: &AcousticGearProfile) {
        self.open_edit(current, "");
    }

    pub fn open_edit(&mut self, current: &AcousticGearProfile, output_device: &str) {
        self.is_open = true;
        self.is_editing = true;
        self.current_step = 0;
        self.gear_id = current.id.clone();
        self.custom_name = current.name.clone();
        self.current_output_device = output_device.trim().to_string();
        self.link_to_current_device = current
            .linked_device
            .as_deref()
            .map(|d| {
                !d.is_empty()
                    && (output_device.is_empty() || d.eq_ignore_ascii_case(output_device.trim()))
            })
            .unwrap_or(false);
        self.form_factor = current.form_factor;
        self.enclosure = current.enclosure;
        self.drivers = current.drivers;
        self.coupling = current.coupling;
        self.tonal_balance = current.tonal_balance;
        self.source_amp = current.source_amp;
        self.speaker_placement = current.speaker_placement;
        self.speaker_target = current.speaker_target;
        self.original_gear = current.clone();
        self.selected_option = self.initial_option_for_step(0);
    }

    pub fn open_new(&mut self, suggested: &AcousticGearProfile, output_device: &str) {
        self.open_edit(suggested, output_device);
        self.is_editing = false;
        self.gear_id.clear();
        self.link_to_current_device = !output_device.trim().is_empty();
    }

    pub fn close(&mut self) {
        self.is_open = false;
    }

    pub fn total_steps(&self) -> usize {
        4
    }

    pub fn is_naming_step(&self) -> bool {
        self.current_step >= 3
    }

    pub fn is_speaker(&self) -> bool {
        matches!(
            self.form_factor,
            GearFormFactor::BuiltinLaptopSpeakers | GearFormFactor::DesktopBookshelfSpeakers
        )
    }

    pub fn current_step_title(&self) -> String {
        let mode_lbl = if self.is_editing {
            "EDIT GEAR"
        } else {
            "SETUP AUDIO GEAR"
        };
        let step_name = match self.current_step {
            0 => "1/4: What are you listening on?",
            1 => {
                if self.is_speaker() {
                    "2/4: Where are the speakers?"
                } else {
                    "2/4: Fit & design"
                }
            }
            2 => "3/4: How does it naturally sound?",
            _ => "4/4: Name, link & save",
        };
        format!("{} - {}", mode_lbl, step_name)
    }

    fn initial_option_for_step(&self, step: usize) -> usize {
        match step {
            0 => match self.form_factor {
                GearFormFactor::OverEar => 0,
                GearFormFactor::OnEar => 1,
                GearFormFactor::InEar => 2,
                GearFormFactor::Earbuds => 3,
                GearFormFactor::BuiltinLaptopSpeakers => 4,
                GearFormFactor::DesktopBookshelfSpeakers => 5,
                GearFormFactor::BoneConduction => 6,
            },
            1 => {
                if self.is_speaker() {
                    match self.speaker_placement {
                        SpeakerPlacement::DeskSurface => 0,
                        SpeakerPlacement::ElevatedStand => 1,
                        SpeakerPlacement::NearWallCorner => 2,
                        SpeakerPlacement::SoftSurfaceOrLap => 3,
                        SpeakerPlacement::FreeField => 4,
                    }
                } else {
                    match self.enclosure {
                        GearEnclosure::OpenBack => 0,
                        GearEnclosure::ClosedBack => 1,
                        GearEnclosure::Anc => 2,
                        _ => 3,
                    }
                }
            }
            2 => match self.tonal_balance {
                GearTonalBalance::NeutralStudio => 0,
                GearTonalBalance::AnalyticalBright => 1,
                GearTonalBalance::DarkWarm => 2,
                GearTonalBalance::BassHeavy => 3,
                GearTonalBalance::WeakBassThin => 4,
                GearTonalBalance::VShaped => 5,
            },
            _ => 0,
        }
    }

    pub fn options_for_step(&self, step: usize) -> Vec<(&'static str, &'static str)> {
        match step {
            0 => vec![
                ("Over-Ear Headphones", "Full earcups around your ears"),
                ("On-Ear Headphones", "Smaller cushions resting on your ears"),
                (
                    "In-Ear Monitors (IEMs)",
                    "Snug eartips sealed inside the ear canal",
                ),
                ("Open-Fit Earbuds", "Rest loosely without a deep seal"),
                (
                    "Built-in Laptop Speakers",
                    "Speakers inside your laptop chassis",
                ),
                ("Desktop Speakers", "Separate left and right desk speakers"),
                ("Bone Conduction", "Open-ear vibrating headband"),
            ],
            1 => {
                if self.is_speaker() {
                    vec![
                        ("On a Desk", "Sitting flat on wood, glass, or desk surface"),
                        ("On Stands", "Raised off the desk at ear level"),
                        (
                            "Near a Wall or Corner",
                            "Close to a wall (extra bass bounce)",
                        ),
                        ("On Lap / Soft Surface", "Bed, sofa, or lap dampening sound"),
                        ("Open Room", "Space around speakers with minimal echo"),
                    ]
                } else {
                    vec![
                        ("Open-Back", "Airy, wide sound; lets outside noise in"),
                        ("Closed-Back", "Sealed cups; blocks noise, stronger bass"),
                        (
                            "Active Noise Cancelling",
                            "Wireless/ANC headphones with built-in mics",
                        ),
                        ("Semi-Open", "Balanced blend of openness and isolation"),
                    ]
                }
            }
            2 => vec![
                ("Balanced / Neutral", "Nothing stands out too much"),
                ("Too Bright / Sharp", "Treble or 's' sounds feel harsh"),
                ("Warm / Muffled", "Voices feel dark or slightly veiled"),
                ("Too Much Bass", "Low end feels boomy or muddy"),
                ("Thin / Weak Bass", "Missing warmth and deep punch"),
                (
                    "V-Shaped (Boomy & Sharp)",
                    "Big bass & treble, distant vocals",
                ),
            ],
            _ => Vec::new(),
        }
    }

    fn apply_selected_option_to_profile(&self, profile: &mut AcousticGearProfile) {
        match self.current_step {
            0 => {
                profile.form_factor = match self.selected_option {
                    0 => GearFormFactor::OverEar,
                    1 => GearFormFactor::OnEar,
                    2 => GearFormFactor::InEar,
                    3 => GearFormFactor::Earbuds,
                    4 => GearFormFactor::BuiltinLaptopSpeakers,
                    5 => GearFormFactor::DesktopBookshelfSpeakers,
                    _ => GearFormFactor::BoneConduction,
                };
            }
            1 => {
                if matches!(
                    profile.form_factor,
                    GearFormFactor::BuiltinLaptopSpeakers
                        | GearFormFactor::DesktopBookshelfSpeakers
                ) {
                    profile.speaker_placement = match self.selected_option {
                        0 => SpeakerPlacement::DeskSurface,
                        1 => SpeakerPlacement::ElevatedStand,
                        2 => SpeakerPlacement::NearWallCorner,
                        3 => SpeakerPlacement::SoftSurfaceOrLap,
                        _ => SpeakerPlacement::FreeField,
                    };
                } else {
                    profile.enclosure = match self.selected_option {
                        0 => GearEnclosure::OpenBack,
                        1 => GearEnclosure::ClosedBack,
                        2 => GearEnclosure::Anc,
                        _ => GearEnclosure::SemiOpen,
                    };
                }
            }
            2 => {
                profile.tonal_balance = match self.selected_option {
                    0 => GearTonalBalance::NeutralStudio,
                    1 => GearTonalBalance::AnalyticalBright,
                    2 => GearTonalBalance::DarkWarm,
                    3 => GearTonalBalance::BassHeavy,
                    4 => GearTonalBalance::WeakBassThin,
                    _ => GearTonalBalance::VShaped,
                };
            }
            _ => {}
        }
    }

    pub fn build_preview_profile(&self) -> AcousticGearProfile {
        let mut p = self.build_profile();
        self.apply_selected_option_to_profile(&mut p);
        p
    }

    pub fn default_name_for_config(&self) -> String {
        let ff = match self.form_factor {
            GearFormFactor::OverEar => "Over-Ear",
            GearFormFactor::OnEar => "On-Ear",
            GearFormFactor::InEar => "IEM",
            GearFormFactor::Earbuds => "Earbuds",
            GearFormFactor::BuiltinLaptopSpeakers => "Laptop Speakers",
            GearFormFactor::DesktopBookshelfSpeakers => "Desk Speakers",
            GearFormFactor::BoneConduction => "Bone Conduction",
        };
        if self.is_speaker() {
            format!("{} ({})", ff, self.speaker_placement_short())
        } else {
            let enc = match self.enclosure {
                GearEnclosure::OpenBack => "Open-Back",
                GearEnclosure::ClosedBack => "Closed-Back",
                GearEnclosure::Anc => "ANC",
                _ => "Semi-Open",
            };
            format!("{} {}", enc, ff)
        }
    }

    fn speaker_placement_short(&self) -> &'static str {
        match self.speaker_placement {
            SpeakerPlacement::DeskSurface => "Desk",
            SpeakerPlacement::ElevatedStand => "Stands",
            SpeakerPlacement::NearWallCorner => "Near Wall",
            SpeakerPlacement::SoftSurfaceOrLap => "Soft Surface",
            SpeakerPlacement::FreeField => "Open Room",
        }
    }

    pub fn build_profile(&self) -> AcousticGearProfile {
        let final_name = if self.custom_name.trim().is_empty() {
            self.default_name_for_config()
        } else {
            self.custom_name.trim().to_string()
        };
        let linked = if self.link_to_current_device && !self.current_output_device.is_empty() {
            Some(self.current_output_device.clone())
        } else {
            None
        };
        let mut profile = AcousticGearProfile {
            id: self.gear_id.clone(),
            name: final_name,
            form_factor: self.form_factor,
            enclosure: self.enclosure,
            drivers: self.drivers,
            coupling: self.coupling,
            tonal_balance: self.tonal_balance,
            source_amp: self.source_amp,
            speaker_placement: self.speaker_placement,
            speaker_target: self.speaker_target,
            linked_device: linked,
        };
        if self.is_editing && !self.gear_id.is_empty() {
            profile.id = self.gear_id.clone();
        } else {
            profile.ensure_id();
        }
        profile
    }

    fn commit_current_step(&mut self) {
        match self.current_step {
            0 => {
                self.form_factor = match self.selected_option {
                    0 => GearFormFactor::OverEar,
                    1 => GearFormFactor::OnEar,
                    2 => GearFormFactor::InEar,
                    3 => GearFormFactor::Earbuds,
                    4 => GearFormFactor::BuiltinLaptopSpeakers,
                    5 => GearFormFactor::DesktopBookshelfSpeakers,
                    _ => GearFormFactor::BoneConduction,
                };
                match self.form_factor {
                    GearFormFactor::BuiltinLaptopSpeakers => {
                        self.enclosure = GearEnclosure::OpenBack;
                        self.coupling = GearCoupling::OpenAir;
                        self.source_amp = GearSourceAmp::DesktopSolidState;
                    }
                    GearFormFactor::DesktopBookshelfSpeakers => {
                        self.enclosure = GearEnclosure::PortedRear;
                        self.coupling = GearCoupling::OpenAir;
                        self.source_amp = GearSourceAmp::ActivePoweredMonitors;
                    }
                    GearFormFactor::InEar | GearFormFactor::Earbuds => {
                        self.coupling = if self.form_factor == GearFormFactor::InEar {
                            GearCoupling::Silicone
                        } else {
                            GearCoupling::OpenAir
                        };
                    }
                    GearFormFactor::BoneConduction => {
                        self.drivers = [false, false, false, false, false, true];
                        self.coupling = GearCoupling::OpenAir;
                    }
                    _ => {}
                }
            }
            1 => {
                if self.is_speaker() {
                    self.speaker_placement = match self.selected_option {
                        0 => SpeakerPlacement::DeskSurface,
                        1 => SpeakerPlacement::ElevatedStand,
                        2 => SpeakerPlacement::NearWallCorner,
                        3 => SpeakerPlacement::SoftSurfaceOrLap,
                        _ => SpeakerPlacement::FreeField,
                    };
                } else {
                    self.enclosure = match self.selected_option {
                        0 => GearEnclosure::OpenBack,
                        1 => GearEnclosure::ClosedBack,
                        2 => GearEnclosure::Anc,
                        _ => GearEnclosure::SemiOpen,
                    };
                }
            }
            2 => {
                self.tonal_balance = match self.selected_option {
                    0 => GearTonalBalance::NeutralStudio,
                    1 => GearTonalBalance::AnalyticalBright,
                    2 => GearTonalBalance::DarkWarm,
                    3 => GearTonalBalance::BassHeavy,
                    4 => GearTonalBalance::WeakBassThin,
                    _ => GearTonalBalance::VShaped,
                };
            }
            _ => {}
        }
    }

    /// Back-compatible key handler returning `Some(profile)` only when saved.
    pub fn handle_key(&mut self, code: KeyCode) -> Option<AcousticGearProfile> {
        match self.handle_key_action(code) {
            GearModalAction::Saved(p) => Some(p),
            _ => None,
        }
    }

    /// Full key handler returning live preview, save, or cancel (with original gear restore).
    pub fn handle_key_action(&mut self, code: KeyCode) -> GearModalAction {
        match code {
            KeyCode::Esc => {
                self.is_open = false;
                GearModalAction::Cancelled(self.original_gear.clone())
            }
            KeyCode::Left => {
                if self.current_step > 0 && !self.is_naming_step() {
                    self.current_step -= 1;
                    self.selected_option = self.initial_option_for_step(self.current_step);
                    return GearModalAction::PreviewChanged(self.build_preview_profile());
                }
                GearModalAction::None
            }
            KeyCode::BackTab => {
                if self.current_step > 0 {
                    self.current_step -= 1;
                    self.selected_option = self.initial_option_for_step(self.current_step);
                    return GearModalAction::PreviewChanged(self.build_preview_profile());
                }
                GearModalAction::None
            }
            KeyCode::Char(' ')
                if self.is_naming_step()
                    && !self.current_output_device.is_empty()
                    && self.custom_name.ends_with(' ') =>
            {
                // Keep space typing natural in names; toggle link with Tab or click
                if self.custom_name.len() < 36 {
                    self.custom_name.push(' ');
                }
                GearModalAction::None
            }
            KeyCode::Tab if self.is_naming_step() => {
                if !self.current_output_device.is_empty() {
                    self.link_to_current_device = !self.link_to_current_device;
                }
                GearModalAction::None
            }
            KeyCode::Char(c) if self.is_naming_step() => {
                if self.custom_name.len() < 36 {
                    self.custom_name.push(c);
                }
                GearModalAction::None
            }
            KeyCode::Backspace if self.is_naming_step() => {
                self.custom_name.pop();
                GearModalAction::None
            }
            KeyCode::Up => {
                if !self.is_naming_step() && self.selected_option > 0 {
                    self.selected_option -= 1;
                    return GearModalAction::PreviewChanged(self.build_preview_profile());
                }
                GearModalAction::None
            }
            KeyCode::Down => {
                if !self.is_naming_step() {
                    let max_idx = self
                        .options_for_step(self.current_step)
                        .len()
                        .saturating_sub(1);
                    if self.selected_option < max_idx {
                        self.selected_option += 1;
                        return GearModalAction::PreviewChanged(self.build_preview_profile());
                    }
                }
                GearModalAction::None
            }
            KeyCode::Enter => {
                if self.is_naming_step() {
                    if self.custom_name.trim().is_empty() {
                        self.custom_name = self.default_name_for_config();
                    }
                    self.is_open = false;
                    return GearModalAction::Saved(self.build_profile());
                }
                self.commit_current_step();
                self.current_step += 1;
                if self.is_naming_step() {
                    if !self.is_editing
                        && (self.custom_name.trim().is_empty()
                            || self.custom_name == "Universal Reference Gear")
                    {
                        self.custom_name = self.default_name_for_config();
                    }
                    self.selected_option = 0;
                } else {
                    self.selected_option = self.initial_option_for_step(self.current_step);
                }
                GearModalAction::PreviewChanged(self.build_preview_profile())
            }
            _ => GearModalAction::None,
        }
    }

    pub fn handle_click(&mut self, col: u16, row: u16) -> GearModalAction {
        if self.cancel_btn_rect.width > 0
            && col >= self.cancel_btn_rect.x
            && col < self.cancel_btn_rect.x + self.cancel_btn_rect.width
            && row >= self.cancel_btn_rect.y
            && row < self.cancel_btn_rect.y + self.cancel_btn_rect.height
        {
            self.is_open = false;
            return GearModalAction::Cancelled(self.original_gear.clone());
        }
        if self.back_btn_rect.width > 0
            && col >= self.back_btn_rect.x
            && col < self.back_btn_rect.x + self.back_btn_rect.width
            && row >= self.back_btn_rect.y
            && row < self.back_btn_rect.y + self.back_btn_rect.height
        {
            if self.current_step > 0 {
                self.current_step -= 1;
                self.selected_option = self.initial_option_for_step(self.current_step);
                return GearModalAction::PreviewChanged(self.build_preview_profile());
            }
            return GearModalAction::None;
        }
        if self.next_btn_rect.width > 0
            && col >= self.next_btn_rect.x
            && col < self.next_btn_rect.x + self.next_btn_rect.width
            && row >= self.next_btn_rect.y
            && row < self.next_btn_rect.y + self.next_btn_rect.height
        {
            return self.handle_key_action(KeyCode::Enter);
        }
        if self.is_naming_step()
            && self.link_checkbox_rect.width > 0
            && col >= self.link_checkbox_rect.x
            && col < self.link_checkbox_rect.x + self.link_checkbox_rect.width
            && row >= self.link_checkbox_rect.y
            && row < self.link_checkbox_rect.y + self.link_checkbox_rect.height
        {
            if !self.current_output_device.is_empty() {
                self.link_to_current_device = !self.link_to_current_device;
            }
            return GearModalAction::None;
        }
        for (idx, rect) in &self.option_hitboxes {
            if col >= rect.x
                && col < rect.x + rect.width
                && row >= rect.y
                && row < rect.y + rect.height
            {
                self.selected_option = *idx;
                return GearModalAction::PreviewChanged(self.build_preview_profile());
            }
        }
        // Clicking outside closes & restores original gear
        if self.modal_area.width > 0
            && (col < self.modal_area.x
                || col >= self.modal_area.x + self.modal_area.width
                || row < self.modal_area.y
                || row >= self.modal_area.y + self.modal_area.height)
        {
            self.is_open = false;
            return GearModalAction::Cancelled(self.original_gear.clone());
        }
        GearModalAction::None
    }

    pub fn render(&mut self, f: &mut ratatui::Frame, area: Rect, theme: &ThemePalette) {
        let popup_w = area.width.saturating_sub(6).clamp(56, 78);
        let popup_h = area.height.saturating_sub(4).clamp(15, 20);
        let popup_x = area.x + area.width.saturating_sub(popup_w) / 2;
        let popup_y = area.y + area.height.saturating_sub(popup_h) / 2;
        let popup = Rect::new(popup_x, popup_y, popup_w, popup_h);
        self.modal_area = popup;
        self.option_hitboxes.clear();
        self.back_btn_rect = Rect::default();
        self.next_btn_rect = Rect::default();
        self.cancel_btn_rect = Rect::default();
        self.link_checkbox_rect = Rect::default();

        f.render_widget(Clear, popup);

        let block = Block::default()
            .title(format!(" {} ", self.current_step_title()))
            .title_alignment(Alignment::Center)
            .borders(Borders::ALL)
            .border_type(BorderType::Rounded)
            .border_style(Style::default().fg(theme.accent));
        let inner = block.inner(popup);
        f.render_widget(block, popup);

        let chunks = Layout::default()
            .direction(Direction::Vertical)
            .constraints([
                Constraint::Length(2), // progress + live hint
                Constraint::Min(8),    // options or name/link form
                Constraint::Length(2), // footer buttons
            ])
            .split(inner);

        // Progress dots
        let mut prog_spans = vec![Span::raw("  ")];
        for step in 0..4 {
            let (sym, col) = if step < self.current_step {
                ("●", theme.success)
            } else if step == self.current_step {
                ("▸", theme.accent)
            } else {
                ("○", theme.text_dim)
            };
            prog_spans.push(Span::styled(sym, Style::default().fg(col)));
            if step < 3 {
                prog_spans.push(Span::styled(" ─── ", Style::default().fg(theme.border)));
            }
        }
        prog_spans.push(Span::styled(
            "   Live audio preview active",
            Style::default().fg(theme.text_dim),
        ));
        f.render_widget(Paragraph::new(Line::from(prog_spans)), chunks[0]);

        if !self.is_naming_step() {
            let opts = self.options_for_step(self.current_step);
            let max_desc_w = chunks[1].width.saturating_sub(32).max(18) as usize;
            let mut y = chunks[1].y;
            for (idx, (title, desc)) in opts.iter().enumerate() {
                if y >= chunks[1].y + chunks[1].height {
                    break;
                }
                let is_sel = idx == self.selected_option;
                let row_rect = Rect::new(chunks[1].x + 1, y, chunks[1].width.saturating_sub(2), 1);
                self.option_hitboxes.push((idx, row_rect));

                let marker = if is_sel { " ▸ " } else { "   " };
                let title_style = if is_sel {
                    Style::default()
                        .fg(theme.accent)
                        .add_modifier(Modifier::BOLD)
                } else {
                    Style::default().fg(theme.text)
                };
                let short_desc = if desc.chars().count() > max_desc_w {
                    let cut: String = desc.chars().take(max_desc_w.saturating_sub(1)).collect();
                    format!("{}...", cut)
                } else {
                    (*desc).to_string()
                };
                let line = Line::from(vec![
                    Span::styled(marker, title_style),
                    Span::styled(format!("{:<26}", title), title_style),
                    Span::styled(short_desc, Style::default().fg(theme.text_dim)),
                ]);
                f.render_widget(Paragraph::new(line), row_rect);
                y += 1;
            }
        } else {
            let preview = self.build_profile();
            let summary = preview.dsp_effect_summary();
            let mut lines = Vec::new();
            lines.push(Line::from(vec![
                Span::styled("  Gear Name : ", Style::default().fg(theme.text_dim)),
                Span::styled(
                    format!("{}|", self.custom_name),
                    Style::default()
                        .fg(theme.accent)
                        .add_modifier(Modifier::BOLD),
                ),
            ]));
            lines.push(Line::from(""));

            let link_row_y = chunks[1].y + 2;
            if !self.current_output_device.is_empty() {
                let check = if self.link_to_current_device {
                    "[x]"
                } else {
                    "[ ]"
                };
                let label = format!(
                    "  {} Auto-select when \"{}\" is connected",
                    check, self.current_output_device
                );
                self.link_checkbox_rect = Rect::new(chunks[1].x, link_row_y, chunks[1].width, 1);
                lines.push(Line::from(Span::styled(
                    label,
                    Style::default().fg(if self.link_to_current_device {
                        theme.success
                    } else {
                        theme.text
                    }),
                )));
            } else {
                lines.push(Line::from(Span::styled(
                    "  [ ] Connect a device to auto-link this gear",
                    Style::default().fg(theme.text_dim),
                )));
            }

            lines.push(Line::from(""));
            lines.push(Line::from(vec![
                Span::styled("  Sound Tuning : ", Style::default().fg(theme.text_dim)),
                Span::styled(
                    format!(
                        "{} · {}",
                        preview.form_factor_label(),
                        preview.tonal_label()
                    ),
                    Style::default().fg(theme.primary),
                ),
            ]));
            lines.push(Line::from(vec![
                Span::styled("  What It Does : ", Style::default().fg(theme.text_dim)),
                Span::styled(summary, Style::default().fg(theme.success)),
            ]));

            f.render_widget(Paragraph::new(lines).wrap(Wrap { trim: false }), chunks[1]);
        }

        // Footer action buttons
        let btn_y = chunks[2].y + chunks[2].height.saturating_sub(1);
        let back_lbl = if self.current_step > 0 {
            "[ Back ]"
        } else {
            ""
        };
        let next_lbl = if self.is_naming_step() {
            "[ Save Gear ]"
        } else {
            "[ Next ]"
        };
        let cancel_lbl = "[ Cancel ]";

        let mut fx = chunks[2].x + 2;
        if !back_lbl.is_empty() {
            let bw = back_lbl.chars().count() as u16;
            self.back_btn_rect = Rect::new(fx, btn_y, bw, 1);
            f.render_widget(
                Paragraph::new(Span::styled(back_lbl, Style::default().fg(theme.text_dim))),
                self.back_btn_rect,
            );
            fx += bw + 2;
        }
        let nw = next_lbl.chars().count() as u16;
        self.next_btn_rect = Rect::new(fx, btn_y, nw, 1);
        f.render_widget(
            Paragraph::new(Span::styled(
                next_lbl,
                Style::default()
                    .fg(theme.success)
                    .add_modifier(Modifier::BOLD),
            )),
            self.next_btn_rect,
        );
        fx += nw + 2;
        let cw = cancel_lbl.chars().count() as u16;
        self.cancel_btn_rect = Rect::new(fx, btn_y, cw, 1);
        f.render_widget(
            Paragraph::new(Span::styled(cancel_lbl, Style::default().fg(theme.error))),
            self.cancel_btn_rect,
        );

        let hint = if self.is_naming_step() {
            "Type name · Tab link · Enter save · Esc cancel"
        } else {
            "Up/Down or Click · Enter next · Left back · Esc cancel"
        };
        let hint_w = hint.chars().count() as u16;
        if chunks[2].x + chunks[2].width > fx + cw + hint_w + 2 {
            let hx = chunks[2].x + chunks[2].width - hint_w - 2;
            f.render_widget(
                Paragraph::new(Span::styled(hint, Style::default().fg(theme.text_dim))),
                Rect::new(hx, btn_y, hint_w, 1),
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_four_step_gear_wizard_flow_and_esc_restore() {
        let mut wizard = GearWizardModal::new();
        let original = AcousticGearProfile::default();
        wizard.open_new(&original, "Sony WH-1000XM5");
        assert!(wizard.is_open);
        assert_eq!(wizard.total_steps(), 4);
        assert_eq!(wizard.current_step, 0);

        // Select In-Ear (idx 2)
        wizard.selected_option = 2;
        assert!(matches!(
            wizard.handle_key_action(KeyCode::Enter),
            GearModalAction::PreviewChanged(_)
        ));
        assert_eq!(wizard.current_step, 1);
        assert_eq!(wizard.form_factor, GearFormFactor::InEar);

        // Select Closed-Back (idx 1)
        wizard.selected_option = 1;
        let _ = wizard.handle_key_action(KeyCode::Enter);
        assert_eq!(wizard.current_step, 2);
        assert_eq!(wizard.enclosure, GearEnclosure::ClosedBack);

        // Select Thin / Weak Bass (idx 4)
        wizard.selected_option = 4;
        let _ = wizard.handle_key_action(KeyCode::Enter);
        assert_eq!(wizard.current_step, 3);
        assert_eq!(wizard.tonal_balance, GearTonalBalance::WeakBassThin);

        // Rename and save
        wizard.custom_name = "Daily IEMs".to_string();
        match wizard.handle_key_action(KeyCode::Enter) {
            GearModalAction::Saved(saved) => {
                assert_eq!(saved.name, "Daily IEMs");
                assert_eq!(saved.linked_device.as_deref(), Some("Sony WH-1000XM5"));
                assert!(!saved.id.is_empty());
            }
            _ => panic!("Expected Saved action"),
        }
        assert!(!wizard.is_open);

        // Re-open and cancel via Esc -> restores original
        wizard.open_edit(&original, "Built-in Speakers");
        wizard.selected_option = 4;
        match wizard.handle_key_action(KeyCode::Esc) {
            GearModalAction::Cancelled(restored) => {
                assert_eq!(restored.name, original.name);
            }
            _ => panic!("Expected Cancelled action"),
        }
    }

    #[test]
    fn test_speaker_branch_uses_placement_step() {
        let mut wizard = GearWizardModal::new();
        wizard.open_new(&AcousticGearProfile::default(), "MacBook Speakers");
        // Built-in Laptop Speakers (idx 4)
        wizard.selected_option = 4;
        let _ = wizard.handle_key_action(KeyCode::Enter);
        assert_eq!(wizard.current_step, 1);
        assert!(wizard
            .current_step_title()
            .contains("Where are the speakers"));

        // Near a Wall or Corner (idx 2)
        wizard.selected_option = 2;
        let _ = wizard.handle_key_action(KeyCode::Enter);
        assert_eq!(wizard.speaker_placement, SpeakerPlacement::NearWallCorner);
    }
}
