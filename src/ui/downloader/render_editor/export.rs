use crate::ui::downloader::editor::ExportSource;
use crate::ui::downloader::state::DownloaderState;
use crate::ui::downloader::types::safe_truncate;
use crate::ui::theme::ThemePalette;
use ratatui::layout::{Alignment, Rect};
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, BorderType, Borders, Clear, Paragraph};

impl DownloaderState {
    pub(in crate::ui::downloader) fn render_export_modal(
        &mut self,
        f: &mut ratatui::Frame,
        area: Rect,
        theme: &ThemePalette,
    ) {
        let mw = 68u16.min(area.width.saturating_sub(4));
        let mh = 17u16.min(area.height.saturating_sub(2));
        let mx = area.x + (area.width.saturating_sub(mw)) / 2;
        let my = area.y + (area.height.saturating_sub(mh)) / 2;
        let rect = Rect::new(mx, my, mw, mh);
        self.hitboxes.export_modal_rect = rect;

        f.render_widget(Clear, rect);
        let block = Block::default()
            .title(Span::styled(
                " Export Processed Audio ",
                Style::default()
                    .fg(theme.accent)
                    .add_modifier(Modifier::BOLD),
            ))
            .borders(Borders::ALL)
            .border_type(BorderType::Rounded)
            .border_style(Style::default().fg(theme.secondary));
        let inner = block.inner(rect);
        f.render_widget(block, rect);

        let is_batch = matches!(self.export_modal.source, Some(ExportSource::AlbumBatch(_)));
        let focus = self.export_modal.focused_field;
        let hl = |idx: usize| -> Style {
            if focus == idx {
                Style::default()
                    .fg(theme.accent)
                    .add_modifier(Modifier::BOLD)
            } else {
                Style::default().fg(theme.text)
            }
        };
        let chk = |b: bool| if b { "[x]" } else { "[ ]" };
        let folder_lbl = if self.export_modal.save_to_exports_dir {
            "~/Music/Orchestria Exports/  (◀/▶)"
        } else {
            "Same Folder as Source        (◀/▶)"
        };

        let mut lines = vec![
            Line::from(vec![
                Span::styled(" Source:   ", Style::default().fg(theme.text_dim)),
                Span::styled(
                    safe_truncate(
                        &self.export_modal.source_label,
                        mw.saturating_sub(16) as usize,
                    ),
                    Style::default()
                        .fg(theme.primary)
                        .add_modifier(Modifier::BOLD),
                ),
            ]),
            Line::from(""),
            Line::from(vec![
                Span::styled(" Filename: ", hl(0)),
                Span::styled(
                    if is_batch {
                        "(batch keeps track names)".to_string()
                    } else {
                        format!(
                            "[ {}{} ]",
                            safe_truncate(
                                &self.export_modal.filename,
                                mw.saturating_sub(24) as usize
                            ),
                            if focus == 0 { "_" } else { "" }
                        )
                    },
                    hl(0),
                ),
            ]),
            Line::from(vec![
                Span::styled(" Save To:  ", hl(1)),
                Span::styled(format!("[ {} ]", folder_lbl), hl(1)),
            ]),
            Line::from(vec![
                Span::styled(" Format:   ", hl(2)),
                Span::styled(
                    format!("[ {}   ◀/▶ ]", self.export_modal.format.label()),
                    hl(2),
                ),
            ]),
            Line::from(""),
            Line::from(Span::styled(
                " Processing Pipeline:",
                Style::default()
                    .fg(theme.secondary)
                    .add_modifier(Modifier::BOLD),
            )),
            Line::from(Span::styled(
                format!(
                    "  {} Bake Active 10-Band EQ Lab Curve (+ HPF / Air Boost)",
                    chk(self.export_modal.apply_eq)
                ),
                hl(3),
            )),
            Line::from(Span::styled(
                format!(
                    "  {} Lossless Spectral Restoration (for lossy MP3 sources)",
                    chk(self.export_modal.apply_restoration)
                ),
                hl(4),
            )),
            Line::from(Span::styled(
                format!(
                    "  {} Sample-Peak Brickwall Limiter (-1.0 dBFS anti-clipping)",
                    chk(self.export_modal.apply_limiter)
                ),
                hl(5),
            )),
            Line::from(Span::styled(
                format!(
                    "  {} Preserve Metadata Tags & Cover Art",
                    chk(self.export_modal.preserve_tags)
                ),
                hl(6),
            )),
            Line::from(""),
        ];

        if self.export_modal.is_exporting {
            lines.push(Line::from(Span::styled(
                format!(
                    " ⏳ {}",
                    if self.export_modal.progress_msg.is_empty() {
                        "Exporting audio..."
                    } else {
                        &self.export_modal.progress_msg
                    }
                ),
                Style::default()
                    .fg(theme.warning)
                    .add_modifier(Modifier::BOLD),
            )));
        } else {
            let btn_row = Line::from(vec![
                Span::styled(
                    " [ Export Now (Enter) ] ",
                    if focus == 7 {
                        Style::default()
                            .fg(theme.success)
                            .add_modifier(Modifier::BOLD)
                    } else {
                        Style::default()
                            .fg(theme.primary)
                            .add_modifier(Modifier::BOLD)
                    },
                ),
                Span::raw("      "),
                Span::styled(" [ Cancel (Esc) ] ", Style::default().fg(theme.text_dim)),
            ]);
            lines.push(btn_row);
            let btn_y = inner.y
                + (lines.len().saturating_sub(1) as u16).min(inner.height.saturating_sub(1));
            let cx = inner.x + inner.width / 2;
            self.hitboxes.export_confirm_btn =
                Rect::new(inner.x, btn_y, cx.saturating_sub(inner.x), 1);
            self.hitboxes.export_cancel_btn = Rect::new(cx, btn_y, inner.x + inner.width - cx, 1);
        }

        f.render_widget(Paragraph::new(lines).alignment(Alignment::Left), inner);
    }
}
