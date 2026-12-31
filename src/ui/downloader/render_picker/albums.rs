use crate::ui::downloader::state::DownloaderState;
use crate::ui::downloader::types::AlbumReleaseCluster;
use crate::ui::downloader::types::{
    clean_album_track_title, friendly_availability_badge, friendly_quality_compact, safe_truncate,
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
    pub(super) fn render_picker_albums(
        &mut self,
        f: &mut ratatui::Frame,
        theme: &ThemePalette,
        list_chunk: Rect,
        clusters: &[AlbumReleaseCluster],
    ) {
        let matching_count = clusters.len();
        let album_panes = Layout::default()
            .direction(Direction::Horizontal)
            .constraints([
                Constraint::Percentage(48), // Left: Clean 2-line Album Cards with Instant/Queue/Donor
                Constraint::Percentage(52), // Right: Cleaned Album Tracks + What's Included
            ])
            .split(list_chunk);

        let left_inner_w = album_panes[0].width.saturating_sub(3) as usize;

        // Left Pane: Clean 2-Line Album Cards (zero jargon, zero clipping, prominent Instant/Queue/Donor)
        let items: Vec<ListItem> = clusters
            .iter()
            .enumerate()
            .map(|(disp_idx, c)| {
                let is_selected = disp_idx == self.picker.selected_idx;
                let cursor = if is_selected { "▸ " } else { "  " };

                let cluster_eta = format!(
                    "~{}s",
                    ((c.total_size_bytes as f64)
                        / ((c.tracks.len().max(1) as f64 * 1_500_000.0).max(500_000.0)))
                    .ceil() as u64
                );

                let songs_tag = if c.tracks.len() == 1 {
                    "1 song".to_string()
                } else {
                    format!("{} songs", c.tracks.len())
                };

                let probe_suffix = if c.has_probed_tracks() {
                    let (_, _, fakes) = c.inspected_counts();
                    if fakes > 0 {
                        " ⚠"
                    } else {
                        " ✓"
                    }
                } else {
                    ""
                };

                let right_meta = format!("{}{}", songs_tag, probe_suffix);
                let right_meta_w = right_meta.chars().count();
                let name_budget = left_inner_w.saturating_sub(2 + right_meta_w + 2).max(10);
                let album_label = match c.artist.as_deref() {
                    Some(artist)
                        if !c
                            .directory
                            .to_ascii_lowercase()
                            .contains(&artist.to_ascii_lowercase()) =>
                    {
                        format!("{artist} — {}", c.directory)
                    }
                    _ => c.directory.clone(),
                };
                let dir_display = safe_truncate(&album_label, name_budget);
                let pad_spaces = left_inner_w
                    .saturating_sub(2 + dir_display.chars().count() + right_meta_w)
                    .max(1);

                let line1_spans = vec![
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
                        dir_display,
                        if is_selected {
                            Style::default()
                                .fg(theme.accent)
                                .add_modifier(Modifier::BOLD)
                        } else {
                            Style::default().fg(theme.text)
                        },
                    ),
                    Span::raw(" ".repeat(pad_spaces)),
                    Span::styled(
                        songs_tag,
                        Style::default().fg(if is_selected {
                            theme.primary
                        } else {
                            theme.text_dim
                        }),
                    ),
                    Span::styled(
                        probe_suffix,
                        Style::default()
                            .fg(if probe_suffix.contains('⚠') {
                                Color::Red
                            } else {
                                Color::Green
                            })
                            .add_modifier(Modifier::BOLD),
                    ),
                ];

                // Compact plain-English quality label for the album
                let (qual_lbl, qual_color) = if c.has_probed_tracks() {
                    let (_, _, fakes) = c.inspected_counts();
                    if fakes > 0 {
                        ("⚠ Fake", Color::Red)
                    } else {
                        ("✓ Real", Color::Green)
                    }
                } else if c.max_bit_depth().unwrap_or(16) >= 24
                    || c.max_sample_rate().unwrap_or(44100) >= 88200
                {
                    ("HD 24b", Color::LightCyan)
                } else {
                    ("CD", Color::Green)
                };

                let (avail_badge, _, avail_color) = friendly_availability_badge(c.in_queue);
                let size_str = c.formatted_size();

                let line2_spans = vec![
                    Span::raw("  "),
                    Span::styled(
                        qual_lbl,
                        Style::default().fg(qual_color).add_modifier(Modifier::BOLD),
                    ),
                    Span::styled(" · ", Style::default().fg(theme.text_dim)),
                    Span::styled(
                        avail_badge,
                        Style::default()
                            .fg(avail_color)
                            .add_modifier(Modifier::BOLD),
                    ),
                    Span::styled(" · ", Style::default().fg(theme.text_dim)),
                    Span::styled(cluster_eta, Style::default().fg(theme.primary)),
                    Span::styled(" · ", Style::default().fg(theme.text_dim)),
                    Span::styled(size_str, Style::default().fg(theme.text_dim)),
                ];

                ListItem::new(vec![Line::from(line1_spans), Line::from(line2_spans)])
            })
            .collect();

        let left_title = if matching_count > 0 {
            format!(
                " Albums ({} of {}) ",
                self.picker.selected_idx + 1,
                matching_count
            )
        } else {
            " No Matching Albums Found ".to_string()
        };

        let left_block = Block::default()
            .title(Span::styled(
                left_title,
                Style::default()
                    .fg(theme.primary)
                    .add_modifier(Modifier::BOLD),
            ))
            .borders(Borders::ALL)
            .border_type(BorderType::Rounded)
            .border_style(Style::default().fg(theme.primary));

        self.hitboxes.picker_list_area = left_block.inner(album_panes[0]);
        self.hitboxes.picker_list_item_height = 2;

        let album_list = List::new(items).block(left_block);
        f.render_stateful_widget(album_list, album_panes[0], &mut self.picker.list_state);

        let scrollbar = Scrollbar::default()
            .orientation(ScrollbarOrientation::VerticalRight)
            .begin_symbol(Some("^"))
            .end_symbol(Some("v"));
        let mut scrollbar_state =
            ScrollbarState::new(matching_count).position(self.picker.selected_idx);
        f.render_stateful_widget(scrollbar, album_panes[0], &mut scrollbar_state);

        // Right Pane: Clean Album Tracks + Album Info & What's Included
        let right_chunks = Layout::default()
            .direction(Direction::Vertical)
            .constraints([
                Constraint::Min(4),    // Album Tracks (cleaned titles, clickable)
                Constraint::Length(4), // Album Info & What's Included
            ])
            .split(album_panes[1]);

        if let Some(c) = clusters.get(self.picker.selected_idx) {
            let tracks_inner_w = right_chunks[0].width.saturating_sub(2) as usize;
            let right_cols_w = 17usize; // " HD 24b  41.4 MB"
            let title_budget = tracks_inner_w.saturating_sub(5 + right_cols_w).max(12);

            let track_items: Vec<ListItem> = c
                .tracks
                .iter()
                .enumerate()
                .map(|(t_idx, t)| {
                    let is_target = c.target_track_idx == Some(t_idx);
                    let cleaned_song = clean_album_track_title(&t.filename, &c.directory);
                    let star_suffix = if is_target { " ★" } else { "" };
                    let title_cap = title_budget
                        .saturating_sub(star_suffix.chars().count())
                        .max(8);
                    let title_display = safe_truncate(&cleaned_song, title_cap);
                    let full_title = format!("{}{}", title_display, star_suffix);

                    let auth = t.evaluate_authenticity();
                    let (q_lbl, q_color) =
                        friendly_quality_compact(&auth, t.bit_depth, t.sample_rate);
                    let mb_val = (t.size as f64) / (1024.0 * 1024.0);
                    let size_str = format!("{:>4.0} MB", mb_val);
                    let num_str = format!(" {:02}. ", t_idx + 1);

                    let pad = title_budget
                        .saturating_sub(full_title.chars().count())
                        .max(1);

                    let title_style = if is_target {
                        Style::default()
                            .fg(theme.accent)
                            .add_modifier(Modifier::BOLD)
                    } else {
                        Style::default().fg(theme.text)
                    };

                    let line_spans = vec![
                        Span::styled(
                            num_str,
                            if is_target {
                                Style::default()
                                    .fg(theme.accent)
                                    .add_modifier(Modifier::BOLD)
                            } else {
                                Style::default().fg(theme.text_dim)
                            },
                        ),
                        Span::styled(full_title, title_style),
                        Span::raw(" ".repeat(pad)),
                        Span::styled(
                            format!("{:<7}", q_lbl),
                            Style::default().fg(q_color).add_modifier(Modifier::BOLD),
                        ),
                        Span::styled(size_str, Style::default().fg(theme.text_dim)),
                    ];
                    ListItem::new(Line::from(line_spans))
                })
                .collect();

            let header_user = safe_truncate(&c.username, 16);
            let tracks_title = format!(
                " Album Tracks ({} songs · @{}) ",
                c.tracks.len(),
                header_user
            );
            let track_block = Block::default()
                .title(Span::styled(
                    tracks_title,
                    Style::default()
                        .fg(theme.secondary)
                        .add_modifier(Modifier::BOLD),
                ))
                .borders(Borders::ALL)
                .border_type(BorderType::Rounded)
                .border_style(Style::default().fg(theme.secondary));
            let track_inner = track_block.inner(right_chunks[0]);

            // Record clickable hitboxes for every visible album track row
            for (row_idx, _) in c.tracks.iter().enumerate() {
                if (row_idx as u16) >= track_inner.height {
                    break;
                }
                self.hitboxes.picker_album_track_rows.push((
                    Rect::new(
                        track_inner.x,
                        track_inner.y + row_idx as u16,
                        track_inner.width,
                        1,
                    ),
                    row_idx,
                ));
            }

            let track_list_widget = List::new(track_items).block(track_block);
            f.render_widget(track_list_widget, right_chunks[0]);

            // Bottom-Right: Album Info & What's Included (plain English, zero jargon, Instant/Queue/Donor)
            let (avail_badge, _, avail_color) = friendly_availability_badge(c.in_queue);
            let info_inner_w = right_chunks[1].width.saturating_sub(2) as usize;
            let cover_txt = if !c.companion_images.is_empty() {
                "● Cover Art"
            } else {
                "● Auto Cover"
            };
            let dest_prefix = " Saves to: ~/Music/";
            let dest_budget = info_inner_w
                .saturating_sub(dest_prefix.chars().count() + 1)
                .max(8);
            let dest_dir = safe_truncate(&c.directory, dest_budget);

            let assets_lines = vec![
                Line::from(vec![
                    Span::raw(" "),
                    Span::styled(
                        avail_badge,
                        Style::default()
                            .fg(avail_color)
                            .add_modifier(Modifier::BOLD),
                    ),
                    Span::styled(
                        format!(" · {}", c.formatted_speed()),
                        Style::default().fg(theme.primary),
                    ),
                    Span::styled(" · ", Style::default().fg(theme.text_dim)),
                    Span::styled(cover_txt, Style::default().fg(Color::Green)),
                    Span::styled(" · ", Style::default().fg(theme.text_dim)),
                    Span::styled("● Lyrics", Style::default().fg(Color::Green)),
                    Span::styled(" · ", Style::default().fg(theme.text_dim)),
                    Span::styled("● Tags", Style::default().fg(theme.accent)),
                ]),
                Line::from(vec![
                    Span::styled(dest_prefix, Style::default().fg(theme.text_dim)),
                    Span::styled(format!("{}/", dest_dir), Style::default().fg(theme.text)),
                ]),
            ];

            let assets_p = Paragraph::new(assets_lines).block(
                Block::default()
                    .title(Span::styled(
                        " Album Info & What's Included ",
                        Style::default()
                            .fg(theme.accent)
                            .add_modifier(Modifier::BOLD),
                    ))
                    .borders(Borders::ALL)
                    .border_type(BorderType::Rounded)
                    .border_style(Style::default().fg(theme.accent)),
            );
            f.render_widget(assets_p, right_chunks[1]);
        } else {
            let msg = if !self.picker.filter_text.is_empty() {
                " No matches for filter — press [Enter] or [C] to clear filter."
            } else {
                " Select an album on the left to preview its tracks."
            };
            let empty_p = Paragraph::new(msg).block(
                Block::default()
                    .title(" Album Tracks ")
                    .borders(Borders::ALL)
                    .border_type(BorderType::Rounded)
                    .border_style(Style::default().fg(theme.text_dim)),
            );
            f.render_widget(empty_p, album_panes[1]);
        }
    }
}
