use crate::ui::downloader::state::DownloaderState;
use crate::ui::downloader::types::{
    clean_album_track_title, friendly_availability_badge, friendly_eta_compact,
    friendly_quality_compact, friendly_quality_full, safe_truncate,
};
use crate::ui::theme::ThemePalette;
use ratatui::layout::{Constraint, Direction, Layout, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{
    Block, BorderType, Borders, List, ListItem, Paragraph, Scrollbar, ScrollbarOrientation,
    ScrollbarState,
};

impl DownloaderState {
    pub(super) fn render_picker_tracks(
        &mut self,
        f: &mut ratatui::Frame,
        theme: &ThemePalette,
        list_chunk: Rect,
        filtered_indices: &[usize],
    ) {
        let matching_count = filtered_indices.len();
        // Single Track View: Responsive Song-First 2-Pane Layout (64% Songs Table | 36% Track Details)
        let single_panes = Layout::default()
            .direction(Direction::Horizontal)
            .constraints([
                Constraint::Percentage(64), // Left: Song-First 4-column table
                Constraint::Percentage(36), // Right: Clean Track Details card
            ])
            .split(list_chunk);

        let list_title = if matching_count > 0 {
            format!(
                " Songs ({} of {}) ",
                self.picker.selected_idx + 1,
                matching_count
            )
        } else {
            " No Matching Songs Found ".to_string()
        };

        let list_block = Block::default()
            .title(Span::styled(
                list_title,
                Style::default()
                    .fg(theme.primary)
                    .add_modifier(Modifier::BOLD),
            ))
            .borders(Borders::ALL)
            .border_type(BorderType::Rounded)
            .border_style(Style::default().fg(theme.primary));

        let list_inner = list_block.inner(single_panes[0]);
        f.render_widget(list_block, single_panes[0]);

        // Split inner into 1-line table header + scrollable song rows
        let table_chunks = Layout::default()
            .direction(Direction::Vertical)
            .constraints([Constraint::Length(1), Constraint::Min(1)])
            .split(list_inner);

        // Dynamic column widths so both Song title and Artist / Folder stay visible
        let avail_w = list_inner.width.saturating_sub(2) as usize;
        let qual_w: usize = 8; // "HD 24b  " / "CD      " / "✓ Real  "
        let status_w: usize = 13; // "● Instant    " / "◔ Queue: 3   " / "♦ Donor (14) "
        let speed_w: usize = 6; // "~3s   "
        let text_budget = avail_w
            .saturating_sub(2 + qual_w + status_w + speed_w)
            .max(12);
        let show_artist_col = text_budget >= 28;
        let (song_w, artist_w) = if show_artist_col {
            let artist_col = (text_budget * 38 / 100)
                .clamp(14, 26)
                .min(text_budget.saturating_sub(14));
            (text_budget - artist_col, artist_col)
        } else {
            (text_budget, 0)
        };

        let mut header_spans = vec![
            Span::raw("  "),
            Span::styled(
                format!("{:<width$}", "Song", width = song_w),
                Style::default()
                    .fg(theme.text_dim)
                    .add_modifier(Modifier::BOLD),
            ),
        ];
        if show_artist_col {
            let artist_header = if artist_w >= 16 {
                "Artist / Folder"
            } else {
                "Artist"
            };
            header_spans.push(Span::styled(
                format!("{:<width$}", artist_header, width = artist_w),
                Style::default()
                    .fg(theme.text_dim)
                    .add_modifier(Modifier::BOLD),
            ));
        }
        header_spans.extend([
            Span::styled(
                format!("{:<width$}", "Quality", width = qual_w),
                Style::default()
                    .fg(theme.text_dim)
                    .add_modifier(Modifier::BOLD),
            ),
            Span::styled(
                format!("{:<width$}", "Status", width = status_w),
                Style::default()
                    .fg(theme.text_dim)
                    .add_modifier(Modifier::BOLD),
            ),
            Span::styled(
                format!("{:>width$}", "Speed", width = speed_w),
                Style::default()
                    .fg(theme.text_dim)
                    .add_modifier(Modifier::BOLD),
            ),
        ]);
        let header_line = Line::from(header_spans);
        f.render_widget(Paragraph::new(header_line), table_chunks[0]);

        let target_artist = self.picker.target_artist.trim();
        let items: Vec<ListItem> = filtered_indices
            .iter()
            .enumerate()
            .map(|(disp_idx, &real_idx)| {
                let c = &self.picker.candidates[real_idx];
                let is_selected = disp_idx == self.picker.selected_idx;
                let cursor = if is_selected { "▸ " } else { "  " };

                let dir_str = c.directory_name();
                let clean_song = clean_album_track_title(&c.filename, &dir_str);
                let song_display = safe_truncate(&clean_song, song_w.saturating_sub(1).max(8));
                let inferred_artist = c.inferred_artist();
                let artist_cell_raw = inferred_artist.as_deref().unwrap_or(&dir_str);
                let artist_matched = !target_artist.is_empty() && c.matches_artist(target_artist);

                let auth = c.evaluate_authenticity();
                let (q_lbl, q_color) = friendly_quality_compact(&auth, c.bit_depth, c.sample_rate);
                let (status_badge, _, status_color) = friendly_availability_badge(c.in_queue);
                let status_display =
                    safe_truncate(&status_badge, status_w.saturating_sub(1).max(8));
                let eta_compact = friendly_eta_compact(&c.formatted_eta());

                let mut line_spans = vec![
                    Span::styled(
                        cursor,
                        if is_selected {
                            Style::default()
                                .fg(theme.accent)
                                .add_modifier(Modifier::BOLD)
                        } else {
                            Style::default().fg(theme.text_dim)
                        },
                    ),
                    Span::styled(
                        format!("{:<width$}", song_display, width = song_w),
                        if is_selected {
                            Style::default()
                                .fg(theme.accent)
                                .add_modifier(Modifier::BOLD)
                        } else {
                            Style::default().fg(theme.text)
                        },
                    ),
                ];
                if show_artist_col {
                    let artist_display =
                        safe_truncate(artist_cell_raw, artist_w.saturating_sub(1).max(8));
                    let artist_style = if is_selected {
                        Style::default()
                            .fg(theme.secondary)
                            .add_modifier(Modifier::BOLD)
                    } else if artist_matched {
                        Style::default().fg(theme.secondary)
                    } else if inferred_artist.is_some() {
                        Style::default().fg(theme.text)
                    } else {
                        Style::default().fg(theme.text_dim)
                    };
                    line_spans.push(Span::styled(
                        format!("{:<width$}", artist_display, width = artist_w),
                        artist_style,
                    ));
                }
                line_spans.extend([
                    Span::styled(
                        format!("{:<width$}", q_lbl, width = qual_w),
                        Style::default().fg(q_color).add_modifier(Modifier::BOLD),
                    ),
                    Span::styled(
                        format!("{:<width$}", status_display, width = status_w),
                        Style::default()
                            .fg(status_color)
                            .add_modifier(Modifier::BOLD),
                    ),
                    Span::styled(
                        format!("{:>width$}", eta_compact, width = speed_w),
                        Style::default().fg(theme.primary),
                    ),
                ]);

                ListItem::new(Line::from(line_spans))
            })
            .collect();

        self.hitboxes.picker_list_area = table_chunks[1];
        self.hitboxes.picker_list_item_height = 1;

        let candidate_list = List::new(items);
        f.render_stateful_widget(candidate_list, table_chunks[1], &mut self.picker.list_state);

        let scrollbar = Scrollbar::default()
            .orientation(ScrollbarOrientation::VerticalRight)
            .begin_symbol(Some("^"))
            .end_symbol(Some("v"));
        let mut scrollbar_state =
            ScrollbarState::new(matching_count).position(self.picker.selected_idx);
        f.render_stateful_widget(scrollbar, single_panes[0], &mut scrollbar_state);

        // Right Pane: Clean Track Details Card with full info + clickable Check Quality & View Full Album
        let detail_block = Block::default()
            .title(Span::styled(
                " Track Details ",
                Style::default()
                    .fg(theme.secondary)
                    .add_modifier(Modifier::BOLD),
            ))
            .borders(Borders::ALL)
            .border_type(BorderType::Rounded)
            .border_style(Style::default().fg(theme.secondary));
        let detail_inner = detail_block.inner(single_panes[1]);
        f.render_widget(detail_block, single_panes[1]);

        let inspected_cand = filtered_indices
            .get(self.picker.selected_idx)
            .and_then(|&idx| self.picker.candidates.get(idx));

        if let Some(c) = inspected_cand {
            let detail_chunks = Layout::default()
                .direction(Direction::Vertical)
                .constraints([
                    Constraint::Min(6),    // Metadata lines
                    Constraint::Length(2), // Clickable [ Check Quality ] & [ View Full Album ▸ ]
                ])
                .split(detail_inner);

            let card_w = detail_inner.width.saturating_sub(2) as usize;
            let field_w = card_w.saturating_sub(10).max(10);
            let dir_str = c.directory_name();
            let clean_song = clean_album_track_title(&c.filename, &dir_str);
            let inferred_artist = c.inferred_artist();
            let folder_ctx = c.folder_context();
            let leaf_file = c.leaf_filename();
            let auth = c.evaluate_authenticity();
            let (q_full, q_desc, q_color) =
                friendly_quality_full(&auth, c.bit_depth, c.sample_rate);
            let (avail_badge, avail_desc, avail_color) = friendly_availability_badge(c.in_queue);
            let eta_compact = friendly_eta_compact(&c.formatted_eta());

            let info_lines = vec![
                Line::from(Span::styled(
                    format!(" {}", safe_truncate(&clean_song, card_w)),
                    Style::default()
                        .fg(theme.accent)
                        .add_modifier(Modifier::BOLD),
                )),
                Line::from(vec![
                    Span::styled(" Artist  : ", Style::default().fg(theme.text_dim)),
                    Span::styled(
                        safe_truncate(
                            inferred_artist.as_deref().unwrap_or("Unknown (see folder)"),
                            field_w,
                        ),
                        if inferred_artist.is_some() {
                            Style::default()
                                .fg(theme.secondary)
                                .add_modifier(Modifier::BOLD)
                        } else {
                            Style::default().fg(theme.text_dim)
                        },
                    ),
                ]),
                Line::from(vec![
                    Span::styled(" Folder  : ", Style::default().fg(theme.text_dim)),
                    Span::styled(
                        safe_truncate(&folder_ctx, field_w),
                        Style::default().fg(theme.text),
                    ),
                ]),
                Line::from(vec![
                    Span::styled(" File    : ", Style::default().fg(theme.text_dim)),
                    Span::styled(
                        safe_truncate(&leaf_file, field_w),
                        Style::default().fg(theme.text_dim),
                    ),
                ]),
                Line::from(""),
                Line::from(vec![
                    Span::styled(" Quality : ", Style::default().fg(theme.text_dim)),
                    Span::styled(
                        q_full,
                        Style::default().fg(q_color).add_modifier(Modifier::BOLD),
                    ),
                ]),
                Line::from(Span::styled(
                    format!(
                        "           {}",
                        safe_truncate(&q_desc, card_w.saturating_sub(10).max(12))
                    ),
                    Style::default().fg(theme.text_dim),
                )),
                Line::from(""),
                Line::from(vec![
                    Span::styled(" Status  : ", Style::default().fg(theme.text_dim)),
                    Span::styled(
                        avail_badge,
                        Style::default()
                            .fg(avail_color)
                            .add_modifier(Modifier::BOLD),
                    ),
                ]),
                Line::from(Span::styled(
                    format!(
                        "           {}",
                        safe_truncate(avail_desc, card_w.saturating_sub(10).max(12))
                    ),
                    Style::default().fg(theme.text_dim),
                )),
                Line::from(vec![
                    Span::styled(" Speed   : ", Style::default().fg(theme.text_dim)),
                    Span::styled(
                        format!("{} ({})", c.formatted_speed(), eta_compact),
                        Style::default().fg(theme.primary),
                    ),
                ]),
                Line::from(vec![
                    Span::styled(" Size    : ", Style::default().fg(theme.text_dim)),
                    Span::styled(c.formatted_size(), Style::default().fg(theme.text)),
                ]),
                Line::from(vec![
                    Span::styled(" User    : ", Style::default().fg(theme.text_dim)),
                    Span::styled(
                        format!(
                            "@{}",
                            safe_truncate(&c.username, card_w.saturating_sub(11).max(8))
                        ),
                        Style::default().fg(Color::Cyan),
                    ),
                ]),
                Line::from(vec![
                    Span::styled(" Saves to: ", Style::default().fg(theme.text_dim)),
                    Span::styled("~/Music", Style::default().fg(theme.text)),
                ]),
            ];

            f.render_widget(
                Paragraph::new(info_lines).wrap(ratatui::widgets::Wrap { trim: false }),
                detail_chunks[0],
            );

            // Clickable action buttons inside Track Details card
            let check_lbl = "[ Check Quality ]";
            let album_lbl = "[ View Full Album ▸ ]";
            let bx = detail_chunks[1].x + 1;
            let check_w =
                (check_lbl.chars().count() as u16).min(detail_chunks[1].width.saturating_sub(1));
            let album_w =
                (album_lbl.chars().count() as u16).min(detail_chunks[1].width.saturating_sub(1));

            self.hitboxes.picker_check_quality_btn = Rect::new(bx, detail_chunks[1].y, check_w, 1);
            if detail_chunks[1].height >= 2 {
                self.hitboxes.picker_view_album_btn =
                    Rect::new(bx, detail_chunks[1].y + 1, album_w, 1);
            }

            let btn_lines = vec![
                Line::from(vec![
                    Span::raw(" "),
                    Span::styled(
                        check_lbl,
                        Style::default()
                            .fg(theme.primary)
                            .add_modifier(Modifier::BOLD),
                    ),
                ]),
                Line::from(vec![
                    Span::raw(" "),
                    Span::styled(
                        album_lbl,
                        Style::default()
                            .fg(theme.accent)
                            .add_modifier(Modifier::BOLD),
                    ),
                ]),
            ];
            f.render_widget(Paragraph::new(btn_lines), detail_chunks[1]);
        } else {
            let msg = if !self.picker.filter_text.is_empty() {
                " No matches for filter — press [Enter] or [C] to clear filter."
            } else {
                " Select a song on the left to view details."
            };
            let empty_p = Paragraph::new(msg).style(Style::default().fg(theme.text_dim));
            f.render_widget(empty_p, detail_inner);
        }
    }
}
