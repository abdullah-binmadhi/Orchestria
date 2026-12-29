use crate::ui::downloader::state::DownloaderState;
use crate::ui::downloader::types::SwarmDepthPreset;
use crate::ui::preset_modal::centered_rect;
use crate::ui::theme::ThemePalette;
use ratatui::layout::{Alignment, Constraint, Direction, Layout, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, BorderType, Borders, Clear, Paragraph};

impl DownloaderState {
    pub(super) fn render_swarm_dropdown(
        &mut self,
        f: &mut ratatui::Frame,
        theme: &ThemePalette,
        popup_area: Rect,
        inner_area: Rect,
    ) {
        let dd_w = 34u16.min(inner_area.width.saturating_sub(2));
        let dd_h = 7u16.min(inner_area.height.saturating_sub(2));
        let anchor = self.hitboxes.picker_swarm_dropdown_btn;
        let max_x = popup_area
            .x
            .saturating_add(popup_area.width)
            .saturating_sub(dd_w + 1);
        let max_y = popup_area
            .y
            .saturating_add(popup_area.height)
            .saturating_sub(dd_h + 1);
        let dd_x = if anchor.width > 0 {
            anchor.x.max(popup_area.x + 1).min(max_x)
        } else {
            popup_area
                .x
                .saturating_add(popup_area.width.saturating_sub(dd_w) / 2)
        };
        let dd_y = if anchor.width > 0 {
            anchor.y.saturating_add(1).max(popup_area.y + 1).min(max_y)
        } else {
            popup_area.y.saturating_add(3)
        };

        let dd_area = Rect::new(dd_x, dd_y, dd_w, dd_h);
        self.hitboxes.picker_swarm_dropdown_rect = dd_area;
        f.render_widget(Clear, dd_area);

        let dd_block = Block::default()
            .title(Span::styled(
                " Swarm Depth ",
                Style::default()
                    .fg(theme.accent)
                    .add_modifier(Modifier::BOLD),
            ))
            .borders(Borders::ALL)
            .border_type(BorderType::Rounded)
            .border_style(Style::default().fg(theme.accent));
        let dd_inner = dd_block.inner(dd_area);
        f.render_widget(dd_block, dd_area);

        let mut dd_lines = Vec::with_capacity(5);
        for (i, preset) in SwarmDepthPreset::all().iter().enumerate() {
            let row_y = dd_inner.y.saturating_add(i as u16);
            if row_y < dd_inner.y.saturating_add(dd_inner.height) {
                self.hitboxes.picker_swarm_option_rects[i] =
                    Rect::new(dd_inner.x, row_y, dd_inner.width, 1);
            }
            let is_active = preset.count() == self.picker.deep_search_swarm_count;
            let cursor = if is_active { "▸ ● " } else { "    " };
            let lbl_style = if is_active {
                Style::default()
                    .fg(theme.accent)
                    .add_modifier(Modifier::BOLD)
            } else {
                Style::default().fg(theme.text)
            };
            let desc_style = if is_active {
                Style::default().fg(theme.success)
            } else {
                Style::default().fg(theme.text_dim)
            };
            dd_lines.push(Line::from(vec![
                Span::styled(
                    cursor,
                    Style::default()
                        .fg(theme.accent)
                        .add_modifier(Modifier::BOLD),
                ),
                Span::styled(format!("{:<9}", preset.short_label()), lbl_style),
                Span::styled(preset.description(), desc_style),
            ]));
        }
        f.render_widget(Paragraph::new(dd_lines), dd_inner);
    }

    pub(super) fn render_manual_entry(
        &mut self,
        f: &mut ratatui::Frame,
        theme: &ThemePalette,
        area: Rect,
    ) {
        let manual_area = centered_rect(65, 45, area);
        self.hitboxes.manual_modal_rect = manual_area;
        f.render_widget(Clear, manual_area);

        let manual_block = Block::default()
            .title(" MANUAL ENTRY & SOULSEEK RE-HUNT (Artist / Album / Track) ")
            .borders(Borders::ALL)
            .border_style(Style::default().fg(theme.accent));
        let inner_manual = manual_block.inner(manual_area);
        f.render_widget(manual_block, manual_area);

        let m_chunks = Layout::default()
            .direction(Direction::Vertical)
            .constraints([
                Constraint::Length(2), // Info description
                Constraint::Length(3), // Field 0: Artist
                Constraint::Length(3), // Field 1: Album
                Constraint::Length(3), // Field 2: Track
                Constraint::Length(2), // Footer keybindings
            ])
            .split(inner_manual);

        self.hitboxes.manual_fields = [m_chunks[1], m_chunks[2], m_chunks[3]];
        let m_info = Paragraph::new(Line::from(vec![
    Span::styled(
        "Solidify search terms to filter current matches or trigger a targeted Soulseek re-hunt:",
        Style::default().fg(theme.text_dim),
    ),
]));
        f.render_widget(m_info, m_chunks[0]);

        let f0_active = self.picker.manual_entry_focused_field == 0;
        let f1_active = self.picker.manual_entry_focused_field == 1;
        let f2_active = self.picker.manual_entry_focused_field == 2;

        let artist_input = Paragraph::new(format!(
            "> {}{}",
            self.picker.manual_entry_artist,
            if f0_active { "_" } else { "" }
        ))
        .style(if f0_active {
            Style::default()
                .fg(Color::Yellow)
                .add_modifier(Modifier::BOLD)
        } else {
            Style::default().fg(theme.text)
        })
        .block(
            Block::default()
                .title(" [1. ARTIST] ")
                .borders(Borders::ALL)
                .border_style(Style::default().fg(if f0_active {
                    Color::Yellow
                } else {
                    theme.primary
                })),
        );
        f.render_widget(artist_input, m_chunks[1]);

        let album_input = Paragraph::new(format!(
            "> {}{}",
            self.picker.manual_entry_album,
            if f1_active { "_" } else { "" }
        ))
        .style(if f1_active {
            Style::default()
                .fg(Color::Yellow)
                .add_modifier(Modifier::BOLD)
        } else {
            Style::default().fg(theme.text)
        })
        .block(
            Block::default()
                .title(" [2. ALBUM (OPTIONAL)] ")
                .borders(Borders::ALL)
                .border_style(Style::default().fg(if f1_active {
                    Color::Yellow
                } else {
                    theme.primary
                })),
        );
        f.render_widget(album_input, m_chunks[2]);

        let track_input = Paragraph::new(format!(
            "> {}{}",
            self.picker.manual_entry_track,
            if f2_active { "_" } else { "" }
        ))
        .style(if f2_active {
            Style::default()
                .fg(Color::Yellow)
                .add_modifier(Modifier::BOLD)
        } else {
            Style::default().fg(theme.text)
        })
        .block(
            Block::default()
                .title(" [3. TRACK / SONG (OPTIONAL)] ")
                .borders(Borders::ALL)
                .border_style(Style::default().fg(if f2_active {
                    Color::Yellow
                } else {
                    theme.primary
                })),
        );
        f.render_widget(track_input, m_chunks[3]);

        let m_footer = Paragraph::new(Line::from(vec![
            Span::styled(
                " [Tab] ",
                Style::default()
                    .fg(theme.accent)
                    .add_modifier(Modifier::BOLD),
            ),
            Span::raw("Next Field  | "),
            Span::styled(
                " [F1] ",
                Style::default()
                    .fg(Color::Yellow)
                    .add_modifier(Modifier::BOLD),
            ),
            Span::raw("Filter Current  | "),
            Span::styled(
                " [Enter] ",
                Style::default()
                    .fg(Color::Green)
                    .add_modifier(Modifier::BOLD),
            ),
            Span::raw("Re-Hunt Swarm  | "),
            Span::styled(" [Esc] ", Style::default().fg(Color::Red)),
            Span::raw("Cancel"),
        ]))
        .alignment(Alignment::Center);
        f.render_widget(m_footer, m_chunks[4]);
    }
}
