//! Clean, Tabbed, Mouse-Clickable Keybinds & Shortcuts Popup for Orchestria.
//!
//! Inspired by Phaenna & Solus `help.rs`: replaces verbose bottom keybind bars
//! across all workspaces and modals with a single `[ Keybinds ]` button (or `?`).

use ratatui::{
    layout::{Constraint, Direction, Layout, Rect},
    style::{Modifier, Style},
    text::{Line, Span},
    widgets::{Block, BorderType, Borders, Clear, Paragraph},
    Frame,
};

use super::theme::ThemePalette;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeybindsCategory {
    Downloads,
    ReleasePicker,
    SoundEq,
    Streaming,
    All,
}

impl KeybindsCategory {
    pub const ALL: [Self; 5] = [
        Self::Downloads,
        Self::ReleasePicker,
        Self::SoundEq,
        Self::Streaming,
        Self::All,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Downloads => "Downloads",
            Self::ReleasePicker => "Pick a Download",
            Self::SoundEq => "Sound & EQ",
            Self::Streaming => "Streaming",
            Self::All => "All",
        }
    }

    pub fn next(self) -> Self {
        let idx = Self::ALL.iter().position(|&c| c == self).unwrap_or(0);
        Self::ALL[(idx + 1) % Self::ALL.len()]
    }

    pub fn prev(self) -> Self {
        let idx = Self::ALL.iter().position(|&c| c == self).unwrap_or(0);
        Self::ALL[(idx + Self::ALL.len() - 1) % Self::ALL.len()]
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeybindsHit {
    SelectCategory(KeybindsCategory),
    Close,
    QuickSearch,
    QuickSoulseek,
    QuickTheme,
    QuickQuit,
}

#[derive(Debug, Clone)]
pub struct KeybindsModalState {
    pub is_open: bool,
    pub category: KeybindsCategory,
    pub scroll: usize,
    pub max_scroll: usize,
    pub modal_rect: Rect,
    pub hitboxes: Vec<(Rect, KeybindsHit)>,
}

impl Default for KeybindsModalState {
    fn default() -> Self {
        Self::new()
    }
}

impl KeybindsModalState {
    pub fn new() -> Self {
        Self {
            is_open: false,
            category: KeybindsCategory::Downloads,
            scroll: 0,
            max_scroll: 0,
            modal_rect: Rect::default(),
            hitboxes: Vec::new(),
        }
    }

    pub fn open(&mut self, category: KeybindsCategory) {
        self.is_open = true;
        self.category = category;
        self.scroll = 0;
    }

    pub fn close(&mut self) {
        self.is_open = false;
        self.scroll = 0;
    }

    pub fn toggle(&mut self, category: KeybindsCategory) {
        if self.is_open {
            self.close();
        } else {
            self.open(category);
        }
    }

    pub fn select_category(&mut self, category: KeybindsCategory) {
        if self.category != category {
            self.category = category;
            self.scroll = 0;
        }
    }

    pub fn next_category(&mut self) {
        self.select_category(self.category.next());
    }

    pub fn prev_category(&mut self) {
        self.select_category(self.category.prev());
    }

    pub fn scroll_up(&mut self, lines: usize) {
        self.scroll = self.scroll.saturating_sub(lines);
    }

    pub fn scroll_down(&mut self, lines: usize) {
        self.scroll = (self.scroll + lines).min(self.max_scroll);
    }

    pub fn hit_test(&self, col: u16, row: u16) -> Option<KeybindsHit> {
        for (rect, hit) in &self.hitboxes {
            if rect_contains(*rect, col, row) {
                return Some(*hit);
            }
        }
        None
    }

    pub fn contains(&self, col: u16, row: u16) -> bool {
        rect_contains(self.modal_rect, col, row)
    }
}

enum HelpRow {
    Section(&'static str),
    Binding(&'static str, &'static str),
    Blank,
}

fn rows_for_category(category: KeybindsCategory) -> Vec<HelpRow> {
    let mut rows = Vec::new();

    let push_downloads = |r: &mut Vec<HelpRow>| {
        r.push(HelpRow::Section("Downloads & Queue"));
        r.push(HelpRow::Binding(
            "S / Click +",
            "Open Search & Download window",
        ));
        r.push(HelpRow::Binding(
            "Ctrl+V (Paste)",
            "Paste any music link directly into Search & Download",
        ));
        r.push(HelpRow::Binding(
            "Right-Click",
            "Open quick actions menu on any track or empty area",
        ));
        r.push(HelpRow::Binding(
            "↑ / ↓ / j / k / Click",
            "Select a job in the download queue",
        ));
        r.push(HelpRow::Binding(
            "Enter / Double-click",
            "Open the selected job or click its action button",
        ));
        r.push(HelpRow::Binding(
            "E",
            "Enhance audio quality of the selected track",
        ));
        r.push(HelpRow::Binding(
            "D / Delete",
            "Remove selected track from queue",
        ));
        r.push(HelpRow::Binding(
            "A / Click Pill",
            "Open Soulseek Account & Sharing settings",
        ));
        r.push(HelpRow::Binding("F5 / W", "Reconnect Soulseek"));
        r.push(HelpRow::Binding(
            "1 / 2 / 3",
            "Switch between Downloads, EQ, and Audio Player",
        ));
    };

    let push_picker = |r: &mut Vec<HelpRow>| {
        r.push(HelpRow::Section("Pick a Download (Release List)"));
        r.push(HelpRow::Binding(
            "↑ / ↓ / Scroll",
            "Move through available files",
        ));
        r.push(HelpRow::Binding(
            "PgUp / PgDn",
            "Jump a full page up or down",
        ));
        r.push(HelpRow::Binding(
            "Enter",
            "Download the selected track or album",
        ));
        r.push(HelpRow::Binding(
            "Tab / Space",
            "Switch between Single Track and Full Album",
        ));
        r.push(HelpRow::Binding(
            "Right-Click",
            "Open actions menu (copy file/peer, block peer, download)",
        ));
        r.push(HelpRow::Binding(
            "V",
            "Check audio quality (verify authentic lossless)",
        ));
        r.push(HelpRow::Binding("T", "Use Fast Web Download instead"));
        r.push(HelpRow::Binding(
            "S",
            "Change sort order (Fastest, Best Quality, Smallest)",
        ));
        r.push(HelpRow::Binding(
            "D",
            "Pick multi-swarm search depth (1, 2, 3, 5, or 8 swarms)",
        ));
        r.push(HelpRow::Binding(
            "M",
            "Search More across swarms (or stop active deep search)",
        ));
        r.push(HelpRow::Binding(
            "/",
            "Filter results by artist, title, or format",
        ));
        r.push(HelpRow::Binding("C", "Clear the picker filter"));
        r.push(HelpRow::Binding("F2 / E", "Edit search query"));
        r.push(HelpRow::Binding(
            "Esc",
            "Close editor or return to Queue with results saved",
        ));
    };

    let push_sound_eq = |r: &mut Vec<HelpRow>| {
        r.push(HelpRow::Section("Sound & System EQ"));
        r.push(HelpRow::Binding(
            "X",
            "Turn System-Wide Sound Engine ON or OFF",
        ));
        r.push(HelpRow::Binding("← / →", "Select frequency band"));
        r.push(HelpRow::Binding("↑ / ↓", "Raise or lower selected EQ band"));
        r.push(HelpRow::Binding(
            "1-5 / Click Tab",
            "Switch between 10-Band EQ, Sound Enhancer, Audio Output, Presets & Visuals",
        ));
        r.push(HelpRow::Binding(
            "H (Audio Output)",
            "Open Listening Level Estimate, comfort target & gear calibration",
        ));
        r.push(HelpRow::Binding(
            "s / :audio",
            "Open Advanced Audio Settings (Automatic / Manual buffering)",
        ));
        r.push(HelpRow::Binding(
            "d / :audio-details",
            "Open Audio Diagnostics & Recovery Details",
        ));
        r.push(HelpRow::Binding(
            "R (Audio Output)",
            "Re-Sync software buffer timing (or Recover Audio when unavailable)",
        ));
        r.push(HelpRow::Binding(
            "Tab / Click",
            "Switch Sound Enhancer categories (Tone, Polish, Analog, Gaming)",
        ));
        r.push(HelpRow::Binding(
            "Ctrl+D",
            "Switch sound flavor (DAC character)",
        ));
        r.push(HelpRow::Binding("Shift+G", "Toggle Low-Delay Game Mode"));
        r.push(HelpRow::Binding(
            "Shift+S",
            "Save current EQ settings as a preset",
        ));
        r.push(HelpRow::Binding("Shift+R", "Reset EQ bands to flat"));
        r.push(HelpRow::Binding(
            "Right-Click",
            "Open quick Sound & EQ actions menu",
        ));
        r.push(HelpRow::Blank);
        r.push(HelpRow::Section("Visuals Studio"));
        r.push(HelpRow::Binding(
            "Right-Click Tile",
            "Open tile menu (Pick Visual, Layout, Showcase, Zoom)",
        ));
        r.push(HelpRow::Binding(
            "Left / Double-Click",
            "Focus tile / Maximize or restore tile",
        ));
        r.push(HelpRow::Binding(
            "Scroll Over Tile",
            "Cycle visual mode on hovered tile",
        ));
        r.push(HelpRow::Binding("Tab / ← / →", "Move focus between tiles"));
        r.push(HelpRow::Binding("P", "Open Visual & Layout Picker popup"));
        r.push(HelpRow::Binding(
            "V / B",
            "Next or previous visual on focused tile",
        ));
        r.push(HelpRow::Binding("L", "Switch layout & curated showcase"));
        r.push(HelpRow::Binding("Z", "Maximize or restore focused tile"));
        r.push(HelpRow::Binding(
            "R",
            "Reset to default Neon Stage showcase",
        ));
    };

    let push_streaming = |r: &mut Vec<HelpRow>| {
        r.push(HelpRow::Section("Streaming Player"));
        r.push(HelpRow::Binding(
            "S",
            "Search music across connected services",
        ));
        r.push(HelpRow::Binding("Enter", "Play selected track now"));
        r.push(HelpRow::Binding("Space", "Play or pause playback"));
        r.push(HelpRow::Binding("N / P", "Next or previous track"));
        r.push(HelpRow::Binding("Z / R", "Toggle Shuffle or Repeat"));
        r.push(HelpRow::Binding(
            "V / Click Viz",
            "Switch visualizer style (Wave, Bars, Mirror)",
        ));
        r.push(HelpRow::Binding(
            "O / [ Sort ▾ ]",
            "Open Sort & Partition dropdown (Platform & Playlist groups)",
        ));
        r.push(HelpRow::Binding(
            "L",
            "Manage saved playlists (check multiple to mix!)",
        ));
        r.push(HelpRow::Binding("C", "Clear play queue"));
        r.push(HelpRow::Binding("D / Delete", "Remove track from queue"));
        r.push(HelpRow::Binding(
            "Right-Click",
            "Open playback actions menu",
        ));
    };

    let push_general = |r: &mut Vec<HelpRow>| {
        r.push(HelpRow::Section("General & Navigation"));
        r.push(HelpRow::Binding(
            "M / Click Tab",
            "Switch workspace (Downloads, EQ & Sound, Stream)",
        ));
        r.push(HelpRow::Binding(
            "\\ / :settings",
            "Open Settings popup with workstation subtabs",
        ));
        r.push(HelpRow::Binding(
            "? / [ Keybinds ]",
            "Open or close this shortcuts window",
        ));
        r.push(HelpRow::Binding("T", "Switch color theme"));
        r.push(HelpRow::Binding(":", "Open quick command bar"));
        r.push(HelpRow::Binding(
            ":layout / Right-click",
            "Adjust a workstation tab, preview and reset its layout",
        ));
        r.push(HelpRow::Binding("Esc", "Close active popup or menu"));
        r.push(HelpRow::Binding("Ctrl+L", "Refresh full screen display"));
        r.push(HelpRow::Binding("Ctrl+C", "Quit Orchestria cleanly"));
    };

    match category {
        KeybindsCategory::Downloads => {
            push_downloads(&mut rows);
            rows.push(HelpRow::Blank);
            push_general(&mut rows);
        }
        KeybindsCategory::ReleasePicker => {
            push_picker(&mut rows);
            rows.push(HelpRow::Blank);
            push_general(&mut rows);
        }
        KeybindsCategory::SoundEq => {
            push_sound_eq(&mut rows);
            rows.push(HelpRow::Blank);
            push_general(&mut rows);
        }
        KeybindsCategory::Streaming => {
            push_streaming(&mut rows);
            rows.push(HelpRow::Blank);
            push_general(&mut rows);
        }
        KeybindsCategory::All => {
            push_downloads(&mut rows);
            rows.push(HelpRow::Blank);
            push_picker(&mut rows);
            rows.push(HelpRow::Blank);
            push_sound_eq(&mut rows);
            rows.push(HelpRow::Blank);
            push_streaming(&mut rows);
            rows.push(HelpRow::Blank);
            push_general(&mut rows);
        }
    }

    rows
}

pub fn render_keybinds_modal(
    f: &mut Frame,
    area: Rect,
    state: &mut KeybindsModalState,
    theme: &ThemePalette,
) {
    state.hitboxes.clear();

    let width = area.width.saturating_sub(4).min(92).max(46.min(area.width));
    let height = area
        .height
        .saturating_sub(4)
        .min(30)
        .max(14.min(area.height));
    let x = area.x + area.width.saturating_sub(width) / 2;
    let y = area.y + area.height.saturating_sub(height) / 2;
    let modal_rect = Rect::new(x, y, width, height);
    state.modal_rect = modal_rect;

    f.render_widget(Clear, modal_rect);

    let rows = rows_for_category(state.category);
    let total_rows = rows.len();

    // Inner layout: tabs(1) + divider(1) + body(Min(5)) + divider(1) + quickbar(1)
    let inner_height = modal_rect.height.saturating_sub(2) as usize;
    let viewport_rows = inner_height.saturating_sub(4).max(1);
    state.max_scroll = total_rows.saturating_sub(viewport_rows);
    if state.scroll > state.max_scroll {
        state.scroll = state.max_scroll;
    }

    let first_vis = if total_rows == 0 { 0 } else { state.scroll + 1 };
    let last_vis = (state.scroll + viewport_rows).min(total_rows);

    let title_left = if total_rows > viewport_rows {
        format!(
            " ◈ Keybinds & Shortcuts · {}-{} of {} · Scroll ↑/↓ ",
            first_vis, last_vis, total_rows
        )
    } else {
        " ◈ Keybinds & Shortcuts ".to_string()
    };

    let close_label = " [ Close ] ";
    let block = Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(Style::default().fg(theme.secondary))
        .title(Span::styled(
            title_left,
            Style::default()
                .fg(theme.accent)
                .add_modifier(Modifier::BOLD),
        ))
        .title_top(
            Line::from(Span::styled(
                close_label,
                Style::default()
                    .fg(theme.error)
                    .add_modifier(Modifier::BOLD),
            ))
            .right_aligned(),
        );

    let inner = block.inner(modal_rect);
    f.render_widget(block, modal_rect);

    // Record clickable `[ Close ]` rect in top-right border
    let close_w = close_label.len() as u16;
    if modal_rect.width > close_w + 2 {
        let close_rect = Rect::new(
            modal_rect.x + modal_rect.width - close_w - 1,
            modal_rect.y,
            close_w,
            1,
        );
        state.hitboxes.push((close_rect, KeybindsHit::Close));
    }

    let sections = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(1), // Category tabs
            Constraint::Length(1), // Divider
            Constraint::Min(1),    // Scrollable shortcuts list
            Constraint::Length(1), // Divider
            Constraint::Length(1), // Quick Open bar
        ])
        .split(inner);

    // 1. Category tabs with click hitboxes
    let mut tab_spans: Vec<Span> = Vec::new();
    let mut cursor_x = sections[0].x + 1;
    tab_spans.push(Span::raw(" "));
    for cat in KeybindsCategory::ALL {
        let active = cat == state.category;
        let text = if active {
            format!("[ {} ]", cat.label())
        } else {
            format!(" {} ", cat.label())
        };
        let w = text.chars().count() as u16;
        if cursor_x + w <= sections[0].x + sections[0].width {
            let rect = Rect::new(cursor_x, sections[0].y, w, 1);
            state
                .hitboxes
                .push((rect, KeybindsHit::SelectCategory(cat)));
            let style = if active {
                Style::default()
                    .fg(theme.accent)
                    .add_modifier(Modifier::BOLD)
            } else {
                Style::default().fg(theme.text_dim)
            };
            tab_spans.push(Span::styled(text, style));
            tab_spans.push(Span::raw(" "));
            cursor_x = cursor_x.saturating_add(w + 1);
        }
    }
    f.render_widget(Paragraph::new(Line::from(tab_spans)), sections[0]);

    // 2. Top Divider
    let rule = "─".repeat(inner.width.saturating_sub(2) as usize);
    let divider_line = Line::from(Span::styled(
        format!(" {}", rule),
        Style::default().fg(theme.text_dim),
    ));
    f.render_widget(Paragraph::new(divider_line.clone()), sections[1]);

    // 3. Scrollable Shortcut List + Right-edge Scrollbar
    let body_area = sections[2];
    let key_col_w = 20usize.min(body_area.width.saturating_sub(14) as usize);
    let show_scrollbar = total_rows > viewport_rows && body_area.width > 8;
    let thumb_h = if total_rows > 0 {
        ((viewport_rows * viewport_rows) / total_rows).max(1)
    } else {
        1
    };
    let thumb_top = if state.max_scroll > 0 {
        (state.scroll * viewport_rows.saturating_sub(thumb_h)) / state.max_scroll
    } else {
        0
    };

    let mut body_lines: Vec<Line> = Vec::with_capacity(viewport_rows);
    let content_w = if show_scrollbar {
        body_area.width.saturating_sub(3) as usize
    } else {
        body_area.width.saturating_sub(2) as usize
    };

    for row_idx in 0..viewport_rows {
        let data_idx = state.scroll + row_idx;
        let scroll_glyph = if show_scrollbar {
            if row_idx >= thumb_top && row_idx < thumb_top + thumb_h {
                Span::styled("█", Style::default().fg(theme.secondary))
            } else {
                Span::styled("│", Style::default().fg(theme.text_dim))
            }
        } else {
            Span::raw("")
        };

        if let Some(row) = rows.get(data_idx) {
            match row {
                HelpRow::Section(title) => {
                    let padded = pad_to_width(&format!(" {}", title), content_w);
                    body_lines.push(Line::from(vec![
                        Span::styled(
                            padded,
                            Style::default()
                                .fg(theme.primary)
                                .add_modifier(Modifier::BOLD),
                        ),
                        Span::raw(" "),
                        scroll_glyph,
                    ]));
                }
                HelpRow::Binding(key, desc) => {
                    let key_str = format!("   {:width$}", key, width = key_col_w);
                    let desc_budget = content_w.saturating_sub(key_str.chars().count() + 3);
                    let desc_str = pad_to_width(desc, desc_budget);
                    body_lines.push(Line::from(vec![
                        Span::styled(
                            key_str,
                            Style::default()
                                .fg(theme.accent)
                                .add_modifier(Modifier::BOLD),
                        ),
                        Span::styled(" │ ", Style::default().fg(theme.text_dim)),
                        Span::styled(desc_str, Style::default().fg(theme.text)),
                        Span::raw(" "),
                        scroll_glyph,
                    ]));
                }
                HelpRow::Blank => {
                    body_lines.push(Line::from(vec![
                        Span::raw(" ".repeat(content_w)),
                        Span::raw(" "),
                        scroll_glyph,
                    ]));
                }
            }
        } else {
            body_lines.push(Line::from(vec![
                Span::raw(" ".repeat(content_w)),
                Span::raw(" "),
                scroll_glyph,
            ]));
        }
    }
    f.render_widget(Paragraph::new(body_lines), body_area);

    // 4. Bottom Divider
    f.render_widget(Paragraph::new(divider_line), sections[3]);

    // 5. Quick Open Footer Bar
    let quick_area = sections[4];
    let mut quick_spans: Vec<Span> = Vec::new();
    let prefix = " Quick Open: ";
    quick_spans.push(Span::styled(prefix, Style::default().fg(theme.text_dim)));
    let mut qx = quick_area.x + prefix.len() as u16;

    let quick_buttons = [
        ("[ Search (S) ]", KeybindsHit::QuickSearch, theme.secondary),
        (
            "[ Soulseek (A) ]",
            KeybindsHit::QuickSoulseek,
            theme.success,
        ),
        ("[ Theme (T) ]", KeybindsHit::QuickTheme, theme.accent),
        ("[ Quit ]", KeybindsHit::QuickQuit, theme.error),
    ];

    for (label, hit, color) in quick_buttons {
        let w = label.chars().count() as u16;
        if qx + w <= quick_area.x + quick_area.width {
            state
                .hitboxes
                .push((Rect::new(qx, quick_area.y, w, 1), hit));
            quick_spans.push(Span::styled(
                label,
                Style::default().fg(color).add_modifier(Modifier::BOLD),
            ));
            quick_spans.push(Span::raw("  "));
            qx = qx.saturating_add(w + 2);
        }
    }
    f.render_widget(Paragraph::new(Line::from(quick_spans)), quick_area);
}

fn pad_to_width(s: &str, width: usize) -> String {
    let chars: Vec<char> = s.chars().collect();
    if chars.len() > width {
        if width <= 1 {
            chars.into_iter().take(width).collect()
        } else {
            let mut out: String = chars.into_iter().take(width - 1).collect();
            out.push('…');
            out
        }
    } else {
        let mut out = String::with_capacity(width);
        out.push_str(s);
        for _ in 0..(width - chars.len()) {
            out.push(' ');
        }
        out
    }
}

pub fn rect_contains(rect: Rect, col: u16, row: u16) -> bool {
    rect.width > 0
        && rect.height > 0
        && col >= rect.x
        && col < rect.x.saturating_add(rect.width)
        && row >= rect.y
        && row < rect.y.saturating_add(rect.height)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::theme::ThemeKind;
    use ratatui::{backend::TestBackend, Terminal};

    #[test]
    fn test_keybinds_modal_renders_standard_and_compact_with_hitboxes() {
        let theme = ThemePalette::for_kind(ThemeKind::CyberpunkNeon);

        for (w, h) in [(140u16, 40u16), (90u16, 26u16)] {
            let backend = TestBackend::new(w, h);
            let mut terminal = Terminal::new(backend).unwrap();
            let mut state = KeybindsModalState::new();
            state.open(KeybindsCategory::All);

            terminal
                .draw(|f| {
                    render_keybinds_modal(f, f.area(), &mut state, &theme);
                })
                .unwrap();

            assert!(state.modal_rect.width > 0);
            assert!(state.modal_rect.height > 0);
            assert!(
                state.hitboxes.iter().any(|(_, h)| *h == KeybindsHit::Close),
                "Close button hitbox must exist at {}x{}",
                w,
                h
            );
            assert!(
                state
                    .hitboxes
                    .iter()
                    .any(|(_, h)| *h == KeybindsHit::SelectCategory(KeybindsCategory::Downloads)),
                "Downloads tab hitbox must exist at {}x{}",
                w,
                h
            );
            assert!(
                state
                    .hitboxes
                    .iter()
                    .any(|(_, h)| *h == KeybindsHit::QuickSearch),
                "QuickSearch hitbox must exist at {}x{}",
                w,
                h
            );
            assert!(state.max_scroll > 0, "All category should be scrollable");
        }
    }

    #[test]
    fn test_keybinds_category_navigation_and_scroll_bounds() {
        let mut state = KeybindsModalState::new();
        state.open(KeybindsCategory::Downloads);
        assert_eq!(state.category, KeybindsCategory::Downloads);

        state.next_category();
        assert_eq!(state.category, KeybindsCategory::ReleasePicker);

        state.prev_category();
        assert_eq!(state.category, KeybindsCategory::Downloads);

        state.max_scroll = 10;
        state.scroll_down(4);
        assert_eq!(state.scroll, 4);
        state.scroll_down(50);
        assert_eq!(state.scroll, 10);
        state.scroll_up(3);
        assert_eq!(state.scroll, 7);
        state.scroll_up(99);
        assert_eq!(state.scroll, 0);
    }
}
