//! Rendering for `[2] Library` (Downloaded Albums & Songs) and shared Mini Transport Bar.

use ratatui::layout::{Constraint, Direction, Layout, Rect};
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, BorderType, Borders, List, ListItem, Paragraph, Wrap};

use crate::ui::theme::ThemePalette;

use super::library::LibraryRow;
use super::state::DownloaderState;
use super::types::safe_truncate;

impl DownloaderState {
    pub(super) fn render_mini_transport_bar(
        &mut self,
        f: &mut ratatui::Frame,
        area: Rect,
        theme: &ThemePalette,
        show_export_btn: bool,
    ) {
        let block = Block::default()
            .borders(Borders::ALL)
            .border_type(BorderType::Rounded)
            .border_style(Style::default().fg(theme.border));
        let inner = block.inner(area);
        f.render_widget(block, area);

        if inner.width < 20 || inner.height == 0 {
            return;
        }

        let is_playing = self.player.is_playing();
        let (cur, total) = self.player.position();
        let vol = self.player.volume_pct();

        let play_btn = if is_playing {
            " [❚❚ PAUSE] "
        } else {
            " [▶ PLAY]  "
        };
        let play_color = if is_playing {
            theme.success
        } else {
            theme.warning
        };

        let track_label = self
            .active_lab_track
            .as_ref()
            .and_then(|p| p.file_name().and_then(|s| s.to_str()))
            .map(|s| s.to_string())
            .or_else(|| self.player.track_info().map(|i| i.title))
            .unwrap_or_else(|| "No track loaded".to_string());

        let cur_s = format!("{:02}:{:02}", (cur as u64) / 60, (cur as u64) % 60);
        let tot_s = format!("{:02}:{:02}", (total as u64) / 60, (total as u64) % 60);
        let time_str = format!(" {}/{} ", cur_s, tot_s);

        let eq_badge = if self.eq.bypass {
            "[EQ:OFF]"
        } else {
            "[EQ:ON]"
        };
        let eq_color = if self.eq.bypass {
            theme.text_dim
        } else {
            theme.accent
        };
        let vol_str = format!(" Vol:{:3}% ", vol);
        let export_label = if show_export_btn {
            " [X Export EQ] "
        } else {
            ""
        };

        let fixed_w = play_btn.chars().count()
            + time_str.chars().count()
            + vol_str.chars().count()
            + eq_badge.chars().count()
            + export_label.chars().count()
            + 6;
        let avail_dyn = (inner.width as usize).saturating_sub(fixed_w);
        let title_w = (avail_dyn / 2).clamp(10, 32);
        let bar_w = avail_dyn.saturating_sub(title_w).clamp(6, 28);

        let ratio = if total > 0.0 {
            (cur / total).clamp(0.0, 1.0)
        } else {
            0.0
        };
        let filled = ((ratio * bar_w as f32).round() as usize).min(bar_w);
        let empty = bar_w.saturating_sub(filled);

        let shown_title = safe_truncate(&track_label, title_w);
        let padded_title = format!("{:<w$} ", shown_title, w = title_w);

        let play_w = play_btn.chars().count() as u16;
        self.hitboxes.mini_play_btn = Rect::new(inner.x, inner.y, play_w, 1);

        let seek_x = inner.x
            + play_w
            + padded_title.chars().count() as u16
            + time_str.chars().count() as u16;
        self.hitboxes.mini_seek_bar =
            Rect::new(seek_x, inner.y, (bar_w as u16).saturating_add(2), 1);

        let vol_w = vol_str.chars().count() as u16;
        let eq_w = eq_badge.chars().count() as u16;
        let mut spans = vec![
            Span::styled(
                play_btn,
                Style::default().fg(play_color).add_modifier(Modifier::BOLD),
            ),
            Span::styled(
                padded_title,
                Style::default().fg(theme.text).add_modifier(Modifier::BOLD),
            ),
            Span::styled(time_str, Style::default().fg(theme.accent)),
            Span::styled("[", Style::default().fg(theme.border)),
            Span::styled("█".repeat(filled), Style::default().fg(theme.primary)),
            Span::styled("░".repeat(empty), Style::default().fg(theme.text_dim)),
            Span::styled("]", Style::default().fg(theme.border)),
            Span::styled(vol_str, Style::default().fg(theme.text_dim)),
            Span::styled(
                eq_badge,
                Style::default().fg(eq_color).add_modifier(Modifier::BOLD),
            ),
        ];

        if show_export_btn {
            let exp_w = export_label.chars().count() as u16;
            let exp_x = seek_x + (bar_w as u16).saturating_add(2) + vol_w + eq_w + 1;
            self.hitboxes.eq_export_btn = Rect::new(exp_x, inner.y, exp_w, 1);
            spans.push(Span::raw(" "));
            spans.push(Span::styled(
                export_label,
                Style::default()
                    .fg(theme.secondary)
                    .add_modifier(Modifier::BOLD),
            ));
        }

        f.render_widget(Paragraph::new(Line::from(spans)), inner);
    }

    pub(super) fn render_library_tab(
        &mut self,
        f: &mut ratatui::Frame,
        area: Rect,
        theme: &ThemePalette,
    ) {
        let root_chunks = Layout::default()
            .direction(Direction::Vertical)
            .constraints([
                Constraint::Min(8),    // Dual-pane browser
                Constraint::Length(3), // Mini Transport Bar
            ])
            .split(area);

        let panes = Layout::default()
            .direction(Direction::Horizontal)
            .constraints([Constraint::Percentage(65), Constraint::Percentage(35)])
            .split(root_chunks[0]);

        // Left Pane: Library Tree (Albums & Singles)
        let rows = self.library.visible_rows();
        let album_count = self.library.albums.len();
        let track_count = self.library.total_track_count();
        let filter_label = if self.library.is_filtering {
            format!(" Filter: {}_ ", self.library.filter_text)
        } else if !self.library.filter_text.is_empty() {
            format!(
                " Filter: '{}' (/) ",
                safe_truncate(&self.library.filter_text, 16)
            )
        } else {
            " Filter: [/] · Refresh: [R] ".to_string()
        };

        let left_title = format!(
            " Downloaded Library ({} Albums · {} Songs) ·{} ",
            album_count, track_count, filter_label
        );
        let left_block = Block::default()
            .title(Span::styled(
                left_title,
                Style::default()
                    .fg(theme.secondary)
                    .add_modifier(Modifier::BOLD),
            ))
            .borders(Borders::ALL)
            .border_type(BorderType::Rounded)
            .border_style(Style::default().fg(if self.library.is_filtering {
                theme.accent
            } else {
                theme.border
            }));
        let left_inner = left_block.inner(panes[0]);
        f.render_widget(left_block, panes[0]);

        self.hitboxes.lib_list_area = left_inner;
        self.hitboxes.lib_filter_box =
            Rect::new(panes[0].x, panes[0].y, panes[0].width.saturating_sub(14), 1);
        self.hitboxes.lib_refresh_btn = Rect::new(
            panes[0].x + panes[0].width.saturating_sub(14),
            panes[0].y,
            13,
            1,
        );
        self.hitboxes.lib_row_rects.clear();

        if rows.is_empty() {
            let empty_lines = if !self.library.filter_text.is_empty() {
                vec![
                    Line::from(""),
                    Line::from(Span::styled(
                        "   No tracks match your filter.",
                        Style::default().fg(theme.text).add_modifier(Modifier::BOLD),
                    )),
                    Line::from(Span::styled(
                        "   Press Esc or / to clear filter.",
                        Style::default().fg(theme.text_dim),
                    )),
                ]
            } else {
                vec![
                    Line::from(""),
                    Line::from(Span::styled(
                        "   No downloaded music found in ~/Music yet.",
                        Style::default().fg(theme.text).add_modifier(Modifier::BOLD),
                    )),
                    Line::from(Span::styled(
                        "   Download tracks in [1] Queue or press [R] to rescan ~/Music.",
                        Style::default().fg(theme.text_dim),
                    )),
                ]
            };
            f.render_widget(Paragraph::new(empty_lines), left_inner);
        } else {
            let avail_w = left_inner.width as usize;
            let items: Vec<ListItem> = rows
                .iter()
                .enumerate()
                .map(|(row_idx, row)| {
                    let is_sel = row_idx == self.library.selected_row;
                    let prefix = if is_sel { "▸ " } else { "  " };
                    match *row {
                        LibraryRow::AlbumHeader(ai) => {
                            let album = &self.library.albums[ai];
                            let arrow = if album.expanded { "▾" } else { "▸" };
                            let fmt = album.primary_format();
                            let meta = format!("{} tracks · {}", album.tracks.len(), fmt);
                            let name_w = avail_w.saturating_sub(meta.len() + 14).max(12);
                            let shown_name = safe_truncate(&album.name, name_w);
                            let line = format!(
                                "{}{} [ALBUM] {:<w$} {}",
                                prefix,
                                arrow,
                                shown_name,
                                meta,
                                w = name_w
                            );
                            let style = if is_sel {
                                Style::default()
                                    .fg(theme.accent)
                                    .add_modifier(Modifier::BOLD)
                            } else {
                                Style::default()
                                    .fg(theme.primary)
                                    .add_modifier(Modifier::BOLD)
                            };
                            ListItem::new(Line::from(Span::styled(line, style)))
                        }
                        LibraryRow::AlbumTrack(ai, ti) => {
                            let t = &self.library.albums[ai].tracks[ti];
                            let badge = t.origin.badge();
                            let right = format!(
                                "{}  {:<4} {}",
                                t.formatted_duration(),
                                safe_truncate(&t.format, 4),
                                badge
                            );
                            let name_w = avail_w.saturating_sub(right.len() + 7).max(12);
                            let shown = safe_truncate(&t.filename(), name_w);
                            let is_playing_this =
                                self.active_lab_track.as_deref() == Some(t.path.as_path());
                            let mark = if is_playing_this { "♪" } else { " " };
                            let line =
                                format!("{}  {} {:<w$} {}", prefix, mark, shown, right, w = name_w);
                            let style = if is_sel {
                                Style::default()
                                    .fg(theme.accent)
                                    .add_modifier(Modifier::BOLD)
                            } else if is_playing_this {
                                Style::default().fg(theme.success)
                            } else {
                                Style::default().fg(theme.text)
                            };
                            ListItem::new(Line::from(Span::styled(line, style)))
                        }
                        LibraryRow::SingleTrack(si) => {
                            let t = &self.library.singles[si];
                            let badge = t.origin.badge();
                            let right = format!(
                                "{}  {:<4} {}",
                                t.formatted_duration(),
                                safe_truncate(&t.format, 4),
                                badge
                            );
                            let name_w = avail_w.saturating_sub(right.len() + 6).max(12);
                            let shown = safe_truncate(&t.filename(), name_w);
                            let is_playing_this =
                                self.active_lab_track.as_deref() == Some(t.path.as_path());
                            let line = format!("{}♪ {:<w$} {}", prefix, shown, right, w = name_w);
                            let style = if is_sel {
                                Style::default()
                                    .fg(theme.accent)
                                    .add_modifier(Modifier::BOLD)
                            } else if is_playing_this {
                                Style::default().fg(theme.success)
                            } else {
                                Style::default().fg(theme.text)
                            };
                            ListItem::new(Line::from(Span::styled(line, style)))
                        }
                    }
                })
                .collect();

            let list = List::new(items);
            f.render_stateful_widget(list, left_inner, &mut self.library.list_state);

            let offset = self.library.list_state.offset();
            let max_y = left_inner.y + left_inner.height;
            for (i, _) in rows.iter().enumerate().skip(offset) {
                let y = left_inner.y + (i - offset) as u16;
                if y >= max_y {
                    break;
                }
                self.hitboxes
                    .lib_row_rects
                    .push((Rect::new(left_inner.x, y, left_inner.width, 1), i));
            }
        }

        // Right Pane: Selected Track / Album Details & Quick Actions Hint
        let right_block = Block::default()
            .title(Span::styled(
                " Details & Actions ",
                Style::default()
                    .fg(theme.primary)
                    .add_modifier(Modifier::BOLD),
            ))
            .borders(Borders::ALL)
            .border_type(BorderType::Rounded)
            .border_style(Style::default().fg(theme.border));
        let right_inner = right_block.inner(panes[1]);
        f.render_widget(right_block, panes[1]);

        let detail_lines = match self.library.selected_row_item() {
            Some(LibraryRow::AlbumHeader(ai)) => {
                let alb = &self.library.albums[ai];
                let total_mb = alb.total_size_bytes() as f64 / (1024.0 * 1024.0);
                vec![
                    Line::from(vec![
                        Span::styled("Album:    ", Style::default().fg(theme.text_dim)),
                        Span::styled(
                            alb.name.clone(),
                            Style::default().fg(theme.text).add_modifier(Modifier::BOLD),
                        ),
                    ]),
                    Line::from(vec![
                        Span::styled("Artist:   ", Style::default().fg(theme.text_dim)),
                        Span::styled(alb.artist.clone(), Style::default().fg(theme.text)),
                    ]),
                    Line::from(vec![
                        Span::styled("Tracks:   ", Style::default().fg(theme.text_dim)),
                        Span::styled(
                            format!("{} files ({:.1} MB)", alb.tracks.len(), total_mb),
                            Style::default().fg(theme.secondary),
                        ),
                    ]),
                    Line::from(vec![
                        Span::styled("Format:   ", Style::default().fg(theme.text_dim)),
                        Span::styled(alb.primary_format(), Style::default().fg(theme.success)),
                    ]),
                    Line::from(vec![
                        Span::styled("Artwork:  ", Style::default().fg(theme.text_dim)),
                        Span::styled(
                            if alb.has_cover_art {
                                "Cover Art Found"
                            } else {
                                "Embedded / None"
                            },
                            Style::default().fg(theme.text),
                        ),
                    ]),
                    Line::from(""),
                    Line::from(Span::styled(
                        "Actions (or Right-Click):",
                        Style::default()
                            .fg(theme.accent)
                            .add_modifier(Modifier::BOLD),
                    )),
                    Line::from(Span::styled(
                        "  [Enter] Expand / Collapse",
                        Style::default().fg(theme.text),
                    )),
                    Line::from(Span::styled(
                        "  [P]     Play Track 1",
                        Style::default().fg(theme.text),
                    )),
                    Line::from(Span::styled(
                        "  [X]     Batch Export Album w/ EQ",
                        Style::default().fg(theme.text),
                    )),
                    Line::from(Span::styled(
                        "  [R]     Rescan ~/Music",
                        Style::default().fg(theme.text),
                    )),
                ]
            }
            Some(row) => {
                if let Some(t) = self.library.track_for_row(row) {
                    let sr_khz = t
                        .sample_rate
                        .map(|r| format!("{:.1} kHz", r as f32 / 1000.0))
                        .unwrap_or_else(|| "Unknown".to_string());
                    let bd = t
                        .bit_depth
                        .map(|b| format!("{}-bit", b))
                        .unwrap_or_else(|| "Std".to_string());
                    let pending_del =
                        self.library.pending_delete_path.as_deref() == Some(t.path.as_path());
                    let mut lines = vec![
                        Line::from(vec![
                            Span::styled("Title:    ", Style::default().fg(theme.text_dim)),
                            Span::styled(
                                t.title.clone(),
                                Style::default().fg(theme.text).add_modifier(Modifier::BOLD),
                            ),
                        ]),
                        Line::from(vec![
                            Span::styled("Artist:   ", Style::default().fg(theme.text_dim)),
                            Span::styled(t.artist.clone(), Style::default().fg(theme.text)),
                        ]),
                        Line::from(vec![
                            Span::styled("Format:   ", Style::default().fg(theme.text_dim)),
                            Span::styled(
                                format!("{} · {} / {}", t.format, bd, sr_khz),
                                Style::default().fg(theme.success),
                            ),
                        ]),
                        Line::from(vec![
                            Span::styled("Length:   ", Style::default().fg(theme.text_dim)),
                            Span::styled(
                                format!("{}  ({})", t.formatted_duration(), t.formatted_size()),
                                Style::default().fg(theme.secondary),
                            ),
                        ]),
                        Line::from(vec![
                            Span::styled("Source:   ", Style::default().fg(theme.text_dim)),
                            Span::styled(t.origin.label(), Style::default().fg(theme.accent)),
                        ]),
                        Line::from(""),
                        Line::from(Span::styled(
                            "Actions (or Right-Click):",
                            Style::default()
                                .fg(theme.accent)
                                .add_modifier(Modifier::BOLD),
                        )),
                        Line::from(Span::styled(
                            "  [Enter] Play Track",
                            Style::default().fg(theme.text),
                        )),
                        Line::from(Span::styled(
                            "  [E]     Send to EQ Lab",
                            Style::default().fg(theme.text),
                        )),
                        Line::from(Span::styled(
                            "  [C]     Send to Audio Editor",
                            Style::default().fg(theme.text),
                        )),
                        Line::from(Span::styled(
                            "  [+]     Add to Merge Queue",
                            Style::default().fg(theme.text),
                        )),
                        Line::from(Span::styled(
                            "  [X]     Export with EQ",
                            Style::default().fg(theme.text),
                        )),
                        Line::from(Span::styled(
                            "  [Del]   Delete from Disk",
                            Style::default().fg(theme.error),
                        )),
                    ];
                    if pending_del {
                        lines.push(Line::from(""));
                        lines.push(Line::from(Span::styled(
                            "  ⚠ Press [Del] again to confirm delete!",
                            Style::default()
                                .fg(theme.error)
                                .add_modifier(Modifier::BOLD),
                        )));
                    }
                    lines
                } else {
                    vec![Line::from(Span::styled(
                        "Select a track or album.",
                        Style::default().fg(theme.text_dim),
                    ))]
                }
            }
            None => vec![Line::from(Span::styled(
                "Select a track or album to view details and send to the Editing Lab.",
                Style::default().fg(theme.text_dim),
            ))],
        };

        f.render_widget(
            Paragraph::new(detail_lines).wrap(Wrap { trim: false }),
            right_inner,
        );

        // Bottom: Shared Mini Transport Bar
        self.render_mini_transport_bar(f, root_chunks[1], theme, false);
    }
}
