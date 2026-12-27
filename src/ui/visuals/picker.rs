//! Visual & Layout Picker Popup Modal for Visuals Studio.
//! Transparent terminal aesthetic (`Color::Reset` bg, zero underlines),
//! family filters with Visual Art first, live preview behind the popup, and full mouse/key support.

use crossterm::event::{KeyCode, MouseButton, MouseEventKind};
use ratatui::layout::{Alignment, Constraint, Direction, Layout, Rect};
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, BorderType, Borders, Clear, Paragraph};

use crate::ui::keybinds_modal::rect_contains;
use crate::ui::theme::ThemePalette;

use super::layouts::{DashboardLayout, VisualShowcase, ALL_LAYOUTS, ALL_SHOWCASES};
use super::modes::{modes_in_family, VisualFamily, VisualGraphMode, ALL_FAMILIES};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VisualPickerTab {
    Visuals,
    Layouts,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum VisualPickerAction {
    None,
    PreviewMode(usize, VisualGraphMode),
    PreviewShowcase(VisualShowcase),
    PreviewLayout(DashboardLayout),
    Apply,
    Cancel {
        target_tile: usize,
        original_mode: VisualGraphMode,
        original_layout: DashboardLayout,
        original_tiles: [VisualGraphMode; 8],
    },
}

#[derive(Debug, Clone, Default)]
pub struct VisualPickerHitboxes {
    pub modal_rect: Rect,
    pub tab_visuals: Rect,
    pub tab_layouts: Rect,
    pub family_pills: Vec<(Rect, VisualFamily)>,
    pub item_rows: Vec<(Rect, usize)>,
    pub btn_apply: Rect,
    pub btn_cancel: Rect,
}

pub struct VisualPickerModal {
    pub is_open: bool,
    pub tab: VisualPickerTab,
    pub target_tile: usize,
    pub active_family: VisualFamily,
    pub selected_idx: usize,
    pub scroll_offset: usize,
    pub original_mode: VisualGraphMode,
    pub original_layout: DashboardLayout,
    pub original_tiles: [VisualGraphMode; 8],
    pub hitboxes: VisualPickerHitboxes,
}

impl Default for VisualPickerModal {
    fn default() -> Self {
        Self::new()
    }
}

impl VisualPickerModal {
    pub fn new() -> Self {
        Self {
            is_open: false,
            tab: VisualPickerTab::Visuals,
            target_tile: 0,
            active_family: VisualFamily::Art,
            selected_idx: 0,
            scroll_offset: 0,
            original_mode: VisualGraphMode::MirrorHorizonSpectrum,
            original_layout: DashboardLayout::StudioStage,
            original_tiles: VisualShowcase::NeonStage.tile_modes(),
            hitboxes: VisualPickerHitboxes::default(),
        }
    }

    pub fn open_visuals(
        &mut self,
        target_tile: usize,
        current_mode: VisualGraphMode,
        current_layout: DashboardLayout,
        current_tiles: [VisualGraphMode; 8],
    ) {
        self.is_open = true;
        self.tab = VisualPickerTab::Visuals;
        self.target_tile = target_tile;
        self.original_mode = current_mode;
        self.original_layout = current_layout;
        self.original_tiles = current_tiles;
        self.active_family = current_mode.family();
        let list = modes_in_family(self.active_family);
        self.selected_idx = list.iter().position(|m| *m == current_mode).unwrap_or(0);
        self.scroll_offset = 0;
    }

    pub fn open_layouts(
        &mut self,
        target_tile: usize,
        current_mode: VisualGraphMode,
        current_layout: DashboardLayout,
        current_tiles: [VisualGraphMode; 8],
    ) {
        self.is_open = true;
        self.tab = VisualPickerTab::Layouts;
        self.target_tile = target_tile;
        self.original_mode = current_mode;
        self.original_layout = current_layout;
        self.original_tiles = current_tiles;
        self.selected_idx = 0;
        self.scroll_offset = 0;
    }

    pub fn item_count(&self) -> usize {
        match self.tab {
            VisualPickerTab::Visuals => modes_in_family(self.active_family).len(),
            VisualPickerTab::Layouts => ALL_SHOWCASES.len() + ALL_LAYOUTS.len(),
        }
    }

    fn current_preview_action(&self) -> VisualPickerAction {
        match self.tab {
            VisualPickerTab::Visuals => {
                let modes = modes_in_family(self.active_family);
                if let Some(&m) = modes.get(self.selected_idx) {
                    VisualPickerAction::PreviewMode(self.target_tile, m)
                } else {
                    VisualPickerAction::None
                }
            }
            VisualPickerTab::Layouts => {
                if self.selected_idx < ALL_SHOWCASES.len() {
                    VisualPickerAction::PreviewShowcase(ALL_SHOWCASES[self.selected_idx])
                } else {
                    let li = self.selected_idx - ALL_SHOWCASES.len();
                    if let Some(&l) = ALL_LAYOUTS.get(li) {
                        VisualPickerAction::PreviewLayout(l)
                    } else {
                        VisualPickerAction::None
                    }
                }
            }
        }
    }

    fn cancel_action(&mut self) -> VisualPickerAction {
        self.is_open = false;
        VisualPickerAction::Cancel {
            target_tile: self.target_tile,
            original_mode: self.original_mode,
            original_layout: self.original_layout,
            original_tiles: self.original_tiles,
        }
    }

    pub fn handle_key(&mut self, code: KeyCode) -> VisualPickerAction {
        match code {
            KeyCode::Esc => self.cancel_action(),
            KeyCode::Enter => {
                self.is_open = false;
                VisualPickerAction::Apply
            }
            KeyCode::Tab | KeyCode::BackTab => {
                self.tab = match self.tab {
                    VisualPickerTab::Visuals => VisualPickerTab::Layouts,
                    VisualPickerTab::Layouts => VisualPickerTab::Visuals,
                };
                self.selected_idx = 0;
                self.scroll_offset = 0;
                VisualPickerAction::None
            }
            KeyCode::Left => {
                if self.tab == VisualPickerTab::Visuals {
                    let pos = ALL_FAMILIES
                        .iter()
                        .position(|f| *f == self.active_family)
                        .unwrap_or(0);
                    let prev = (pos + ALL_FAMILIES.len() - 1) % ALL_FAMILIES.len();
                    self.active_family = ALL_FAMILIES[prev];
                    self.selected_idx = 0;
                    self.scroll_offset = 0;
                    self.current_preview_action()
                } else {
                    self.tab = VisualPickerTab::Visuals;
                    self.selected_idx = 0;
                    self.scroll_offset = 0;
                    VisualPickerAction::None
                }
            }
            KeyCode::Right => {
                if self.tab == VisualPickerTab::Visuals {
                    let pos = ALL_FAMILIES
                        .iter()
                        .position(|f| *f == self.active_family)
                        .unwrap_or(0);
                    let next = (pos + 1) % ALL_FAMILIES.len();
                    self.active_family = ALL_FAMILIES[next];
                    self.selected_idx = 0;
                    self.scroll_offset = 0;
                    self.current_preview_action()
                } else {
                    VisualPickerAction::None
                }
            }
            KeyCode::Up | KeyCode::Char('k') => {
                let count = self.item_count();
                if count > 0 {
                    self.selected_idx = if self.selected_idx == 0 {
                        count - 1
                    } else {
                        self.selected_idx - 1
                    };
                }
                self.current_preview_action()
            }
            KeyCode::Down | KeyCode::Char('j') => {
                let count = self.item_count();
                if count > 0 {
                    self.selected_idx = (self.selected_idx + 1) % count;
                }
                self.current_preview_action()
            }
            _ => VisualPickerAction::None,
        }
    }

    pub fn handle_mouse(
        &mut self,
        col: u16,
        row: u16,
        kind: MouseEventKind,
        is_double_click: bool,
    ) -> VisualPickerAction {
        match kind {
            MouseEventKind::ScrollUp => self.handle_key(KeyCode::Up),
            MouseEventKind::ScrollDown => self.handle_key(KeyCode::Down),
            MouseEventKind::Down(MouseButton::Right) => self.cancel_action(),
            MouseEventKind::Down(MouseButton::Left) => {
                if rect_contains(self.hitboxes.btn_cancel, col, row)
                    || (self.hitboxes.modal_rect.width > 0
                        && !rect_contains(self.hitboxes.modal_rect, col, row))
                {
                    return self.cancel_action();
                }
                if rect_contains(self.hitboxes.btn_apply, col, row) {
                    self.is_open = false;
                    return VisualPickerAction::Apply;
                }
                if rect_contains(self.hitboxes.tab_visuals, col, row) {
                    self.tab = VisualPickerTab::Visuals;
                    self.selected_idx = 0;
                    self.scroll_offset = 0;
                    return VisualPickerAction::None;
                }
                if rect_contains(self.hitboxes.tab_layouts, col, row) {
                    self.tab = VisualPickerTab::Layouts;
                    self.selected_idx = 0;
                    self.scroll_offset = 0;
                    return VisualPickerAction::None;
                }
                if self.tab == VisualPickerTab::Visuals {
                    for (rect, fam) in &self.hitboxes.family_pills {
                        if rect_contains(*rect, col, row) {
                            self.active_family = *fam;
                            self.selected_idx = 0;
                            self.scroll_offset = 0;
                            return self.current_preview_action();
                        }
                    }
                }
                for (rect, idx) in &self.hitboxes.item_rows {
                    if rect_contains(*rect, col, row) {
                        self.selected_idx = *idx;
                        if is_double_click {
                            let preview = self.current_preview_action();
                            self.is_open = false;
                            return match preview {
                                VisualPickerAction::None => VisualPickerAction::Apply,
                                other => other,
                            };
                        }
                        return self.current_preview_action();
                    }
                }
                VisualPickerAction::None
            }
            _ => VisualPickerAction::None,
        }
    }

    pub fn render(&mut self, f: &mut ratatui::Frame, full_area: Rect, theme: &ThemePalette) {
        if !self.is_open || full_area.width < 40 || full_area.height < 14 {
            return;
        }
        let modal_w = (full_area.width.saturating_sub(8)).clamp(48, 86);
        let modal_h = (full_area.height.saturating_sub(4)).clamp(14, 24);
        let modal_x = full_area.x + full_area.width.saturating_sub(modal_w) / 2;
        let modal_y = full_area.y + full_area.height.saturating_sub(modal_h) / 2;
        let modal_rect = Rect::new(modal_x, modal_y, modal_w, modal_h);

        self.hitboxes = VisualPickerHitboxes::default();
        self.hitboxes.modal_rect = modal_rect;

        f.render_widget(Clear, modal_rect);

        let block = Block::default()
            .title(Span::styled(
                format!(" Visuals Studio Picker (Tile {}) ", self.target_tile + 1),
                Style::default()
                    .fg(theme.accent)
                    .add_modifier(Modifier::BOLD),
            ))
            .borders(Borders::ALL)
            .border_type(BorderType::Rounded)
            .border_style(Style::default().fg(theme.primary));
        let inner = block.inner(modal_rect);
        f.render_widget(block, modal_rect);

        let sections = Layout::default()
            .direction(Direction::Vertical)
            .constraints([
                Constraint::Length(1), // Tabs row
                Constraint::Length(1), // Family filter pills (or subtitle)
                Constraint::Min(5),    // Main list + details split
                Constraint::Length(2), // Footer buttons + tip
            ])
            .split(inner);

        // 1. Tabs row
        let tab_v_lbl = "[ Visuals (44) ]";
        let tab_l_lbl = "[ Layouts & Showcases (11 / 6) ]";
        let mut tx = sections[0].x + 1;
        let vw = tab_v_lbl.chars().count() as u16;
        let lw = tab_l_lbl.chars().count() as u16;
        self.hitboxes.tab_visuals = Rect::new(tx, sections[0].y, vw, 1);
        tx = tx.saturating_add(vw + 3);
        if tx + lw <= sections[0].x + sections[0].width {
            self.hitboxes.tab_layouts = Rect::new(tx, sections[0].y, lw, 1);
        }
        let tab_line = Line::from(vec![
            Span::raw(" "),
            Span::styled(
                tab_v_lbl,
                Style::default()
                    .fg(if self.tab == VisualPickerTab::Visuals {
                        theme.accent
                    } else {
                        theme.text_dim
                    })
                    .add_modifier(if self.tab == VisualPickerTab::Visuals {
                        Modifier::BOLD
                    } else {
                        Modifier::empty()
                    }),
            ),
            Span::raw("   "),
            Span::styled(
                tab_l_lbl,
                Style::default()
                    .fg(if self.tab == VisualPickerTab::Layouts {
                        theme.accent
                    } else {
                        theme.text_dim
                    })
                    .add_modifier(if self.tab == VisualPickerTab::Layouts {
                        Modifier::BOLD
                    } else {
                        Modifier::empty()
                    }),
            ),
        ]);
        f.render_widget(Paragraph::new(tab_line), sections[0]);

        // 2. Family pills or Layout subtitle
        if self.tab == VisualPickerTab::Visuals {
            let mut spans = vec![Span::raw(" ")];
            let mut px = sections[1].x + 1;
            let max_x = sections[1].x + sections[1].width;
            for &fam in &ALL_FAMILIES {
                let lbl = if fam == VisualFamily::Art {
                    format!("{} ({})", fam.label(), fam.count())
                } else {
                    fam.label().to_string()
                };
                let pill = if fam == self.active_family {
                    format!("[{}]", lbl)
                } else {
                    format!(" {} ", lbl)
                };
                let pw = pill.chars().count() as u16;
                if px + pw <= max_x {
                    self.hitboxes
                        .family_pills
                        .push((Rect::new(px, sections[1].y, pw, 1), fam));
                }
                let style = if fam == self.active_family {
                    Style::default()
                        .fg(theme.primary)
                        .add_modifier(Modifier::BOLD)
                } else {
                    Style::default().fg(theme.text_dim)
                };
                spans.push(Span::styled(pill, style));
                spans.push(Span::raw(" "));
                px = px.saturating_add(pw + 1);
            }
            f.render_widget(Paragraph::new(Line::from(spans)), sections[1]);
        } else {
            f.render_widget(
                Paragraph::new(Line::from(Span::styled(
                    " Curated Showcases pair each layout with visuals matched to tile proportions.",
                    Style::default().fg(theme.text_dim),
                ))),
                sections[1],
            );
        }

        // 3. Body split (left list + right details)
        let panes = Layout::default()
            .direction(Direction::Horizontal)
            .constraints([Constraint::Percentage(56), Constraint::Percentage(44)])
            .split(sections[2]);

        let list_block = Block::default()
            .borders(Borders::ALL)
            .border_type(BorderType::Rounded)
            .border_style(Style::default().fg(theme.border));
        let list_inner = list_block.inner(panes[0]);
        f.render_widget(list_block, panes[0]);

        let detail_block = Block::default()
            .title(Span::styled(
                " Details ",
                Style::default()
                    .fg(theme.secondary)
                    .add_modifier(Modifier::BOLD),
            ))
            .borders(Borders::ALL)
            .border_type(BorderType::Rounded)
            .border_style(Style::default().fg(theme.border));
        let detail_inner = detail_block.inner(panes[1]);
        f.render_widget(detail_block, panes[1]);

        let visible_h = list_inner.height as usize;
        if self.selected_idx < self.scroll_offset {
            self.scroll_offset = self.selected_idx;
        } else if visible_h > 0 && self.selected_idx >= self.scroll_offset + visible_h {
            self.scroll_offset = self.selected_idx + 1 - visible_h;
        }

        let lw_inner = list_inner.width as usize;
        let mut list_lines = Vec::with_capacity(visible_h);
        let mut detail_lines: Vec<Line<'static>> = Vec::new();

        match self.tab {
            VisualPickerTab::Visuals => {
                let modes = modes_in_family(self.active_family);
                for (row_i, (idx, m)) in modes
                    .iter()
                    .enumerate()
                    .skip(self.scroll_offset)
                    .take(visible_h)
                    .enumerate()
                {
                    let is_sel = idx == self.selected_idx;
                    let badge = m.tile_fit().badge();
                    let name_w = lw_inner.saturating_sub(badge.len() + 4);
                    let short = m.short_label();
                    let display: String = short.chars().take(name_w).collect();
                    let pad = name_w.saturating_sub(display.chars().count());
                    let style = if is_sel {
                        Style::default()
                            .fg(theme.accent)
                            .add_modifier(Modifier::BOLD)
                    } else {
                        Style::default().fg(theme.text)
                    };
                    list_lines.push(Line::from(vec![
                        Span::styled(if is_sel { "> " } else { "  " }, style),
                        Span::styled(format!("{}{}", display, " ".repeat(pad)), style),
                        Span::styled(
                            format!(" {}", badge),
                            Style::default().fg(if is_sel {
                                theme.primary
                            } else {
                                theme.text_dim
                            }),
                        ),
                    ]));
                    self.hitboxes.item_rows.push((
                        Rect::new(
                            list_inner.x,
                            list_inner.y + row_i as u16,
                            list_inner.width,
                            1,
                        ),
                        idx,
                    ));
                }

                if let Some(m) = modes.get(self.selected_idx) {
                    detail_lines.push(Line::from(Span::styled(
                        format!(" {}", m.label()),
                        Style::default()
                            .fg(theme.accent)
                            .add_modifier(Modifier::BOLD),
                    )));
                    detail_lines.push(Line::from(""));
                    detail_lines.push(Line::from(vec![
                        Span::styled(" Target:  ", Style::default().fg(theme.text_dim)),
                        Span::styled(
                            format!("Tile {}", self.target_tile + 1),
                            Style::default().fg(theme.text),
                        ),
                    ]));
                    detail_lines.push(Line::from(vec![
                        Span::styled(" Family:  ", Style::default().fg(theme.text_dim)),
                        Span::styled(m.family().label(), Style::default().fg(theme.primary)),
                    ]));
                    detail_lines.push(Line::from(vec![
                        Span::styled(" Best Fit:", Style::default().fg(theme.text_dim)),
                        Span::styled(
                            format!(" {}", m.tile_fit().badge()),
                            Style::default().fg(theme.success),
                        ),
                    ]));
                    detail_lines.push(Line::from(""));
                    detail_lines.push(Line::from(Span::styled(
                        " Palette:",
                        Style::default().fg(theme.text_dim),
                    )));
                    detail_lines.push(Line::from(Span::styled(
                        format!(" {}", m.palette_summary()),
                        Style::default().fg(theme.text),
                    )));
                    detail_lines.push(Line::from(""));
                    detail_lines.push(Line::from(Span::styled(
                        " Live preview updates on your tile behind this popup.",
                        Style::default().fg(theme.text_dim),
                    )));
                }
            }
            VisualPickerTab::Layouts => {
                let mut entries: Vec<(bool, String, String)> = Vec::new();
                for sc in ALL_SHOWCASES {
                    entries.push((true, sc.label().to_string(), "[Mix]".to_string()));
                }
                for ly in ALL_LAYOUTS {
                    entries.push((
                        false,
                        ly.label().to_string(),
                        format!("[{}]", ly.tile_count()),
                    ));
                }
                for (row_i, (idx, (is_showcase, title, badge))) in entries
                    .iter()
                    .enumerate()
                    .skip(self.scroll_offset)
                    .take(visible_h)
                    .enumerate()
                {
                    let is_sel = idx == self.selected_idx;
                    let name_w = lw_inner.saturating_sub(badge.len() + 4);
                    let display: String = title.chars().take(name_w).collect();
                    let pad = name_w.saturating_sub(display.chars().count());
                    let fg = if is_sel {
                        theme.accent
                    } else if *is_showcase {
                        theme.success
                    } else {
                        theme.text
                    };
                    let style = Style::default().fg(fg).add_modifier(if is_sel {
                        Modifier::BOLD
                    } else {
                        Modifier::empty()
                    });
                    list_lines.push(Line::from(vec![
                        Span::styled(if is_sel { "> " } else { "  " }, style),
                        Span::styled(format!("{}{}", display, " ".repeat(pad)), style),
                        Span::styled(format!(" {}", badge), Style::default().fg(theme.text_dim)),
                    ]));
                    self.hitboxes.item_rows.push((
                        Rect::new(
                            list_inner.x,
                            list_inner.y + row_i as u16,
                            list_inner.width,
                            1,
                        ),
                        idx,
                    ));
                }

                if self.selected_idx < ALL_SHOWCASES.len() {
                    let sc = ALL_SHOWCASES[self.selected_idx];
                    detail_lines.push(Line::from(Span::styled(
                        format!(" {}", sc.label()),
                        Style::default()
                            .fg(theme.success)
                            .add_modifier(Modifier::BOLD),
                    )));
                    detail_lines.push(Line::from(""));
                    detail_lines.push(Line::from(Span::styled(
                        format!(" Layout: {}", sc.layout().label()),
                        Style::default().fg(theme.primary),
                    )));
                    detail_lines.push(Line::from(""));
                    detail_lines.push(Line::from(Span::styled(
                        format!(" {}", sc.vibe()),
                        Style::default().fg(theme.text),
                    )));
                } else {
                    let li = self.selected_idx - ALL_SHOWCASES.len();
                    if let Some(ly) = ALL_LAYOUTS.get(li) {
                        detail_lines.push(Line::from(Span::styled(
                            format!(" {}", ly.label()),
                            Style::default()
                                .fg(theme.accent)
                                .add_modifier(Modifier::BOLD),
                        )));
                        detail_lines.push(Line::from(""));
                        detail_lines.push(Line::from(Span::styled(
                            format!(" Tiles: {}", ly.tile_count()),
                            Style::default().fg(theme.primary),
                        )));
                        detail_lines.push(Line::from(""));
                        detail_lines.push(Line::from(Span::styled(
                            format!(" {}", ly.description()),
                            Style::default().fg(theme.text),
                        )));
                    }
                }
            }
        }

        f.render_widget(Paragraph::new(list_lines), list_inner);
        f.render_widget(
            Paragraph::new(detail_lines).wrap(ratatui::widgets::Wrap { trim: false }),
            detail_inner,
        );

        // 4. Footer buttons
        let apply_lbl = "[ Apply & Close ]";
        let cancel_lbl = "[ Cancel ]";
        let aw = apply_lbl.chars().count() as u16;
        let cw = cancel_lbl.chars().count() as u16;
        let fx = sections[3].x + 1;
        self.hitboxes.btn_apply = Rect::new(fx, sections[3].y, aw, 1);
        self.hitboxes.btn_cancel = Rect::new(fx + aw + 2, sections[3].y, cw, 1);

        let footer_lines = vec![
            Line::from(vec![
                Span::raw(" "),
                Span::styled(
                    apply_lbl,
                    Style::default()
                        .fg(theme.success)
                        .add_modifier(Modifier::BOLD),
                ),
                Span::raw("  "),
                Span::styled(cancel_lbl, Style::default().fg(theme.text_dim)),
            ]),
            Line::from(Span::styled(
                " Arrows: Browse  Left/Right: Family  Tab: Layouts  Enter: Apply  Esc: Cancel",
                Style::default().fg(theme.text_dim),
            )),
        ];
        f.render_widget(
            Paragraph::new(footer_lines).alignment(Alignment::Left),
            sections[3],
        );
    }
}
