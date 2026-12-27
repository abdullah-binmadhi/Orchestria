use super::{
    pad_display_str, truncate_display_str, unicode_display_width, LoopMode, NowPlayingVizMode,
    StreamItemStatus, StreamingHubHitboxes, StreamingHubState,
};
use crate::harvest::library_sync::{PlatformColorMode, TrackSortMode};
use crate::harvest::playlist_parser::StreamingService;
use crate::ui::theme::ThemePalette;
use ratatui::layout::{Alignment, Constraint, Direction, Layout, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, BorderType, Borders, List, ListItem, Paragraph};

impl StreamingHubState {
    pub fn render(&mut self, f: &mut ratatui::Frame, area: Rect, theme: &ThemePalette) {
        let v_chunks = Layout::default()
            .direction(Direction::Vertical)
            .constraints([
                Constraint::Length(4), // Search Bar & Platform Status
                Constraint::Min(10), // Split Queue / Player (full height — no bottom keybind wall!)
            ])
            .split(area);

        // 1. Search Bar
        self.render_search_bar(f, v_chunks[0], theme);

        // 2. Main area: Split horizontally (Queue Left, Now Playing Right)
        let mid_chunks = Layout::default()
            .direction(Direction::Horizontal)
            .constraints([Constraint::Percentage(58), Constraint::Percentage(42)])
            .split(v_chunks[1]);

        self.render_queue_panel(f, mid_chunks[0], theme);
        self.render_now_playing_panel(f, mid_chunks[1], theme);

        // 3. Account Linking / Import Playlist Modal (Overlay)
        self.account_modal.render(f, area, theme);

        // 3b. Dedicated Saved Playlists Library Modal (Overlay)
        self.saved_playlists_modal.render(f, area, theme);

        // 4. Interactive Queue Sort Modal (Overlay)
        if self.sort_modal_open {
            self.render_sort_modal(f, area, theme);
        }

        // 5. Playback Source & Alternative Matches Modal (Overlay)
        if self.match_picker_open {
            self.render_match_picker_modal(f, area, theme);
        }
    }

    fn render_search_bar(&mut self, f: &mut ratatui::Frame, area: Rect, theme: &ThemePalette) {
        self.hitboxes = StreamingHubHitboxes::default();
        self.hitboxes.search_bar = area;

        let mode_lbl = format!(
            "[ Paste: {} ▾ ]",
            self.account_modal.playlist_paste_mode.short_label()
        );
        let import_lbl = "[ + Import Playlist ]";
        let saved_count = self.account_modal.saved_playlists_count();
        let saved_lbl = format!("[ Saved ({}) ]", saved_count);

        let right_title = Line::from(vec![
            Span::raw(" "),
            Span::styled(
                mode_lbl.clone(),
                Style::default()
                    .fg(theme.secondary)
                    .add_modifier(Modifier::BOLD),
            ),
            Span::raw("  "),
            Span::styled(
                import_lbl,
                Style::default()
                    .fg(theme.success)
                    .add_modifier(Modifier::BOLD),
            ),
            Span::raw("  "),
            Span::styled(
                saved_lbl.clone(),
                Style::default()
                    .fg(theme.accent)
                    .add_modifier(Modifier::BOLD),
            ),
            Span::raw(" "),
        ])
        .right_aligned();

        // Compute exact top-border hitboxes for the 3 right-aligned Stream playlist buttons
        let saved_w = saved_lbl.chars().count() as u16;
        let import_w = import_lbl.chars().count() as u16;
        let mode_w = mode_lbl.chars().count() as u16;
        let right_edge = area.x.saturating_add(area.width).saturating_sub(2);
        let min_left = area.x.saturating_add(16);
        if right_edge > min_left.saturating_add(saved_w) {
            let saved_x = right_edge.saturating_sub(saved_w);
            self.hitboxes.btn_saved_playlists = Rect::new(saved_x, area.y, saved_w, 1);
            if saved_x > min_left.saturating_add(2 + import_w) {
                let import_x = saved_x.saturating_sub(2 + import_w);
                self.hitboxes.btn_import_playlist = Rect::new(import_x, area.y, import_w, 1);
                if import_x > min_left.saturating_add(2 + mode_w) {
                    let mode_x = import_x.saturating_sub(2 + mode_w);
                    self.hitboxes.btn_paste_mode = Rect::new(mode_x, area.y, mode_w, 1);
                }
            }
        }

        let block = Block::default()
            .title(Span::styled(
                " Search & Stream ",
                Style::default()
                    .fg(theme.primary)
                    .add_modifier(Modifier::BOLD),
            ))
            .title_top(right_title)
            .borders(Borders::ALL)
            .border_type(ratatui::widgets::BorderType::Rounded)
            .border_style(Style::default().fg(theme.primary));
        let inner = block.inner(area);
        f.render_widget(block, area);

        let input_text = if self.is_editing_search {
            format!("{}_", self.search_input)
        } else if self.search_input.is_empty() {
            "Click here or press [S] to search a song or paste any playlist URL...".to_string()
        } else {
            self.search_input.clone()
        };

        let style = if self.is_editing_search {
            Style::default()
                .fg(Color::Yellow)
                .add_modifier(Modifier::BOLD)
        } else {
            Style::default().fg(theme.text)
        };

        let lines = vec![
            Line::from(vec![
                Span::styled(" [S] Search or Paste Link: ", Style::default().fg(theme.accent).add_modifier(Modifier::BOLD)),
                Span::styled(input_text, style),
            ]),
            Line::from(vec![
                Span::styled(
                    " Playlist origin: Spotify/Apple/YT · Audio via yt-dlp helper · Local cache <=500 MB",
                    Style::default().fg(theme.text_dim),
                ),
            ]),
        ];

        let p = Paragraph::new(lines);
        f.render_widget(p, inner);
    }

    fn render_queue_panel(&mut self, f: &mut ratatui::Frame, area: Rect, theme: &ThemePalette) {
        self.queue_row_rects.clear();
        let left_title = format!(" Play Queue ({} tracks) ", self.queue.len());
        let short_sort = match self.sort_mode {
            TrackSortMode::PlatformDividers => "Partitioned",
            TrackSortMode::LatestAdded => "Latest",
            TrackSortMode::OldestAdded => "Oldest",
            TrackSortMode::TitleAZ => "Title A-Z",
            TrackSortMode::TitleZA => "Title Z-A",
            TrackSortMode::ArtistAZ => "Artist A-Z",
            TrackSortMode::ArtistZA => "Artist Z-A",
            TrackSortMode::DurationShortest => "Shortest",
            TrackSortMode::DurationLongest => "Longest",
        };
        let sort_btn_text = format!("[ Sort: {} ▾ ]", short_sort);
        let sort_btn_style =
            if self.sort_modal_open || self.sort_mode == TrackSortMode::PlatformDividers {
                Style::default()
                    .fg(theme.accent)
                    .add_modifier(Modifier::BOLD)
            } else {
                Style::default()
                    .fg(theme.primary)
                    .add_modifier(Modifier::BOLD)
            };
        let right_title = Line::from(vec![
            Span::raw(" "),
            Span::styled(sort_btn_text.clone(), sort_btn_style),
            Span::raw(" "),
        ])
        .right_aligned();

        // Compute exact hitbox for the clickable top-border [ Sort: ... ▾ ] button
        let btn_w = sort_btn_text.chars().count() as u16;
        let right_edge = area.x.saturating_add(area.width).saturating_sub(2);
        let min_left = area
            .x
            .saturating_add((left_title.chars().count() as u16).min(24) + 1);
        if right_edge > min_left.saturating_add(btn_w) {
            let btn_x = right_edge.saturating_sub(btn_w);
            self.hitboxes.btn_queue_sort = Rect::new(btn_x, area.y, btn_w, 1);
        } else {
            self.hitboxes.btn_queue_sort = Rect::default();
        }

        let block = Block::default()
            .title(Span::styled(
                left_title,
                Style::default()
                    .fg(theme.secondary)
                    .add_modifier(Modifier::BOLD),
            ))
            .title(right_title)
            .borders(Borders::ALL)
            .border_type(BorderType::Rounded)
            .border_style(Style::default().fg(theme.secondary));
        let inner = block.inner(area);
        f.render_widget(block, area);
        self.queue_list_area = inner;

        if self.queue.is_empty() {
            let empty_p = Paragraph::new(
                "Queue is empty. Press [S] to search any song or paste a playlist link.",
            )
            .alignment(Alignment::Center)
            .style(Style::default().fg(theme.text_dim));
            f.render_widget(empty_p, inner);
            return;
        }

        let total_w = inner.width as usize;
        let idx_w = if self.queue.len() >= 1000 {
            6
        } else if self.queue.len() >= 100 {
            5
        } else {
            4
        };
        let overhead = 2 + idx_w + 9 + 6; // Cursor(2) + Index(idx_w) + 3 * " | "(9) + Duration(6)
        let status_w = 12.min(total_w.saturating_sub(overhead));
        let content_w = total_w.saturating_sub(overhead + status_w);
        let title_w = (content_w * 58 / 100).min(content_w);
        let artist_w = content_w.saturating_sub(title_w);

        let is_divider_mode = self.sort_mode == TrackSortMode::PlatformDividers;

        let mut section_counts = std::collections::HashMap::new();
        if is_divider_mode {
            for item in &self.queue {
                *section_counts
                    .entry((item.service, item.library_name.as_str()))
                    .or_insert(0usize) += 1;
            }
        }

        let items: Vec<ListItem> = self
            .queue
            .iter()
            .enumerate()
            .map(|(idx, item)| {
                let is_selected = idx == self.selected_idx;
                let is_current = self.currently_playing_idx == Some(idx);
                let cursor = if is_selected { "> " } else { "  " };

                let dur_str = item
                    .duration_secs
                    .map(|d| format!("{:02}:{:02}", (d / 60).min(99), d % 60))
                    .unwrap_or_else(|| "--:--".to_string());
                let dur_field = format!("{} ", dur_str);

                let raw_status = match &item.status {
                    StreamItemStatus::Playing => "[PLAYING ♫]".to_string(),
                    StreamItemStatus::Paused => "[PAUSED]".to_string(),
                    StreamItemStatus::Resolving => "[RESOLVING]".to_string(),
                    StreamItemStatus::Failed(_) => "[FAILED]".to_string(),
                    _ => item.status.label(),
                };
                let disp_status = pad_display_str(&raw_status, status_w);
                let status_style = match &item.status {
                    StreamItemStatus::Playing => Style::default()
                        .fg(theme.success)
                        .add_modifier(Modifier::BOLD),
                    StreamItemStatus::Paused => Style::default().fg(Color::Yellow),
                    StreamItemStatus::Resolving => Style::default()
                        .fg(Color::Cyan)
                        .add_modifier(Modifier::BOLD),
                    StreamItemStatus::Failed(_) => Style::default().fg(Color::LightRed),
                    _ => Style::default().fg(theme.text_dim),
                };
                let status_span = Span::styled(disp_status, status_style);

                let platform_color = match item.service {
                    StreamingService::Spotify => Color::Rgb(30, 215, 96), // Spotify Green
                    StreamingService::AppleMusic => Color::Rgb(255, 80, 120), // Apple Music Rose / Coral
                    StreamingService::YouTubeMusic => Color::Rgb(255, 60, 60), // YouTube Red
                    StreamingService::LocalM3u | StreamingService::Unknown => Color::Cyan, // Local / General Cyan
                };

                let disp_idx = format!("#{:>width$} ", idx + 1, width = idx_w.saturating_sub(2));

                let (idx_style, title_style, artist_style) = match self.platform_color_mode {
                    PlatformColorMode::None => {
                        let t_style = if is_current {
                            Style::default()
                                .fg(theme.success)
                                .add_modifier(Modifier::BOLD)
                        } else if is_selected {
                            Style::default()
                                .fg(Color::White)
                                .add_modifier(Modifier::BOLD)
                        } else {
                            Style::default().fg(theme.text)
                        };
                        let a_style = Style::default().fg(theme.text_dim);
                        let i_style = Style::default().fg(theme.text_dim);
                        (i_style, t_style, a_style)
                    }
                    PlatformColorMode::Accent => {
                        let t_style = if is_current {
                            Style::default()
                                .fg(theme.success)
                                .add_modifier(Modifier::BOLD)
                        } else if is_selected {
                            Style::default()
                                .fg(Color::White)
                                .add_modifier(Modifier::BOLD)
                        } else {
                            Style::default().fg(theme.text)
                        };
                        let a_style = Style::default().fg(theme.text_dim);
                        let i_style = if is_selected {
                            Style::default()
                                .fg(platform_color)
                                .add_modifier(Modifier::BOLD)
                        } else {
                            Style::default()
                                .fg(platform_color)
                                .add_modifier(Modifier::BOLD)
                        };
                        (i_style, t_style, a_style)
                    }
                    PlatformColorMode::Full => {
                        let t_style = if is_current {
                            Style::default()
                                .fg(theme.success)
                                .add_modifier(Modifier::BOLD)
                        } else if is_selected {
                            Style::default()
                                .fg(Color::White)
                                .add_modifier(Modifier::BOLD)
                        } else {
                            Style::default()
                                .fg(platform_color)
                                .add_modifier(Modifier::BOLD)
                        };
                        let a_style = if is_selected {
                            Style::default().fg(Color::White)
                        } else {
                            Style::default().fg(platform_color)
                        };
                        let i_style = Style::default().fg(platform_color);
                        (i_style, t_style, a_style)
                    }
                };

                let disp_title = pad_display_str(&item.title, title_w);
                let disp_artist = pad_display_str(&item.artist, artist_w);

                let line = Line::from(vec![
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
                    Span::styled(disp_idx, idx_style),
                    Span::styled(disp_title, title_style),
                    Span::styled(" | ", Style::default().fg(theme.border)),
                    Span::styled(disp_artist, artist_style),
                    Span::styled(" | ", Style::default().fg(theme.border)),
                    Span::styled(dur_field, Style::default().fg(theme.accent)),
                    Span::styled(" | ", Style::default().fg(theme.border)),
                    status_span,
                ]);

                let bg_style = if is_selected {
                    Style::default()
                        .fg(theme.accent)
                        .add_modifier(Modifier::BOLD)
                } else {
                    Style::default()
                };

                let is_section_start = is_divider_mode
                    && (idx == 0
                        || item.service != self.queue[idx - 1].service
                        || item.library_name != self.queue[idx - 1].library_name);

                if is_section_start {
                    let section_count = section_counts
                        .get(&(item.service, item.library_name.as_str()))
                        .copied()
                        .unwrap_or(1);

                    let (platform_tag, platform_color) = match item.service {
                        StreamingService::Spotify => ("[SPOTIFY]", Color::Green),
                        StreamingService::AppleMusic => ("[APPLE MUSIC]", Color::Rgb(255, 80, 100)),
                        StreamingService::YouTubeMusic => ("[YOUTUBE MUSIC]", Color::LightRed),
                        _ => ("[LIBRARY]", Color::Cyan),
                    };

                    let lib_label = if item.library_name.trim().is_empty() {
                        "Collection".to_string()
                    } else {
                        item.library_name.trim().to_string()
                    };

                    let header_prefix = format!(
                        "─── {} {} ({} tracks) ",
                        platform_tag, lib_label, section_count
                    );
                    let prefix_len = unicode_display_width(&header_prefix);
                    let divider_text = if prefix_len >= total_w {
                        truncate_display_str(&header_prefix, total_w)
                    } else {
                        let fill_len = total_w - prefix_len;
                        format!("{}{}", header_prefix, "─".repeat(fill_len))
                    };

                    let divider_line = Line::from(Span::styled(
                        divider_text,
                        Style::default()
                            .fg(platform_color)
                            .add_modifier(Modifier::BOLD),
                    ));

                    ListItem::new(vec![divider_line, line]).style(bg_style)
                } else {
                    ListItem::new(line).style(bg_style)
                }
            })
            .collect();

        let list_widget =
            List::new(items).highlight_style(Style::default().add_modifier(Modifier::BOLD));
        f.render_stateful_widget(list_widget, inner, &mut self.queue_list_state);

        // Record exact visible row rectangles (accounting for 2-row Platform Divider items)
        self.queue_row_rects.clear();
        let offset = self.queue_list_state.offset();
        let mut cur_y = inner.y;
        let max_y = inner.y.saturating_add(inner.height);
        for (idx, item) in self.queue.iter().enumerate().skip(offset) {
            if cur_y >= max_y {
                break;
            }
            let is_section_start = is_divider_mode
                && (idx == 0
                    || item.service != self.queue[idx - 1].service
                    || item.library_name != self.queue[idx - 1].library_name);
            let h: u16 = if is_section_start { 2 } else { 1 };
            let clipped = h.min(max_y.saturating_sub(cur_y));
            self.queue_row_rects
                .push((Rect::new(inner.x, cur_y, inner.width, clipped), idx));
            cur_y = cur_y.saturating_add(h);
        }
    }

    fn render_stream_visualizer(
        &self,
        f: &mut ratatui::Frame,
        area: Rect,
        theme: &ThemePalette,
        is_playing: bool,
    ) {
        if area.width < 4 || area.height < 2 {
            return;
        }
        let cols = area.width as usize;
        let rows = area.height as usize;

        // Normalize 32-band dB spectrum (-60..0 dB) into 0.0..1.0 energy values.
        let mut energy = [0.0f32; 32];
        let mut peak_energy = 0.0f32;
        for (i, &db) in self.live_spectrum.iter().enumerate() {
            let norm = ((db + 58.0) / 54.0).clamp(0.0, 1.0);
            energy[i] = norm;
            if norm > peak_energy {
                peak_energy = norm;
            }
        }
        let active_signal = peak_energy > 0.04;
        let phase = self.viz_phase_rad;

        let sample_energy = |t: f32| -> f32 {
            if active_signal {
                let pos = (t.clamp(0.0, 1.0) * 31.0).clamp(0.0, 31.0);
                let idx = pos.floor() as usize;
                let frac = pos - idx as f32;
                let a = energy[idx];
                let b = energy[(idx + 1).min(31)];
                (a + (b - a) * frac).clamp(0.05, 1.0)
            } else if is_playing {
                // Gentle animated wave while track buffers or passes quiet intro
                let w1 = (t * std::f32::consts::TAU * 2.0 + phase).sin() * 0.5 + 0.5;
                let w2 = (t * std::f32::consts::TAU * 3.5 - phase * 0.7).cos() * 0.5 + 0.5;
                0.14 + 0.24 * (w1 * 0.65 + w2 * 0.35)
            } else {
                // Calm standby ripple so the visualizer looks alive even before pressing play
                let w = (t * std::f32::consts::TAU * 1.5 + phase).sin() * 0.5 + 0.5;
                0.10 + 0.12 * w
            }
        };

        let row_color = |r: usize| -> Color {
            if !active_signal && !is_playing {
                return theme.text_dim;
            }
            let ratio = if rows <= 1 {
                0.5
            } else {
                1.0 - (r as f32 / (rows - 1) as f32)
            };
            if ratio >= 0.72 {
                theme.primary
            } else if ratio >= 0.38 {
                theme.accent
            } else {
                theme.secondary
            }
        };

        let mut lines: Vec<Line> = Vec::with_capacity(rows);

        match self.viz_mode {
            NowPlayingVizMode::Wave => {
                // 2x4 Braille filled wave (2 horizontal sub-columns x 4 vertical dots per cell)
                let dot_bits: [[u8; 4]; 2] = [
                    [0x01, 0x02, 0x04, 0x40], // left column top -> bottom
                    [0x08, 0x10, 0x20, 0x80], // right column top -> bottom
                ];
                let sub_w = cols * 2;
                let sub_h = rows * 4;
                let mut heights = vec![0usize; sub_w];
                for (sx, h) in heights.iter_mut().enumerate() {
                    let t = sx as f32 / sub_w.saturating_sub(1).max(1) as f32;
                    let val = sample_energy(t);
                    *h = ((val * sub_h as f32).round() as usize).clamp(1, sub_h);
                }
                for r in 0..rows {
                    let mut row_str = String::with_capacity(cols * 3);
                    for c in 0..cols {
                        let mut bits = 0u8;
                        for dx in 0..2 {
                            let h = heights[c * 2 + dx];
                            for dy in 0..4 {
                                let y_from_bottom =
                                    sub_h.saturating_sub(1).saturating_sub(r * 4 + dy);
                                if y_from_bottom < h {
                                    bits |= dot_bits[dx][dy];
                                }
                            }
                        }
                        let ch = if bits == 0 {
                            ' '
                        } else {
                            char::from_u32(0x2800 + bits as u32).unwrap_or(' ')
                        };
                        row_str.push(ch);
                    }
                    let style = if active_signal || is_playing {
                        Style::default()
                            .fg(row_color(r))
                            .add_modifier(Modifier::BOLD)
                    } else {
                        Style::default().fg(theme.text_dim)
                    };
                    lines.push(Line::from(Span::styled(row_str, style)));
                }
            }
            NowPlayingVizMode::Bars => {
                // Crisp vertical spectrum columns with 8-level Unicode block precision
                const BLOCKS: [char; 9] = [' ', '▁', '▂', '▃', '▄', '▅', '▆', '▇', '█'];
                let bar_step = if cols >= 24 { 2 } else { 1 };
                let bar_count = (cols / bar_step).max(1);
                let mut bar_levels = vec![0.0f32; bar_count];
                for (bi, lvl) in bar_levels.iter_mut().enumerate() {
                    let t = bi as f32 / bar_count.saturating_sub(1).max(1) as f32;
                    *lvl = sample_energy(t) * rows as f32;
                }
                for r in 0..rows {
                    let row_base = (rows - 1 - r) as f32;
                    let mut row_str = String::with_capacity(cols * 3);
                    for bi in 0..bar_count {
                        let fill = (bar_levels[bi] - row_base).clamp(0.0, 1.0);
                        let idx = (fill * 8.0).round() as usize;
                        row_str.push(BLOCKS[idx.min(8)]);
                        if bar_step == 2 {
                            row_str.push(' ');
                        }
                    }
                    let style = if active_signal || is_playing {
                        Style::default()
                            .fg(row_color(r))
                            .add_modifier(Modifier::BOLD)
                    } else {
                        Style::default().fg(theme.text_dim)
                    };
                    lines.push(Line::from(Span::styled(row_str, style)));
                }
            }
            NowPlayingVizMode::Mirror => {
                // Symmetrical center-outward Braille pulse
                let dot_bits: [[u8; 4]; 2] = [[0x01, 0x02, 0x04, 0x40], [0x08, 0x10, 0x20, 0x80]];
                let sub_w = cols * 2;
                let sub_h = rows * 4;
                let mid = (sub_h as f32 - 1.0) * 0.5;
                let mut half_spans = vec![0.0f32; sub_w];
                for (sx, hs) in half_spans.iter_mut().enumerate() {
                    let t = sx as f32 / sub_w.saturating_sub(1).max(1) as f32;
                    // Mirror spectrum horizontally from center outward for a hypnotic pulse
                    let mirrored_t = ((t - 0.5).abs() * 2.0).clamp(0.0, 1.0);
                    *hs = (sample_energy(mirrored_t) * (mid + 0.6)).max(0.6);
                }
                for r in 0..rows {
                    let mut row_str = String::with_capacity(cols * 3);
                    for c in 0..cols {
                        let mut bits = 0u8;
                        for dx in 0..2 {
                            let span = half_spans[c * 2 + dx];
                            for dy in 0..4 {
                                let sy = (r * 4 + dy) as f32;
                                if (sy - mid).abs() <= span {
                                    bits |= dot_bits[dx][dy];
                                }
                            }
                        }
                        let ch = if bits == 0 {
                            ' '
                        } else {
                            char::from_u32(0x2800 + bits as u32).unwrap_or(' ')
                        };
                        row_str.push(ch);
                    }
                    let dist_from_center = ((r as f32) - (rows as f32 - 1.0) * 0.5).abs()
                        / ((rows as f32) * 0.5).max(1.0);
                    let col_color = if !active_signal && !is_playing {
                        theme.text_dim
                    } else if dist_from_center >= 0.55 {
                        theme.primary
                    } else {
                        theme.accent
                    };
                    let style = if active_signal || is_playing {
                        Style::default().fg(col_color).add_modifier(Modifier::BOLD)
                    } else {
                        Style::default().fg(theme.text_dim)
                    };
                    lines.push(Line::from(Span::styled(row_str, style)));
                }
            }
        }

        f.render_widget(Paragraph::new(lines), area);
    }

    fn render_now_playing_panel(
        &mut self,
        f: &mut ratatui::Frame,
        area: Rect,
        theme: &ThemePalette,
    ) {
        let is_playing_now = self
            .currently_playing_idx
            .and_then(|idx| self.queue.get(idx))
            .map(|item| item.status == StreamItemStatus::Playing)
            .unwrap_or(false);
        self.advance_viz_clock(is_playing_now);

        let block = Block::default()
            .title(Span::styled(
                " ♫ Now Playing ",
                Style::default()
                    .fg(theme.primary)
                    .add_modifier(Modifier::BOLD),
            ))
            .borders(Borders::ALL)
            .border_type(BorderType::Rounded)
            .border_style(Style::default().fg(theme.primary));
        let inner = block.inner(area);
        f.render_widget(block, area);

        if inner.width < 12 || inner.height < 8 {
            return;
        }

        let (title, artist, service, media_label, playback_src, is_playing, is_resolving, has_track) =
            if let Some(idx) = self.currently_playing_idx {
                if let Some(item) = self.queue.get(idx) {
                    let measured = item
                        .media_info
                        .as_ref()
                        .map(|m| m.short_label())
                        .unwrap_or_else(|| "Unknown".to_string());
                    let src = self
                        .match_metadata
                        .get(&item.entry_id)
                        .map(|m| {
                            if m.from_cache {
                                "yt-dlp (cache)"
                            } else {
                                "yt-dlp"
                            }
                        })
                        .unwrap_or("pending");
                    (
                        item.title.as_str(),
                        item.artist.as_str(),
                        Some(item.service),
                        measured,
                        src,
                        item.status == StreamItemStatus::Playing,
                        item.status == StreamItemStatus::Resolving,
                        true,
                    )
                } else {
                    (
                        "Ready to Play",
                        "Pick a song or press [S] to search",
                        None,
                        "Unknown".to_string(),
                        "—",
                        false,
                        false,
                        false,
                    )
                }
            } else {
                (
                    "Ready to Play",
                    "Pick a song or press [S] to search",
                    None,
                    "Unknown".to_string(),
                    "—",
                    false,
                    false,
                    false,
                )
            };

        let compact_h = inner.height < 19;
        let ctrl_h = if compact_h { 4 } else { 6 };
        let sound_h = if inner.height >= 15 { 5 } else { 0 };
        let sections = Layout::default()
            .direction(Direction::Vertical)
            .constraints([
                Constraint::Length(3),       // 0: Track Hero
                Constraint::Min(4),          // 1: Live Visualizer Card
                Constraint::Length(ctrl_h),  // 2: Seek, Transport & Volume
                Constraint::Length(sound_h), // 3: Sound Profile Mini-Card
            ])
            .split(inner);

        let w = inner.width as usize;

        // ── 1. Track Hero ────────────────────────────────────────────────────────
        let title_disp = truncate_display_str(title, w.saturating_sub(2));
        let artist_disp = truncate_display_str(artist, w.saturating_sub(2));

        let (status_dot, status_word, status_color) = if is_resolving {
            ("◌", "Loading...", theme.accent)
        } else if is_playing {
            ("●", "Playing", theme.success)
        } else if has_track {
            ("⏸", "Paused", theme.warning)
        } else {
            ("○", "Standby", theme.text_dim)
        };

        let service_name = match service {
            Some(StreamingService::Spotify) => "Spotify",
            Some(StreamingService::AppleMusic) => "Apple Music",
            Some(StreamingService::YouTubeMusic) => "YouTube",
            Some(StreamingService::LocalM3u) => "Local",
            _ => "Stream",
        };

        let hero_sub = if has_track {
            let switch_lbl = "[A]";
            let switch_w = switch_lbl.len() as u16;
            let sx = sections[0]
                .x
                .saturating_add(sections[0].width.saturating_sub(switch_w + 1));
            self.hitboxes.btn_alt_match = Rect::new(sx, sections[0].y + 2, switch_w, 1);
            Line::from(vec![
                Span::raw(" "),
                Span::styled(
                    format!("{} {}", status_dot, status_word),
                    Style::default()
                        .fg(status_color)
                        .add_modifier(Modifier::BOLD),
                ),
                Span::styled(" · ", Style::default().fg(theme.text_dim)),
                Span::styled(
                    format!("From: {}", service_name),
                    Style::default()
                        .fg(theme.accent)
                        .add_modifier(Modifier::BOLD),
                ),
                Span::styled(" · ", Style::default().fg(theme.text_dim)),
                Span::styled(
                    truncate_display_str(
                        &format!("Via: {} · {}", playback_src, media_label),
                        w.saturating_sub(36).max(8),
                    ),
                    Style::default().fg(theme.secondary),
                ),
                Span::raw(" "),
                Span::styled(
                    switch_lbl,
                    Style::default()
                        .fg(theme.primary)
                        .add_modifier(Modifier::BOLD),
                ),
            ])
        } else {
            self.hitboxes.btn_alt_match = Rect::default();
            Line::from(vec![
                Span::raw(" "),
                Span::styled("○ Standby", Style::default().fg(theme.text_dim)),
                Span::styled("  ·  ", Style::default().fg(theme.text_dim)),
                Span::styled("Ready to Stream", Style::default().fg(theme.accent)),
            ])
        };

        let hero_lines = vec![
            Line::from(vec![
                Span::raw(" "),
                Span::styled(
                    title_disp,
                    Style::default()
                        .fg(if has_track { theme.text } else { theme.accent })
                        .add_modifier(Modifier::BOLD),
                ),
            ]),
            Line::from(vec![
                Span::raw(" "),
                Span::styled(artist_disp, Style::default().fg(theme.text_dim)),
            ]),
            hero_sub,
        ];
        f.render_widget(Paragraph::new(hero_lines), sections[0]);

        // ── 2. Clickable Live Visualizer Card ────────────────────────────────────
        let viz_area = sections[1];
        self.hitboxes.viz_area = viz_area;
        let viz_title = if viz_area.width >= 44 {
            format!(
                " Live Visualizer · {} (Click to switch) ",
                self.viz_mode.label()
            )
        } else {
            format!(" Visualizer · {} ", self.viz_mode.label())
        };
        let viz_block = Block::default()
            .title(Span::styled(
                viz_title,
                Style::default()
                    .fg(theme.accent)
                    .add_modifier(Modifier::BOLD),
            ))
            .borders(Borders::ALL)
            .border_type(BorderType::Rounded)
            .border_style(Style::default().fg(theme.border));
        let viz_inner = viz_block.inner(viz_area);
        f.render_widget(viz_block, viz_area);
        self.render_stream_visualizer(f, viz_inner, theme, is_playing);

        // ── 3. Seek Bar, Transport Controls & Volume ─────────────────────────────
        let ctrl_area = sections[2];
        let (cur_secs, total_secs) = if let Some(ref p) = self.player {
            p.position()
        } else {
            (0.0, 0.0)
        };
        let vol_pct = if let Some(ref p) = self.player {
            p.volume_pct()
        } else {
            50
        };
        let progress_pct = if total_secs > 0.0 {
            (cur_secs / total_secs).clamp(0.0, 1.0)
        } else {
            0.0
        };

        let cur_str = format!(
            "{:02}:{:02}",
            (cur_secs as u32) / 60,
            (cur_secs as u32) % 60
        );
        let total_str = format!(
            "{:02}:{:02}",
            (total_secs as u32) / 60,
            (total_secs as u32) % 60
        );

        let mut ctrl_lines: Vec<Line> = Vec::with_capacity(ctrl_h as usize);

        // Row 0: Sleek clickable seek bar (` 01:24  ━━━━━━●────────  03:45 `)
        let seek_bar_w = w.saturating_sub(17).clamp(8, 60);
        let knob_idx = ((progress_pct * seek_bar_w.saturating_sub(1) as f32).round() as usize)
            .min(seek_bar_w.saturating_sub(1));
        let filled_str = "━".repeat(knob_idx);
        let empty_str = "─".repeat(seek_bar_w.saturating_sub(knob_idx + 1));
        let seek_y = ctrl_area.y;
        let seek_x = ctrl_area.x.saturating_add(8); // " " + "00:00" + "  "
        self.hitboxes.progress_bar = Rect::new(seek_x, seek_y, seek_bar_w as u16, 1);

        ctrl_lines.push(Line::from(vec![
            Span::raw(" "),
            Span::styled(
                cur_str,
                Style::default().fg(theme.text).add_modifier(Modifier::BOLD),
            ),
            Span::raw("  "),
            Span::styled(
                filled_str,
                Style::default()
                    .fg(theme.primary)
                    .add_modifier(Modifier::BOLD),
            ),
            Span::styled(
                "●",
                Style::default()
                    .fg(theme.accent)
                    .add_modifier(Modifier::BOLD),
            ),
            Span::styled(empty_str, Style::default().fg(theme.text_dim)),
            Span::raw("  "),
            Span::styled(total_str, Style::default().fg(theme.text_dim)),
        ]));

        if !compact_h {
            ctrl_lines.push(Line::from(""));
        }

        // Transport row: centered [ ⏮ Prev ]  [ ▶ Play / ⏸ Pause ]  [ ⏭ Next ]
        let narrow_ctrl = w < 39;
        let prev_lbl = if narrow_ctrl { "[⏮]" } else { "[ ⏮ Prev ]" };
        let play_lbl = if is_playing {
            if narrow_ctrl {
                "[⏸ Pause]"
            } else {
                "[ ⏸ Pause ]"
            }
        } else if narrow_ctrl {
            "[▶ Play]"
        } else {
            "[ ▶ Play ]"
        };
        let next_lbl = if narrow_ctrl { "[⏭]" } else { "[ ⏭ Next ]" };
        let gap = if narrow_ctrl { "  " } else { "   " };

        let prev_w = unicode_display_width(prev_lbl);
        let play_w = unicode_display_width(play_lbl);
        let next_w = unicode_display_width(next_lbl);
        let gap_w = gap.len();
        let total_tr_w = prev_w + gap_w + play_w + gap_w + next_w;
        let pad_left = w.saturating_sub(total_tr_w) / 2;

        let tr_y = ctrl_area.y.saturating_add(ctrl_lines.len() as u16);
        let prev_x = ctrl_area.x.saturating_add(pad_left as u16);
        let play_x = prev_x.saturating_add((prev_w + gap_w) as u16);
        let next_x = play_x.saturating_add((play_w + gap_w) as u16);
        self.hitboxes.btn_prev = Rect::new(prev_x, tr_y, prev_w as u16, 1);
        self.hitboxes.btn_play_pause = Rect::new(play_x, tr_y, play_w as u16, 1);
        self.hitboxes.btn_next = Rect::new(next_x, tr_y, next_w as u16, 1);

        let play_color = if is_playing {
            theme.success
        } else {
            theme.accent
        };
        ctrl_lines.push(Line::from(vec![
            Span::raw(" ".repeat(pad_left)),
            Span::styled(
                prev_lbl,
                Style::default().fg(theme.text).add_modifier(Modifier::BOLD),
            ),
            Span::raw(gap),
            Span::styled(
                play_lbl,
                Style::default().fg(play_color).add_modifier(Modifier::BOLD),
            ),
            Span::raw(gap),
            Span::styled(
                next_lbl,
                Style::default().fg(theme.text).add_modifier(Modifier::BOLD),
            ),
        ]));

        // Mode pills row: centered [ Shuffle: OFF ]   [ Repeat: Off ]
        let shuf_lbl = if self.shuffle {
            "[ Shuffle: ON ]"
        } else {
            "[ Shuffle: OFF ]"
        };
        let rep_lbl = format!("[ Repeat: {} ]", self.loop_mode.short_label());
        let pill_gap = if w < 38 { "  " } else { "   " };
        let shuf_w = shuf_lbl.chars().count();
        let rep_w = rep_lbl.chars().count();
        let pills_w = shuf_w + pill_gap.len() + rep_w;
        let pill_pad = w.saturating_sub(pills_w) / 2;

        let pill_y = ctrl_area.y.saturating_add(ctrl_lines.len() as u16);
        let shuf_x = ctrl_area.x.saturating_add(pill_pad as u16);
        let rep_x = shuf_x.saturating_add((shuf_w + pill_gap.len()) as u16);
        self.hitboxes.btn_shuffle = Rect::new(shuf_x, pill_y, shuf_w as u16, 1);
        self.hitboxes.btn_loop = Rect::new(rep_x, pill_y, rep_w as u16, 1);

        let shuf_style = if self.shuffle {
            Style::default()
                .fg(theme.success)
                .add_modifier(Modifier::BOLD)
        } else {
            Style::default().fg(theme.text_dim)
        };
        let rep_style = match self.loop_mode {
            LoopMode::Off => Style::default().fg(theme.text_dim),
            LoopMode::Single => Style::default()
                .fg(theme.primary)
                .add_modifier(Modifier::BOLD),
            LoopMode::All => Style::default()
                .fg(theme.accent)
                .add_modifier(Modifier::BOLD),
        };
        ctrl_lines.push(Line::from(vec![
            Span::raw(" ".repeat(pill_pad)),
            Span::styled(shuf_lbl, shuf_style),
            Span::raw(pill_gap),
            Span::styled(rep_lbl, rep_style),
        ]));

        if !compact_h {
            ctrl_lines.push(Line::from(""));
        }

        // Volume row: ` Vol  [ - ]  ━━━━━●────  50%  [ + ] `
        let vol_y = ctrl_area.y.saturating_add(ctrl_lines.len() as u16);
        let vol_prefix = " Vol  ";
        let minus_lbl = "[ - ]";
        let plus_lbl = "[ + ]";
        let pct_lbl = format!("{:>3}%", vol_pct);
        let v_overhead =
            vol_prefix.len() + minus_lbl.len() + 2 + 2 + pct_lbl.len() + 2 + plus_lbl.len() + 1;
        let v_bar_w = w.saturating_sub(v_overhead).clamp(6, 36);
        let v_knob = (((vol_pct as f32 / 100.0) * v_bar_w.saturating_sub(1) as f32).round()
            as usize)
            .min(v_bar_w.saturating_sub(1));
        let v_filled = "━".repeat(v_knob);
        let v_empty = "─".repeat(v_bar_w.saturating_sub(v_knob + 1));

        let minus_x = ctrl_area.x.saturating_add(vol_prefix.len() as u16);
        let vbar_x = minus_x.saturating_add((minus_lbl.len() + 2) as u16);
        let plus_x = vbar_x.saturating_add((v_bar_w + 2 + pct_lbl.len() + 2) as u16);
        self.hitboxes.btn_vol_down = Rect::new(minus_x, vol_y, minus_lbl.len() as u16, 1);
        self.hitboxes.vol_bar = Rect::new(vbar_x, vol_y, v_bar_w as u16, 1);
        self.hitboxes.btn_vol_up = Rect::new(plus_x, vol_y, plus_lbl.len() as u16, 1);

        let vol_color = if vol_pct > 85 {
            theme.warning
        } else {
            theme.success
        };
        ctrl_lines.push(Line::from(vec![
            Span::styled(vol_prefix, Style::default().fg(theme.text_dim)),
            Span::styled(
                minus_lbl,
                Style::default().fg(theme.text).add_modifier(Modifier::BOLD),
            ),
            Span::raw("  "),
            Span::styled(
                v_filled,
                Style::default().fg(vol_color).add_modifier(Modifier::BOLD),
            ),
            Span::styled(
                "●",
                Style::default()
                    .fg(theme.accent)
                    .add_modifier(Modifier::BOLD),
            ),
            Span::styled(v_empty, Style::default().fg(theme.text_dim)),
            Span::raw("  "),
            Span::styled(
                pct_lbl,
                Style::default().fg(vol_color).add_modifier(Modifier::BOLD),
            ),
            Span::raw("  "),
            Span::styled(
                plus_lbl,
                Style::default().fg(theme.text).add_modifier(Modifier::BOLD),
            ),
        ]));

        f.render_widget(Paragraph::new(ctrl_lines), ctrl_area);

        // ── 4. Plain-English Sound Profile Mini-Card ─────────────────────────────
        if sound_h >= 5 {
            let sound_area = sections[3];
            let sound_block = Block::default()
                .title(Span::styled(
                    " Sound Profile ",
                    Style::default()
                        .fg(theme.accent)
                        .add_modifier(Modifier::BOLD),
                ))
                .borders(Borders::ALL)
                .border_type(BorderType::Rounded)
                .border_style(Style::default().fg(theme.border));
            let s_inner = sound_block.inner(sound_area);
            f.render_widget(sound_block, sound_area);

            if s_inner.width >= 16 && s_inner.height >= 3 {
                let sw = s_inner.width as usize;

                // Row 0: ` Style  : ◀ <Preset Name> ▶`
                let preset_raw = if self.dsp_telemetry.active_preset_name.is_empty() {
                    "Audiophile Reference"
                } else {
                    &self.dsp_telemetry.active_preset_name
                };
                let preset_clean = preset_raw.replace(" (Pure Direct)", "");
                let style_prefix = " Style  : ";
                let max_preset_w = sw.saturating_sub(style_prefix.len() + 6).max(6);
                let preset_disp = truncate_display_str(&preset_clean, max_preset_w);
                let preset_disp_w = unicode_display_width(&preset_disp);

                let prev_arrow_x = s_inner.x.saturating_add(style_prefix.len() as u16);
                let next_arrow_x = prev_arrow_x.saturating_add((2 + preset_disp_w + 1) as u16);
                self.hitboxes.btn_preset_prev = Rect::new(prev_arrow_x, s_inner.y, 2, 1);
                self.hitboxes.btn_preset_next = Rect::new(next_arrow_x, s_inner.y, 2, 1);

                // Row 1: ` Sound  : ● <Effects Summary>  [ Tune EQ ▸ ]`
                let tune_lbl = "[ Tune EQ ▸ ]";
                let tune_w = unicode_display_width(tune_lbl);
                let sound_prefix = " Sound  : ";
                let summary_raw = if self.dsp_telemetry.is_bypassed {
                    "Original Sound"
                } else if self.dsp_telemetry.active_effects_summary.is_empty() {
                    "Clean Direct"
                } else {
                    &self.dsp_telemetry.active_effects_summary
                };
                let max_sum_w = sw
                    .saturating_sub(sound_prefix.len() + 2 + tune_w + 2)
                    .max(6);
                let sum_disp = truncate_display_str(summary_raw, max_sum_w);
                let sum_disp_w = unicode_display_width(&sum_disp);
                let left_used = sound_prefix.len() + 2 + sum_disp_w;
                let tune_pad = sw.saturating_sub(left_used + tune_w + 1).max(1);
                let tune_x = s_inner.x.saturating_add((left_used + tune_pad) as u16);
                if tune_x + tune_w as u16 <= s_inner.x + s_inner.width {
                    self.hitboxes.btn_tune_eq = Rect::new(tune_x, s_inner.y + 1, tune_w as u16, 1);
                }

                // Row 2: ` Engine : ● Active  (Click to Bypass)`
                let engine_prefix = " Engine : ";
                let (eng_lbl, eng_color) = if self.dsp_telemetry.is_bypassed {
                    if sw >= 38 {
                        ("○ Bypassed  (Click to Enable)", theme.warning)
                    } else {
                        ("○ Bypassed", theme.warning)
                    }
                } else if sw >= 38 {
                    ("● Active  (Click to Bypass)", theme.success)
                } else {
                    ("● Active", theme.success)
                };
                let eng_x = s_inner.x.saturating_add(engine_prefix.len() as u16);
                let eng_w = unicode_display_width(eng_lbl) as u16;
                self.hitboxes.btn_toggle_bypass = Rect::new(
                    eng_x,
                    s_inner.y + 2,
                    eng_w.min(s_inner.width.saturating_sub(engine_prefix.len() as u16)),
                    1,
                );

                let sound_lines = vec![
                    Line::from(vec![
                        Span::styled(style_prefix, Style::default().fg(theme.text_dim)),
                        Span::styled(
                            "◀ ",
                            Style::default()
                                .fg(theme.accent)
                                .add_modifier(Modifier::BOLD),
                        ),
                        Span::styled(
                            preset_disp,
                            Style::default().fg(theme.text).add_modifier(Modifier::BOLD),
                        ),
                        Span::styled(
                            " ▶",
                            Style::default()
                                .fg(theme.accent)
                                .add_modifier(Modifier::BOLD),
                        ),
                    ]),
                    Line::from(vec![
                        Span::styled(sound_prefix, Style::default().fg(theme.text_dim)),
                        Span::styled(
                            if self.dsp_telemetry.is_bypassed {
                                "○ "
                            } else {
                                "● "
                            },
                            Style::default()
                                .fg(if self.dsp_telemetry.is_bypassed {
                                    theme.warning
                                } else {
                                    theme.success
                                })
                                .add_modifier(Modifier::BOLD),
                        ),
                        Span::styled(
                            sum_disp,
                            Style::default()
                                .fg(theme.secondary)
                                .add_modifier(Modifier::BOLD),
                        ),
                        Span::raw(" ".repeat(tune_pad)),
                        Span::styled(
                            tune_lbl,
                            Style::default()
                                .fg(theme.primary)
                                .add_modifier(Modifier::BOLD),
                        ),
                    ]),
                    Line::from(vec![
                        Span::styled(engine_prefix, Style::default().fg(theme.text_dim)),
                        Span::styled(
                            eng_lbl,
                            Style::default().fg(eng_color).add_modifier(Modifier::BOLD),
                        ),
                    ]),
                ];
                f.render_widget(Paragraph::new(sound_lines), s_inner);
            }
        }
    }
}
