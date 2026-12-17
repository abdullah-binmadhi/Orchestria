//! Startup Mode Selection Modal for Orchestria.
//! Presents a high-contrast popup asking the user whether to launch
//! the MP3 Downloader & Harvester or the System EQ & Audiophile Mastering Suite.

use crate::ui::theme::ThemePalette;
use ratatui::layout::{Alignment, Constraint, Direction, Layout, Rect};
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, BorderType, Borders, Clear, Paragraph};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WorkstationMode {
    Downloader,
    SystemEq,
    Archiver,
    StreamingHub,
}

pub struct ModeModal {
    pub is_open: bool,
    pub selected_index: usize,
    pub modal_rect: Rect,
    pub option_rects: [Rect; 4],
}

impl ModeModal {
    pub fn new() -> Self {
        Self {
            is_open: true, // Opened on startup by default
            selected_index: 0,
            modal_rect: Rect::default(),
            option_rects: [Rect::default(); 4],
        }
    }

    pub fn option_at(&self, col: u16, row: u16) -> Option<usize> {
        for (i, rect) in self.option_rects.iter().enumerate() {
            if crate::ui::keybinds_modal::rect_contains(*rect, col, row) {
                return Some(i);
            }
        }
        None
    }

    pub fn toggle(&mut self) {
        self.is_open = !self.is_open;
    }

    pub fn current_mode(&self) -> WorkstationMode {
        match self.selected_index {
            0 => WorkstationMode::Downloader,
            1 => WorkstationMode::SystemEq,
            2 => WorkstationMode::Archiver,
            _ => WorkstationMode::StreamingHub,
        }
    }

    pub fn render(&mut self, f: &mut ratatui::Frame, area: Rect, theme: &ThemePalette) {
        if !self.is_open {
            return;
        }

        // Center a modal card (width 94, height 22)
        let popup_width = 94.min(area.width.saturating_sub(2));
        let popup_height = 22.min(area.height.saturating_sub(2));

        let vertical_chunks = Layout::default()
            .direction(Direction::Vertical)
            .constraints([
                Constraint::Length((area.height.saturating_sub(popup_height)) / 2),
                Constraint::Length(popup_height),
                Constraint::Min(0),
            ])
            .split(area);

        let horizontal_chunks = Layout::default()
            .direction(Direction::Horizontal)
            .constraints([
                Constraint::Length((area.width.saturating_sub(popup_width)) / 2),
                Constraint::Length(popup_width),
                Constraint::Min(0),
            ])
            .split(vertical_chunks[1]);

        let card_area = horizontal_chunks[1];
        self.modal_rect = card_area;

        // Clear beneath modal (transparent background, no colored fill)
        f.render_widget(Clear, card_area);

        let block = Block::default()
            .title(" ORCHESTRIA WORKSTATION — SELECT STARTUP MODE ")
            .title_alignment(Alignment::Center)
            .borders(Borders::ALL)
            .border_type(BorderType::Rounded)
            .border_style(Style::default().fg(theme.primary).add_modifier(Modifier::BOLD));

        let inner = block.inner(card_area);
        f.render_widget(block, card_area);

        let opt_style = |selected: bool| {
            if selected {
                Style::default()
                    .fg(theme.accent)
                    .add_modifier(Modifier::BOLD | Modifier::UNDERLINED)
            } else {
                Style::default().fg(theme.text)
            }
        };

        let opt1_selected = self.selected_index == 0;
        let opt2_selected = self.selected_index == 1;
        let opt3_selected = self.selected_index == 2;
        let opt4_selected = self.selected_index == 3;

        let opt1_prefix = if opt1_selected { " ▸ " } else { "   " };
        let opt2_prefix = if opt2_selected { " ▸ " } else { "   " };
        let opt3_prefix = if opt3_selected { " ▸ " } else { "   " };
        let opt4_prefix = if opt4_selected { " ▸ " } else { "   " };

        // Record clickable 2-row hitboxes for each of the 4 workspace options
        // Line indices inside `inner`: opt1 = lines 3..5, opt2 = 6..8, opt3 = 9..11, opt4 = 12..14
        let opt_start_rows = [3u16, 6u16, 9u16, 12u16];
        for (i, &rel_y) in opt_start_rows.iter().enumerate() {
            if rel_y < inner.height {
                let h = 2u16.min(inner.height.saturating_sub(rel_y));
                self.option_rects[i] = Rect::new(inner.x, inner.y + rel_y, inner.width, h);
            } else {
                self.option_rects[i] = Rect::default();
            }
        }

        let fit_line = |s: &str| -> String {
            let max_w = inner.width as usize;
            let chars: Vec<char> = s.chars().collect();
            if chars.len() <= max_w {
                s.to_string()
            } else if max_w > 1 {
                let mut t: String = chars.into_iter().take(max_w - 1).collect();
                t.push('…');
                t
            } else {
                chars.into_iter().take(max_w).collect()
            }
        };

        let lines = vec![
            Line::from(""),
            Line::from(vec![
                Span::styled(fit_line(" Click a workspace or press [1-4] to begin:"), Style::default().fg(theme.text_dim)),
            ]),
            Line::from(""),
            Line::from(vec![
                Span::styled(fit_line(&format!("{}[1] Downloads & Media Harvester", opt1_prefix)), opt_style(opt1_selected)),
            ]),
            Line::from(vec![
                Span::styled(fit_line("     Search Soulseek & web, rip lossless FLAC / MP3, ID3 tags & quality checks."), Style::default().fg(theme.text_dim)),
            ]),
            Line::from(""),
            Line::from(vec![
                Span::styled(fit_line(&format!("{}[2] EQ & Sound Mastering Suite", opt2_prefix)), opt_style(opt2_selected)),
            ]),
            Line::from(vec![
                Span::styled(fit_line("     System-wide EQ, 10-band sliders, tube warmth, widener & AutoEQ presets."), Style::default().fg(theme.text_dim)),
            ]),
            Line::from(""),
            Line::from(vec![
                Span::styled(fit_line(&format!("{}[3] Playlists Archiver & Batch Downloads", opt3_prefix)), opt_style(opt3_selected)),
            ]),
            Line::from(vec![
                Span::styled(fit_line("     Import Spotify, Apple Music & YouTube playlists, custom folders & M3U8."), Style::default().fg(theme.text_dim)),
            ]),
            Line::from(""),
            Line::from(vec![
                Span::styled(fit_line(&format!("{}[4] Stream Hub & Universal Music Player", opt4_prefix)), opt_style(opt4_selected)),
            ]),
            Line::from(vec![
                Span::styled(fit_line("     Unified player for Spotify, Apple Music & YouTube Music with live DSP."), Style::default().fg(theme.text_dim)),
            ]),
            Line::from(""),
            Line::from(vec![
                Span::styled(fit_line(" Click any option · [1-4] Direct · [↑/↓] + [Enter] · [Esc] Close"), Style::default().fg(theme.secondary)),
            ]),
        ];

        let p = Paragraph::new(lines).alignment(Alignment::Left);
        f.render_widget(p, inner);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_mode_modal_defaults() {
        let mut modal = ModeModal::new();
        assert!(modal.is_open);
        assert_eq!(modal.current_mode(), WorkstationMode::Downloader);

        modal.selected_index = 1;
        assert_eq!(modal.current_mode(), WorkstationMode::SystemEq);

        modal.selected_index = 2;
        assert_eq!(modal.current_mode(), WorkstationMode::Archiver);

        modal.selected_index = 3;
        assert_eq!(modal.current_mode(), WorkstationMode::StreamingHub);
    }
}
