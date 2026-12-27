//! Rendering for Query Override, Release Picker, Seed Expansion, and Advanced Search modals.

use ratatui::layout::{Alignment, Constraint, Direction, Layout, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{
    Block, BorderType, Borders, Clear, List, ListItem, Paragraph, Scrollbar, ScrollbarOrientation,
    ScrollbarState,
};

use crate::ui::preset_modal::centered_rect;
use crate::ui::theme::ThemePalette;

use super::state::DownloaderState;
use super::types::{
    clean_album_track_title, friendly_availability_badge, friendly_eta_compact,
    friendly_quality_compact, friendly_quality_full, friendly_sort_label, safe_truncate,
    AcquisitionPolicy, SwarmDepthPreset,
};

impl DownloaderState {
    pub(super) fn render_query_override_modal(
        &mut self,
        f: &mut ratatui::Frame,
        area: Rect,
        theme: &ThemePalette,
    ) {
        let popup_area = centered_rect(65, 30, area);
        self.hitboxes.query_override_rect = popup_area;
        f.render_widget(Clear, popup_area);

        let block = Block::default()
            .title(" SOULSEEK SWARM QUERY OVERRIDE (NO LOSSLESS SEEDS FOUND) ")
            .borders(Borders::ALL)
            .border_style(Style::default().fg(theme.warning));
        let inner = block.inner(popup_area);
        f.render_widget(block, popup_area);

        let chunks = Layout::default()
            .direction(Direction::Vertical)
            .constraints([
                Constraint::Length(3),
                Constraint::Length(3),
                Constraint::Length(2),
            ])
            .split(inner);

        let info = Paragraph::new(vec![
            Line::from(Span::styled(
                "Initial automated Soulseek search returned 0 lossless seeds.",
                Style::default().fg(Color::Yellow),
            )),
            Line::from(Span::styled(
                "Enter a refined or simplified search term below (e.g. track title only):",
                Style::default().fg(theme.text),
            )),
        ]);
        f.render_widget(info, chunks[0]);

        let input_box = Paragraph::new(format!("> {}_", self.query_override_input))
            .style(
                Style::default()
                    .fg(theme.primary)
                    .add_modifier(Modifier::BOLD),
            )
            .block(
                Block::default()
                    .title(" CUSTOM SOULSEEK SEARCH QUERY ")
                    .borders(Borders::ALL)
                    .border_style(Style::default().fg(theme.accent)),
            );
        f.render_widget(input_box, chunks[1]);

        let guide = Paragraph::new(Line::from(vec![
            Span::styled(
                " [Enter] ",
                Style::default()
                    .fg(theme.accent)
                    .add_modifier(Modifier::BOLD),
            ),
            Span::styled("Re-hunt Swarm  |  ", Style::default().fg(theme.text)),
            Span::styled(
                " [Esc] ",
                Style::default()
                    .fg(theme.text_dim)
                    .add_modifier(Modifier::BOLD),
            ),
            Span::styled("Cancel / Abort", Style::default().fg(theme.text_dim)),
        ]))
        .alignment(Alignment::Center);
        f.render_widget(guide, chunks[2]);
    }

    pub(super) fn render_lossless_selector_modal(
        &mut self,
        f: &mut ratatui::Frame,
        area: Rect,
        theme: &ThemePalette,
    ) {
        let popup_area = centered_rect(98, 94, area);
        f.render_widget(Clear, popup_area);

        let filtered_indices = self.filtered_lossless_indices();
        let clusters = if self.picker.download_entire_album {
            self.album_release_clusters()
        } else {
            Vec::new()
        };
        let total_count = if self.picker.download_entire_album {
            clusters.len()
        } else {
            self.picker.candidates.len()
        };
        let matching_count = if self.picker.download_entire_album {
            clusters.len()
        } else {
            filtered_indices.len()
        };

        if matching_count > 0 {
            self.picker.selected_idx = self.picker.selected_idx.min(matching_count - 1);
            self.picker
                .list_state
                .select(Some(self.picker.selected_idx));
        } else {
            self.picker.list_state.select(None);
        }

        let title_text = if self.picker.download_entire_album {
            if !self.picker.filter_text.is_empty() {
                format!(
                    " Pick an Album ({} of {} · Filter: '{}') ",
                    matching_count, total_count, self.picker.filter_text
                )
            } else {
                format!(" Pick an Album ({} found) ", total_count)
            }
        } else if !self.picker.filter_text.is_empty() {
            format!(
                " Pick a Download ({} of {} · Filter: '{}') ",
                matching_count, total_count, self.picker.filter_text
            )
        } else {
            format!(" Pick a Download ({} found) ", total_count)
        };

        let keybinds_label = " [ Keybinds ] ";
        let modal_block = Block::default()
            .title(Span::styled(
                title_text,
                Style::default()
                    .fg(theme.accent)
                    .add_modifier(Modifier::BOLD),
            ))
            .title_top(
                Line::from(Span::styled(
                    keybinds_label,
                    Style::default()
                        .fg(theme.secondary)
                        .add_modifier(Modifier::BOLD),
                ))
                .right_aligned(),
            )
            .borders(Borders::ALL)
            .border_type(BorderType::Rounded)
            .border_style(Style::default().fg(theme.accent));

        self.hitboxes.picker_modal_rect = popup_area;
        let kb_w = keybinds_label.chars().count() as u16;
        if popup_area.width > kb_w + 2 {
            self.hitboxes.picker_keybinds_btn = Rect::new(
                popup_area.x + popup_area.width - kb_w - 1,
                popup_area.y,
                kb_w,
                1,
            );
        }

        let inner_area = modal_block.inner(popup_area);
        f.render_widget(modal_block, popup_area);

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

        // Clear dynamic picker hitboxes before painting
        self.hitboxes.picker_scope_single = Rect::default();
        self.hitboxes.picker_scope_album = Rect::default();
        self.hitboxes.picker_sort_btn = Rect::default();
        self.hitboxes.picker_filter_btn = Rect::default();
        self.hitboxes.picker_check_quality_btn = Rect::default();
        self.hitboxes.picker_view_album_btn = Rect::default();
        self.hitboxes.picker_swarm_dropdown_btn = Rect::default();
        self.hitboxes.picker_search_more_btn = Rect::default();
        self.hitboxes.picker_stop_search_btn = Rect::default();
        self.hitboxes.picker_swarm_dropdown_rect = Rect::default();
        self.hitboxes.picker_swarm_option_rects = [Rect::default(); 5];
        self.hitboxes.picker_album_track_rows.clear();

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

        // 1B. Live Non-Blocking Multi-Swarm Progress Banner + Exact-Aligned Clickable [ Stop ]
        // Uses a 2-column horizontal Layout so visual `[ Stop ]` and its hitbox share the exact same Rect
        // even when queries contain wide Unicode/CJK characters!
        if let Some(banner_area) = deep_banner_chunk {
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

        // 2. In-Modal Filter Bar (when active)
        if let Some(f_chunk) = filter_chunk {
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
                        "(Press [/] to refine filter, [Esc] to clear)"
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
        }

        // 3. Candidates / Album Releases List (Redesigned Song-First 2-Pane Layout)
        if self.picker.download_entire_album {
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
                    let dir_display = safe_truncate(&c.directory, name_budget);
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
                let empty_p = Paragraph::new(" Select an album on the left to preview its tracks.")
                    .block(
                        Block::default()
                            .title(" Album Tracks ")
                            .borders(Borders::ALL)
                            .border_type(BorderType::Rounded)
                            .border_style(Style::default().fg(theme.text_dim)),
                    );
                f.render_widget(empty_p, album_panes[1]);
            }
        } else {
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

            // Dynamic column widths so Song title always comes FIRST and never clips
            let avail_w = list_inner.width.saturating_sub(2) as usize;
            let qual_w: usize = 8; // "HD 24b  " / "CD      " / "✓ Real  "
            let status_w: usize = 13; // "● Instant    " / "◔ Queue: 3   " / "♦ Donor (14) "
            let speed_w: usize = 6; // "~3s   "
            let song_w: usize = avail_w
                .saturating_sub(2 + qual_w + status_w + speed_w)
                .max(12);

            let header_line = Line::from(vec![
                Span::raw("  "),
                Span::styled(
                    format!("{:<width$}", "Song", width = song_w),
                    Style::default()
                        .fg(theme.text_dim)
                        .add_modifier(Modifier::BOLD),
                ),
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
            f.render_widget(Paragraph::new(header_line), table_chunks[0]);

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

                    let auth = c.evaluate_authenticity();
                    let (q_lbl, q_color) =
                        friendly_quality_compact(&auth, c.bit_depth, c.sample_rate);
                    let (status_badge, _, status_color) = friendly_availability_badge(c.in_queue);
                    let status_display =
                        safe_truncate(&status_badge, status_w.saturating_sub(1).max(8));
                    let eta_compact = friendly_eta_compact(&c.formatted_eta());

                    let line_spans = vec![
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
                    ];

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
                let dir_str = c.directory_name();
                let clean_song = clean_album_track_title(&c.filename, &dir_str);
                let auth = c.evaluate_authenticity();
                let (q_full, q_desc, q_color) =
                    friendly_quality_full(&auth, c.bit_depth, c.sample_rate);
                let (avail_badge, avail_desc, avail_color) =
                    friendly_availability_badge(c.in_queue);
                let eta_compact = friendly_eta_compact(&c.formatted_eta());

                let info_lines = vec![
                    Line::from(Span::styled(
                        format!(" {}", safe_truncate(&clean_song, card_w)),
                        Style::default()
                            .fg(theme.accent)
                            .add_modifier(Modifier::BOLD),
                    )),
                    Line::from(Span::styled(
                        format!(" {}", safe_truncate(&dir_str, card_w)),
                        Style::default().fg(theme.text_dim),
                    )),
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
                let check_w = (check_lbl.chars().count() as u16)
                    .min(detail_chunks[1].width.saturating_sub(1));
                let album_w = (album_lbl.chars().count() as u16)
                    .min(detail_chunks[1].width.saturating_sub(1));

                self.hitboxes.picker_check_quality_btn =
                    Rect::new(bx, detail_chunks[1].y, check_w, 1);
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
                let empty_p = Paragraph::new(" Select a song on the left to view details.")
                    .style(Style::default().fg(theme.text_dim));
                f.render_widget(empty_p, detail_inner);
            }
        }

        // 4. Clean 1-Line Action Bar (all buttons clickable)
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

        let mut fx = footer_chunk.x + 1;
        let dl_w = dl_lbl.chars().count() as u16;
        self.hitboxes.picker_download_btn = Rect::new(fx, footer_chunk.y, dl_w, 1);
        fx = fx.saturating_add(dl_w + 3);

        let web_w = web_lbl.chars().count() as u16;
        self.hitboxes.picker_fast_web_btn = Rect::new(fx, footer_chunk.y, web_w, 1);
        fx = fx.saturating_add(web_w + 3);

        let mut footer_spans = vec![
            Span::raw(" "),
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
        f.render_widget(Paragraph::new(Line::from(footer_spans)), footer_chunk);

        // 4B. Anchored Swarm Depth Dropdown Overlay (floats cleanly below [ Swarms: N ▾ ])
        if self.picker.show_swarm_dropdown {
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

        // 5. Tri-Field Manual Entry & Re-Hunt Overlay Modal
        if self.picker.show_manual_entry_modal {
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

    pub(super) fn render_seed_expansion_modal(
        &mut self,
        f: &mut ratatui::Frame,
        area: Rect,
        theme: &ThemePalette,
    ) {
        if !self.seed_expansion.is_open {
            return;
        }

        let popup_width = 72.min(area.width.saturating_sub(4));
        let popup_height = 14.min(area.height.saturating_sub(4));
        let x = area.x + (area.width.saturating_sub(popup_width)) / 2;
        let y = area.y + (area.height.saturating_sub(popup_height)) / 2;
        let popup_area = Rect::new(x, y, popup_width, popup_height);
        self.hitboxes.seed_modal_rect = popup_area;

        f.render_widget(Clear, popup_area);

        let border_block = Block::default()
            .title(" [ SOULSEEK SEED AVAILABILITY ] ")
            .borders(Borders::ALL)
            .border_style(
                Style::default()
                    .fg(theme.accent)
                    .add_modifier(Modifier::BOLD),
            );
        f.render_widget(border_block, popup_area);

        let inner_area = popup_area.inner(ratatui::layout::Margin {
            vertical: 1,
            horizontal: 2,
        });
        let chunks = Layout::default()
            .direction(Direction::Vertical)
            .constraints([
                Constraint::Length(2), // Status header
                Constraint::Length(3), // Description
                Constraint::Length(2), // Search duration row
                Constraint::Length(2), // Action keys
            ])
            .split(inner_area);

        let found = self.seed_expansion.found_count;
        let target = self.seed_expansion.target_seeds;
        let next_target = target + 10;
        let duration = self.seed_expansion.duration_secs;

        let status_line = Line::from(vec![
            Span::styled(
                "SWARM STATUS: ",
                Style::default().fg(theme.text).add_modifier(Modifier::BOLD),
            ),
            Span::styled(
                format!("{} Lossless Seed(s) Discovered", found),
                Style::default()
                    .fg(if found > 0 { Color::Green } else { Color::Red })
                    .add_modifier(Modifier::BOLD),
            ),
            Span::raw("  |  "),
            Span::styled(
                format!("Target: {} Seeds", target),
                Style::default().fg(Color::Yellow),
            ),
        ]);
        f.render_widget(Paragraph::new(status_line), chunks[0]);

        let desc_text = if found == 0 {
            format!(
                "The Soulseek swarm did not return any lossless seeds matching your query within the initial search window. Would you like to expand the target to {} seeds and deepen the search, or abort?",
                next_target
            )
        } else {
            format!(
                "The Soulseek swarm returned {} seed(s), which is fewer than your target of {} seeds. You may proceed to expand the swarm search to {} seeds, use the discovered seeds, or abort.",
                found, target, next_target
            )
        };
        let desc_p = Paragraph::new(desc_text)
            .style(Style::default().fg(theme.text_dim))
            .wrap(ratatui::widgets::Wrap { trim: true });
        f.render_widget(desc_p, chunks[1]);

        let duration_line = if self.seed_expansion.editing_time {
            Line::from(vec![
                Span::styled(
                    "SEARCH DURATION: [ ",
                    Style::default()
                        .fg(Color::Yellow)
                        .add_modifier(Modifier::BOLD),
                ),
                Span::styled(
                    format!("{}_", self.seed_expansion.time_input),
                    Style::default()
                        .fg(Color::White)
                        .add_modifier(Modifier::BOLD),
                ),
                Span::styled(
                    " ] seconds",
                    Style::default()
                        .fg(Color::Yellow)
                        .add_modifier(Modifier::BOLD),
                ),
                Span::raw("    "),
                Span::styled(
                    "[Type digits | Enter/T: Commit | Esc: Cancel]",
                    Style::default().fg(theme.text_dim),
                ),
            ])
        } else {
            Line::from(vec![
                Span::styled(
                    "SEARCH DURATION: ",
                    Style::default().fg(theme.text).add_modifier(Modifier::BOLD),
                ),
                Span::styled(
                    format!("< {}s >", duration),
                    Style::default()
                        .fg(Color::Cyan)
                        .add_modifier(Modifier::BOLD),
                ),
                Span::raw("    "),
                Span::styled(
                    "[Left/Right or Up/Down: -/+5s | T: Type Exact Seconds]",
                    Style::default().fg(theme.text_dim),
                ),
            ])
        };
        f.render_widget(Paragraph::new(duration_line), chunks[2]);

        let lbl_expand = format!("[P] Expand (+10, {}s)", duration);
        let lbl_use = format!("[U] Use Found ({})", found);
        let lbl_cancel = "[Esc] Abort";
        let gap = "   ";
        let gap_w = gap.chars().count() as u16;
        let mut actions = vec![Span::styled(
            lbl_expand.clone(),
            Style::default()
                .fg(Color::Green)
                .add_modifier(Modifier::BOLD),
        )];
        let total_w: u16 = if found > 0 {
            lbl_expand.chars().count() as u16
                + gap_w
                + lbl_use.chars().count() as u16
                + gap_w
                + lbl_cancel.chars().count() as u16
        } else {
            lbl_expand.chars().count() as u16 + gap_w + lbl_cancel.chars().count() as u16
        };
        let mut ax = chunks[3].x + chunks[3].width.saturating_sub(total_w) / 2;
        let act_y = chunks[3].y;
        let max_ax = chunks[3].x.saturating_add(chunks[3].width);

        let exp_w = (lbl_expand.chars().count() as u16).min(max_ax.saturating_sub(ax));
        self.hitboxes.seed_btn_expand = Rect::new(ax, act_y, exp_w, 1);
        ax = ax.saturating_add(exp_w + gap_w);

        if found > 0 {
            actions.push(Span::raw(gap));
            actions.push(Span::styled(
                lbl_use.clone(),
                Style::default()
                    .fg(Color::Cyan)
                    .add_modifier(Modifier::BOLD),
            ));
            let use_w = (lbl_use.chars().count() as u16).min(max_ax.saturating_sub(ax));
            self.hitboxes.seed_btn_use = Rect::new(ax, act_y, use_w, 1);
            ax = ax.saturating_add(use_w + gap_w);
        } else {
            self.hitboxes.seed_btn_use = Rect::default();
        }

        actions.push(Span::raw(gap));
        actions.push(Span::styled(
            lbl_cancel,
            Style::default().fg(Color::Red).add_modifier(Modifier::BOLD),
        ));
        let can_w = (lbl_cancel.chars().count() as u16).min(max_ax.saturating_sub(ax));
        self.hitboxes.seed_btn_cancel = Rect::new(ax, act_y, can_w, 1);

        let actions_p = Paragraph::new(Line::from(actions)).alignment(Alignment::Center);
        f.render_widget(actions_p, chunks[3]);
    }

    pub(super) fn render_advanced_search_modal(
        &mut self,
        f: &mut ratatui::Frame,
        area: Rect,
        theme: &ThemePalette,
    ) {
        if !self.adv_search.is_open {
            return;
        }

        let popup_width = 90.min(area.width.saturating_sub(4)).max(54.min(area.width));
        let popup_height = 22
            .min(area.height.saturating_sub(2))
            .max(16.min(area.height));
        let x = area.x + (area.width.saturating_sub(popup_width)) / 2;
        let y = area.y + (area.height.saturating_sub(popup_height)) / 2;
        let popup_area = Rect::new(x, y, popup_width, popup_height);
        self.hitboxes.search_modal_rect = popup_area;

        f.render_widget(Clear, popup_area);

        let keybinds_label = " [ Keybinds ] ";
        let border_block = Block::default()
            .title(Span::styled(
                " Search & Download ",
                Style::default()
                    .fg(theme.accent)
                    .add_modifier(Modifier::BOLD),
            ))
            .title_top(
                Line::from(Span::styled(
                    keybinds_label,
                    Style::default()
                        .fg(theme.secondary)
                        .add_modifier(Modifier::BOLD),
                ))
                .right_aligned(),
            )
            .borders(Borders::ALL)
            .border_type(BorderType::Rounded)
            .border_style(Style::default().fg(theme.accent));
        f.render_widget(border_block, popup_area);

        let kb_w = keybinds_label.chars().count() as u16;
        if popup_area.width > kb_w + 2 {
            self.hitboxes.search_keybinds_btn = Rect::new(
                popup_area.x + popup_area.width - kb_w - 1,
                popup_area.y,
                kb_w,
                1,
            );
        }

        let inner_area = popup_area.inner(ratatui::layout::Margin {
            vertical: 1,
            horizontal: 2,
        });
        let chunks = Layout::default()
            .direction(Direction::Vertical)
            .constraints([
                Constraint::Length(3), // 0: Link or Quick Search
                Constraint::Length(1), // Hint label
                Constraint::Length(3), // 1..3: Artist | Song | Album
                Constraint::Length(4), // 4: Source Mode
                Constraint::Length(3), // 5: Output Format & Save Lyrics
                Constraint::Length(1), // Spacer
                Constraint::Length(1), // Action buttons
            ])
            .split(inner_area);

        let f0 = self.adv_search.focused_field == 0;
        let f1 = self.adv_search.focused_field == 1;
        let f2 = self.adv_search.focused_field == 2;
        let f3 = self.adv_search.focused_field == 3;
        let f4 = self.adv_search.focused_field == 4;
        let f5 = self.adv_search.focused_field == 5;

        // 0. Link or Quick Search
        self.hitboxes.search_field_link = chunks[0];
        let link_display = if self.input_text.is_empty() && !f0 {
            "Paste a YouTube, Spotify, or SoundCloud link — or type a song name".to_string()
        } else {
            format!("> {}{}", self.input_text, if f0 { "_" } else { "" })
        };
        let link_p = Paragraph::new(link_display)
            .style(if f0 {
                Style::default()
                    .fg(theme.accent)
                    .add_modifier(Modifier::BOLD)
            } else if self.input_text.is_empty() {
                Style::default().fg(theme.text_dim)
            } else {
                Style::default().fg(theme.text)
            })
            .block(
                Block::default()
                    .title(" Link or Quick Search ")
                    .borders(Borders::ALL)
                    .border_type(BorderType::Rounded)
                    .border_style(Style::default().fg(if f0 {
                        theme.accent
                    } else {
                        theme.primary
                    })),
            );
        f.render_widget(link_p, chunks[0]);

        f.render_widget(
            Paragraph::new(Line::from(Span::styled(
                " Or search by details (optional — best for exact lossless matches):",
                Style::default().fg(theme.text_dim),
            ))),
            chunks[1],
        );

        // 1-3. Artist | Song | Album side-by-side
        let detail_cols = Layout::default()
            .direction(Direction::Horizontal)
            .constraints([
                Constraint::Percentage(34),
                Constraint::Percentage(33),
                Constraint::Percentage(33),
            ])
            .split(chunks[2]);

        self.hitboxes.search_field_artist = detail_cols[0];
        self.hitboxes.search_field_track = detail_cols[1];
        self.hitboxes.search_field_album = detail_cols[2];

        let artist_p = Paragraph::new(format!(
            "> {}{}",
            self.adv_search.artist,
            if f1 { "_" } else { "" }
        ))
        .style(if f1 {
            Style::default()
                .fg(theme.accent)
                .add_modifier(Modifier::BOLD)
        } else {
            Style::default().fg(theme.text)
        })
        .block(
            Block::default()
                .title(" Artist ")
                .borders(Borders::ALL)
                .border_type(BorderType::Rounded)
                .border_style(Style::default().fg(if f1 { theme.accent } else { theme.primary })),
        );
        f.render_widget(artist_p, detail_cols[0]);

        let track_p = Paragraph::new(format!(
            "> {}{}",
            self.adv_search.track,
            if f2 { "_" } else { "" }
        ))
        .style(if f2 {
            Style::default()
                .fg(theme.accent)
                .add_modifier(Modifier::BOLD)
        } else {
            Style::default().fg(theme.text)
        })
        .block(
            Block::default()
                .title(" Song ")
                .borders(Borders::ALL)
                .border_type(BorderType::Rounded)
                .border_style(Style::default().fg(if f2 { theme.accent } else { theme.primary })),
        );
        f.render_widget(track_p, detail_cols[1]);

        let album_p = Paragraph::new(format!(
            "> {}{}",
            self.adv_search.album,
            if f3 { "_" } else { "" }
        ))
        .style(if f3 {
            Style::default()
                .fg(theme.accent)
                .add_modifier(Modifier::BOLD)
        } else {
            Style::default().fg(theme.text)
        })
        .block(
            Block::default()
                .title(" Album ")
                .borders(Borders::ALL)
                .border_type(BorderType::Rounded)
                .border_style(Style::default().fg(if f3 { theme.accent } else { theme.primary })),
        );
        f.render_widget(album_p, detail_cols[2]);

        // 4. Source Mode (clickable radios)
        let engine_block = Block::default()
            .title(" Source Mode ")
            .borders(Borders::ALL)
            .border_type(BorderType::Rounded)
            .border_style(Style::default().fg(if f4 { theme.accent } else { theme.primary }));
        let engine_inner = engine_block.inner(chunks[3]);
        f.render_widget(engine_block, chunks[3]);

        let engine = self.adv_search.target_engine;
        let lbl_lossless = if engine == AcquisitionPolicy::LosslessOnly {
            "(●) Lossless Only"
        } else {
            "( ) Lossless Only"
        };
        let lbl_fallback = if engine == AcquisitionPolicy::Fallback {
            "(●) Best Available (Auto)"
        } else {
            "( ) Best Available (Auto)"
        };
        let lbl_mp3 = if engine == AcquisitionPolicy::StandardMp3 {
            "(●) Web Audio / MP3"
        } else {
            "( ) Web Audio / MP3"
        };

        let mut mx = engine_inner.x + 1;
        let w1 = lbl_lossless.chars().count() as u16;
        self.hitboxes.search_mode_lossless = Rect::new(mx, engine_inner.y, w1, 1);
        mx = mx.saturating_add(w1 + 4);

        let w2 = lbl_fallback.chars().count() as u16;
        self.hitboxes.search_mode_fallback = Rect::new(mx, engine_inner.y, w2, 1);
        mx = mx.saturating_add(w2 + 4);

        let w3 = lbl_mp3.chars().count() as u16;
        self.hitboxes.search_mode_mp3 = Rect::new(mx, engine_inner.y, w3, 1);

        let engine_lines = vec![
            Line::from(vec![
                Span::raw(" "),
                Span::styled(
                    lbl_lossless,
                    if engine == AcquisitionPolicy::LosslessOnly {
                        Style::default()
                            .fg(theme.secondary)
                            .add_modifier(Modifier::BOLD)
                    } else {
                        Style::default().fg(theme.text_dim)
                    },
                ),
                Span::raw("    "),
                Span::styled(
                    lbl_fallback,
                    if engine == AcquisitionPolicy::Fallback {
                        Style::default()
                            .fg(theme.success)
                            .add_modifier(Modifier::BOLD)
                    } else {
                        Style::default().fg(theme.text_dim)
                    },
                ),
                Span::raw("    "),
                Span::styled(
                    lbl_mp3,
                    if engine == AcquisitionPolicy::StandardMp3 {
                        Style::default()
                            .fg(theme.accent)
                            .add_modifier(Modifier::BOLD)
                    } else {
                        Style::default().fg(theme.text_dim)
                    },
                ),
            ]),
            Line::from(vec![
                Span::raw(" "),
                Span::styled(engine.description(), Style::default().fg(theme.text_dim)),
            ]),
        ];
        f.render_widget(Paragraph::new(engine_lines), engine_inner);

        // 5. Output Format & Save Lyrics (all conversion controls in one clean row!)
        let fmt_block = Block::default()
            .title(" Output Format & Options ")
            .borders(Borders::ALL)
            .border_type(BorderType::Rounded)
            .border_style(Style::default().fg(if f5 { theme.accent } else { theme.primary }));
        let fmt_inner = fmt_block.inner(chunks[4]);
        f.render_widget(fmt_block, chunks[4]);

        let fmt_prefix = " Format: ";
        let prev_btn = "[ ◄ ]";
        let fmt_name = format!(" {} ", self.selected_quality.label());
        let next_btn = "[ ► ]";
        let lyr_prefix = "      Save Lyrics: ";
        let lyr_btn = if self.download_lyrics {
            "[ ● ON ]"
        } else {
            "[ ○ OFF ]"
        };

        let mut ox = fmt_inner.x + fmt_prefix.chars().count() as u16;
        let prev_w = prev_btn.chars().count() as u16;
        self.hitboxes.search_format_prev = Rect::new(ox, fmt_inner.y, prev_w, 1);
        ox = ox.saturating_add(prev_w + fmt_name.chars().count() as u16);

        let next_w = next_btn.chars().count() as u16;
        self.hitboxes.search_format_next = Rect::new(ox, fmt_inner.y, next_w, 1);
        ox = ox.saturating_add(next_w + lyr_prefix.chars().count() as u16);

        let lyr_w = lyr_btn.chars().count() as u16;
        self.hitboxes.search_lyrics_toggle = Rect::new(ox, fmt_inner.y, lyr_w, 1);

        let fmt_line = Line::from(vec![
            Span::styled(fmt_prefix, Style::default().fg(theme.text_dim)),
            Span::styled(
                prev_btn,
                Style::default()
                    .fg(theme.secondary)
                    .add_modifier(Modifier::BOLD),
            ),
            Span::styled(
                fmt_name,
                Style::default()
                    .fg(if f5 { theme.accent } else { theme.text })
                    .add_modifier(Modifier::BOLD),
            ),
            Span::styled(
                next_btn,
                Style::default()
                    .fg(theme.secondary)
                    .add_modifier(Modifier::BOLD),
            ),
            Span::styled(lyr_prefix, Style::default().fg(theme.text_dim)),
            Span::styled(
                lyr_btn,
                Style::default()
                    .fg(if self.download_lyrics {
                        theme.success
                    } else {
                        theme.text_dim
                    })
                    .add_modifier(Modifier::BOLD),
            ),
        ]);
        f.render_widget(Paragraph::new(fmt_line), fmt_inner);

        // 6. Clean Centered Action Buttons
        let submit_lbl = " [ Search & Download (Enter) ] ";
        let cancel_lbl = " [ Cancel (Esc) ] ";
        let total_btn_w = submit_lbl.chars().count() + 4 + cancel_lbl.chars().count();
        let btn_start_x = chunks[6].x + chunks[6].width.saturating_sub(total_btn_w as u16) / 2;

        let sub_w = submit_lbl.chars().count() as u16;
        let can_w = cancel_lbl.chars().count() as u16;
        self.hitboxes.search_submit_btn = Rect::new(btn_start_x, chunks[6].y, sub_w, 1);
        self.hitboxes.search_cancel_btn = Rect::new(btn_start_x + sub_w + 4, chunks[6].y, can_w, 1);

        let btn_line = Line::from(vec![
            Span::styled(
                submit_lbl,
                Style::default()
                    .fg(theme.success)
                    .add_modifier(Modifier::BOLD),
            ),
            Span::raw("    "),
            Span::styled(
                cancel_lbl,
                Style::default()
                    .fg(theme.error)
                    .add_modifier(Modifier::BOLD),
            ),
        ]);
        f.render_widget(
            Paragraph::new(btn_line).alignment(Alignment::Center),
            chunks[6],
        );
    }
}
