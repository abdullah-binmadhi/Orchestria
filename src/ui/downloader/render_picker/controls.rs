use crate::ui::downloader::state::DownloaderState;
use crate::ui::downloader::types::friendly_sort_label;
use crate::ui::theme::ThemePalette;
use ratatui::layout::{Constraint, Direction, Layout, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Paragraph};

impl DownloaderState {
    pub(super) fn render_picker_controls(
        &mut self,
        f: &mut ratatui::Frame,
        theme: &ThemePalette,
        inner_area: Rect,
    ) -> (Rect, Rect) {
        let single_lbl = if !self.picker.download_entire_album {
            "(●) Single Track"
        } else {
            "( ) Single Track"
        };
        let album_lbl = if self.picker.download_entire_album {
            "(●) Full Album"
        } else {
            "( ) Full Album"
        };
        let sort_lbl = format!(
            "[ Sort: {} ▾ ]",
            friendly_sort_label(self.picker.album_sort_mode)
        );
        let filter_lbl = "[ Filter ]";
        let swarm_lbl = format!("[ Swarms: {} ▾ ]", self.picker.deep_search_swarm_count);
        let search_more_lbl = if self.picker.deep_search_running {
            "[ ◌ Searching... ]"
        } else {
            "[ + Search More ]"
        };
        let prefix = " Scope: ";
        let single_w = single_lbl.chars().count() as u16;
        let album_w = album_lbl.chars().count() as u16;
        let sort_w = sort_lbl.chars().count() as u16;
        let filter_w = filter_lbl.chars().count() as u16;
        let swarm_w = swarm_lbl.chars().count() as u16;
        let more_w = search_more_lbl.chars().count() as u16;
        let needed_single_w = (prefix.chars().count() as u16)
            + single_w
            + 3
            + album_w
            + 5
            + sort_w
            + 2
            + filter_w
            + 2
            + swarm_w
            + 2
            + more_w
            + 1;

        let has_filter_bar = self.picker.is_filtering || !self.picker.filter_text.is_empty();
        let needs_two_row_toolbar = inner_area.width < needed_single_w;
        let toolbar_h: u16 = if needs_two_row_toolbar { 2 } else { 1 };
        let deep_banner_h: u16 = if self.picker.deep_search_running {
            1
        } else {
            0
        };
        let (scope_chunk, deep_banner_chunk, filter_chunk, list_chunk, footer_chunk) =
            if has_filter_bar {
                let chunks = Layout::default()
                    .direction(Direction::Vertical)
                    .constraints([
                        Constraint::Length(toolbar_h), // Scope + sort + filter + swarm controls
                        Constraint::Length(deep_banner_h), // Live Deep Search progress banner (when running)
                        Constraint::Length(3),             // In-modal Filter Bar
                        Constraint::Min(6),                // Candidates list
                        Constraint::Length(1),             // Clean action buttons bar
                    ])
                    .split(inner_area);
                (
                    chunks[0],
                    if deep_banner_h > 0 {
                        Some(chunks[1])
                    } else {
                        None
                    },
                    Some(chunks[2]),
                    chunks[3],
                    chunks[4],
                )
            } else {
                let chunks = Layout::default()
                    .direction(Direction::Vertical)
                    .constraints([
                        Constraint::Length(toolbar_h), // Scope + sort + filter + swarm controls
                        Constraint::Length(deep_banner_h), // Live Deep Search progress banner (when running)
                        Constraint::Min(6),                // Candidates list
                        Constraint::Length(1),             // Clean action buttons bar
                    ])
                    .split(inner_area);
                (
                    chunks[0],
                    if deep_banner_h > 0 {
                        Some(chunks[1])
                    } else {
                        None
                    },
                    None,
                    chunks[2],
                    chunks[3],
                )
            };

        // 1. Clean Scope, Sort, Filter & Multi-Swarm Search More Controls (all clickable!)
        let single_style = if !self.picker.download_entire_album {
            Style::default()
                .fg(theme.accent)
                .add_modifier(Modifier::BOLD)
        } else {
            Style::default().fg(theme.text_dim)
        };
        let album_style = if self.picker.download_entire_album {
            Style::default()
                .fg(theme.accent)
                .add_modifier(Modifier::BOLD)
        } else {
            Style::default().fg(theme.text_dim)
        };

        let max_sx = scope_chunk.x.saturating_add(scope_chunk.width);
        let mut sx = scope_chunk.x.saturating_add(prefix.chars().count() as u16);

        if sx < max_sx {
            self.hitboxes.picker_scope_single =
                Rect::new(sx, scope_chunk.y, single_w.min(max_sx - sx), 1);
        }
        sx = sx.saturating_add(single_w + 3);

        if sx < max_sx {
            self.hitboxes.picker_scope_album =
                Rect::new(sx, scope_chunk.y, album_w.min(max_sx - sx), 1);
        }
        sx = sx.saturating_add(album_w + 5);

        if sx < max_sx {
            self.hitboxes.picker_sort_btn =
                Rect::new(sx, scope_chunk.y, sort_w.min(max_sx - sx), 1);
        }
        sx = sx.saturating_add(sort_w + 2);

        if sx < max_sx {
            self.hitboxes.picker_filter_btn =
                Rect::new(sx, scope_chunk.y, filter_w.min(max_sx - sx), 1);
        }
        sx = sx.saturating_add(filter_w + 2);

        let swarm_style = if self.picker.show_swarm_dropdown {
            Style::default()
                .fg(theme.accent)
                .add_modifier(Modifier::BOLD)
        } else {
            Style::default()
                .fg(theme.primary)
                .add_modifier(Modifier::BOLD)
        };
        let more_style = if self.picker.deep_search_running {
            Style::default()
                .fg(theme.warning)
                .add_modifier(Modifier::BOLD)
        } else {
            Style::default()
                .fg(theme.success)
                .add_modifier(Modifier::BOLD)
        };

        if !needs_two_row_toolbar {
            if sx < max_sx {
                self.hitboxes.picker_swarm_dropdown_btn =
                    Rect::new(sx, scope_chunk.y, swarm_w.min(max_sx - sx), 1);
            }
            sx = sx.saturating_add(swarm_w + 2);
            if sx < max_sx {
                self.hitboxes.picker_search_more_btn =
                    Rect::new(sx, scope_chunk.y, more_w.min(max_sx - sx), 1);
            }

            let scope_spans = vec![
                Span::styled(prefix, Style::default().fg(theme.text_dim)),
                Span::styled(single_lbl, single_style),
                Span::raw("   "),
                Span::styled(album_lbl, album_style),
                Span::styled("  │  ", Style::default().fg(theme.text_dim)),
                Span::styled(
                    sort_lbl,
                    Style::default()
                        .fg(theme.secondary)
                        .add_modifier(Modifier::BOLD),
                ),
                Span::raw("  "),
                Span::styled(
                    filter_lbl,
                    Style::default()
                        .fg(theme.accent)
                        .add_modifier(Modifier::BOLD),
                ),
                Span::raw("  "),
                Span::styled(swarm_lbl, swarm_style),
                Span::raw("  "),
                Span::styled(search_more_lbl, more_style),
            ];
            f.render_widget(Paragraph::new(Line::from(scope_spans)), scope_chunk);
        } else {
            let row2_y = scope_chunk.y.saturating_add(1);
            let depth_prefix = "Deep Search: ";
            let mut r2x = scope_chunk
                .x
                .saturating_add(1 + depth_prefix.chars().count() as u16);
            if r2x < max_sx {
                self.hitboxes.picker_swarm_dropdown_btn =
                    Rect::new(r2x, row2_y, swarm_w.min(max_sx - r2x), 1);
            }
            r2x = r2x.saturating_add(swarm_w + 2);
            if r2x < max_sx {
                self.hitboxes.picker_search_more_btn =
                    Rect::new(r2x, row2_y, more_w.min(max_sx - r2x), 1);
            }

            let toolbar_lines = vec![
                Line::from(vec![
                    Span::styled(prefix, Style::default().fg(theme.text_dim)),
                    Span::styled(single_lbl, single_style),
                    Span::raw("   "),
                    Span::styled(album_lbl, album_style),
                    Span::styled("  │  ", Style::default().fg(theme.text_dim)),
                    Span::styled(
                        sort_lbl,
                        Style::default()
                            .fg(theme.secondary)
                            .add_modifier(Modifier::BOLD),
                    ),
                    Span::raw("  "),
                    Span::styled(
                        filter_lbl,
                        Style::default()
                            .fg(theme.accent)
                            .add_modifier(Modifier::BOLD),
                    ),
                ]),
                Line::from(vec![
                    Span::raw(" "),
                    Span::styled(depth_prefix, Style::default().fg(theme.text_dim)),
                    Span::styled(swarm_lbl, swarm_style),
                    Span::raw("  "),
                    Span::styled(search_more_lbl, more_style),
                ]),
            ];
            f.render_widget(Paragraph::new(toolbar_lines), scope_chunk);
        }

        if let Some(banner) = deep_banner_chunk {
            self.render_search_progress(f, theme, banner);
        }
        if let Some(filter) = filter_chunk {
            self.render_picker_filter(f, theme, filter);
        }
        (list_chunk, footer_chunk)
    }

    fn render_search_progress(
        &mut self,
        f: &mut ratatui::Frame,
        theme: &ThemePalette,
        banner_area: Rect,
    ) {
        // Uses a 2-column horizontal Layout so visual `[ Stop ]` and its hitbox share the exact same Rect
        // even when queries contain wide Unicode/CJK characters!
        let stop_lbl = "[ Stop ]";
        let stop_w = stop_lbl.chars().count() as u16;
        let banner_cols = Layout::default()
            .direction(Direction::Horizontal)
            .constraints([
                Constraint::Min(10),
                Constraint::Length(stop_w.saturating_add(1)),
            ])
            .split(banner_area);
        let prog_budget = (banner_cols[0].width as usize).saturating_sub(17).max(4);
        let prog_txt = crate::ui::streaming_hub::truncate_display_str(
            &self.picker.deep_search_progress,
            prog_budget,
        );
        let left_banner = Line::from(vec![
            Span::styled(
                " ◌ Deep Search: ",
                Style::default()
                    .fg(theme.warning)
                    .add_modifier(Modifier::BOLD),
            ),
            Span::styled(prog_txt, Style::default().fg(theme.text)),
        ]);
        f.render_widget(Paragraph::new(left_banner), banner_cols[0]);

        if banner_cols[1].width >= stop_w {
            self.hitboxes.picker_stop_search_btn =
                Rect::new(banner_cols[1].x, banner_cols[1].y, stop_w, 1);
            let stop_line = Line::from(Span::styled(
                stop_lbl,
                Style::default()
                    .fg(Color::LightRed)
                    .add_modifier(Modifier::BOLD),
            ));
            f.render_widget(Paragraph::new(stop_line), banner_cols[1]);
        }
    }

    fn render_picker_filter(
        &mut self,
        f: &mut ratatui::Frame,
        theme: &ThemePalette,
        f_chunk: Rect,
    ) {
        let cursor_str = if self.picker.is_filtering { "_" } else { "" };
        let filter_line = Line::from(vec![
            Span::styled(
                " Filter: ",
                Style::default()
                    .fg(Color::Yellow)
                    .add_modifier(Modifier::BOLD),
            ),
            Span::styled(
                format!("{}{}", self.picker.filter_text, cursor_str),
                Style::default()
                    .fg(Color::White)
                    .add_modifier(Modifier::BOLD),
            ),
            Span::raw("  "),
            Span::styled(
                if self.picker.is_filtering {
                    "(Press [Esc] to exit filter mode, [Enter] to queue)"
                } else {
                    "(Press [/] to edit, [C] to clear)"
                },
                Style::default().fg(theme.text_dim),
            ),
        ]);
        let filter_block =
            Block::default()
                .borders(Borders::ALL)
                .border_style(Style::default().fg(if self.picker.is_filtering {
                    Color::Yellow
                } else {
                    theme.primary
                }));
        let filter_p = Paragraph::new(filter_line).block(filter_block);
        f.render_widget(filter_p, f_chunk);
        let clear = "[Clear filter]";
        if f_chunk.width > clear.len() as u16 + 2 && f_chunk.height >= 3 {
            self.hitboxes.picker_clear_filter = Rect::new(
                f_chunk.right() - clear.len() as u16 - 1,
                f_chunk.y + 1,
                clear.len() as u16,
                1,
            );
            f.render_widget(
                Paragraph::new(clear).style(Style::default().fg(theme.secondary)),
                self.hitboxes.picker_clear_filter,
            );
        }
    }

    pub(super) fn render_picker_actions(
        &mut self,
        f: &mut ratatui::Frame,
        theme: &ThemePalette,
        footer_chunk: Rect,
    ) {
        let dl_lbl = if self.picker.download_entire_album {
            "[ Download Full Album ]"
        } else {
            "[ Download Track ]"
        };
        let web_lbl = "[ Fast Web Download ]";
        let check_footer_lbl = "[ Check Quality ]";
        let hint_lbl = if self.picker.download_entire_album {
            "   Double-click any track to grab 1 song"
        } else {
            "   Right-click any song for more actions"
        };

        let back = if footer_chunk.width < 60 {
            "[Esc Back]"
        } else {
            "[Esc Back to queue]"
        };
        let mut fx = footer_chunk.x + 1;
        self.hitboxes.picker_back = Rect::new(fx, footer_chunk.y, back.len() as u16, 1);
        fx += back.len() as u16 + 3;
        let dl_w = dl_lbl.chars().count() as u16;
        self.hitboxes.picker_download_btn = Rect::new(fx, footer_chunk.y, dl_w, 1);
        fx = fx.saturating_add(dl_w + 3);

        let web_w = web_lbl.chars().count() as u16;
        self.hitboxes.picker_fast_web_btn = Rect::new(fx, footer_chunk.y, web_w, 1);
        fx = fx.saturating_add(web_w + 3);

        let mut footer_spans = vec![
            Span::raw(" "),
            Span::styled(back, Style::default().fg(theme.accent)),
            Span::raw("   "),
            Span::styled(
                dl_lbl,
                Style::default()
                    .fg(theme.success)
                    .add_modifier(Modifier::BOLD),
            ),
            Span::raw("   "),
            Span::styled(
                web_lbl,
                Style::default()
                    .fg(theme.secondary)
                    .add_modifier(Modifier::BOLD),
            ),
        ];

        if self.picker.download_entire_album {
            let cw = check_footer_lbl.chars().count() as u16;
            self.hitboxes.picker_check_quality_btn = Rect::new(fx, footer_chunk.y, cw, 1);
            footer_spans.push(Span::raw("   "));
            footer_spans.push(Span::styled(
                check_footer_lbl,
                Style::default()
                    .fg(theme.primary)
                    .add_modifier(Modifier::BOLD),
            ));
        }

        footer_spans.push(Span::styled(hint_lbl, Style::default().fg(theme.text_dim)));
        self.hitboxes.picker_back = self.hitboxes.picker_back.intersection(footer_chunk);
        self.hitboxes.picker_download_btn =
            self.hitboxes.picker_download_btn.intersection(footer_chunk);
        self.hitboxes.picker_fast_web_btn =
            self.hitboxes.picker_fast_web_btn.intersection(footer_chunk);
        self.hitboxes.picker_check_quality_btn = self
            .hitboxes
            .picker_check_quality_btn
            .intersection(footer_chunk);
        f.render_widget(Paragraph::new(Line::from(footer_spans)), footer_chunk);
    }
}
