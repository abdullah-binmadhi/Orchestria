use super::{
    format_track_time, pad_display_str, truncate_display_str, unicode_display_width,
    MatchPickerHitboxes, StreamingHubState,
};
use crate::harvest::library_sync::{
    DividerPlatformPriority, DividerSubSort, PlatformColorMode, TrackSortMode,
};
use crate::harvest::playlist_parser::StreamingService;
use crate::ui::theme::ThemePalette;
use ratatui::layout::Rect;
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, BorderType, Borders, Clear, Paragraph};

impl StreamingHubState {
    pub(super) fn render_sort_modal(
        &mut self,
        f: &mut ratatui::Frame,
        area: Rect,
        theme: &ThemePalette,
    ) {
        let popup_w = 52u16.min(area.width.saturating_sub(2));
        let popup_h = 18u16.min(area.height.saturating_sub(2));

        // Anchor directly beneath [ Sort: ... ▾ ] on the Play Queue border (right-aligned),
        // clamped safely inside `area`; fallback to centered if anchor is unset.
        let (modal_x, modal_y) = if self.hitboxes.btn_queue_sort.width > 0 {
            let anchor = self.hitboxes.btn_queue_sort;
            let right_aligned_x = anchor
                .x
                .saturating_add(anchor.width)
                .saturating_sub(popup_w);
            let max_x = area.x.saturating_add(area.width).saturating_sub(popup_w);
            let x = right_aligned_x.max(area.x).min(max_x);
            let below_y = anchor.y.saturating_add(1);
            let max_y = area.y.saturating_add(area.height).saturating_sub(popup_h);
            let y = below_y.max(area.y).min(max_y);
            (x, y)
        } else {
            (
                area.x
                    .saturating_add(area.width.saturating_sub(popup_w) / 2),
                area.y
                    .saturating_add(area.height.saturating_sub(popup_h) / 2),
            )
        };

        let modal_area = Rect::new(modal_x, modal_y, popup_w, popup_h);
        self.hitboxes.sort_modal_rect = modal_area;
        self.hitboxes.sort_mode_rows = [Rect::default(); 9];
        self.hitboxes.sort_platform_pills = [Rect::default(); 3];
        self.hitboxes.sort_subsort_pills = [Rect::default(); 6];
        self.hitboxes.sort_color_pills = [Rect::default(); 3];
        f.render_widget(Clear, modal_area);

        let block = Block::default()
            .title(Span::styled(
                " Sort & Partition Queue ",
                Style::default()
                    .fg(theme.accent)
                    .add_modifier(Modifier::BOLD),
            ))
            .borders(Borders::ALL)
            .border_type(BorderType::Rounded)
            .border_style(Style::default().fg(theme.accent));
        let inner = block.inner(modal_area);
        f.render_widget(block, modal_area);

        if inner.width < 12 || inner.height < 6 {
            return;
        }

        let inner_w = inner.width as usize;
        let max_y = inner.y.saturating_add(inner.height);
        let mut lines: Vec<Line> = Vec::new();

        // Helper to push a clickable sort mode row mapped to its canonical `modes` index (0..9)
        let mut push_mode_row = |lines_out: &mut Vec<Line<'static>>,
                                 mode_idx: usize,
                                 mode: TrackSortMode,
                                 label: &str,
                                 emphasize: bool| {
            let row_y = inner.y.saturating_add(lines_out.len() as u16);
            if row_y < max_y {
                self.hitboxes.sort_mode_rows[mode_idx] = Rect::new(inner.x, row_y, inner.width, 1);
            }
            let is_sel = mode_idx == self.sort_modal_selected_idx;
            let is_active = mode == self.sort_mode;
            let cursor = if is_sel { "▸ " } else { "  " };
            let dot = if is_active { "● " } else { "  " };
            let text_style = if is_sel {
                Style::default()
                    .fg(theme.accent)
                    .add_modifier(Modifier::BOLD)
            } else if is_active {
                Style::default()
                    .fg(theme.success)
                    .add_modifier(Modifier::BOLD)
            } else if emphasize {
                Style::default()
                    .fg(theme.primary)
                    .add_modifier(Modifier::BOLD)
            } else {
                Style::default().fg(theme.text)
            };
            let dot_style = if is_active {
                Style::default()
                    .fg(theme.success)
                    .add_modifier(Modifier::BOLD)
            } else {
                Style::default().fg(theme.text_dim)
            };
            lines_out.push(Line::from(vec![
                Span::styled(
                    cursor,
                    Style::default()
                        .fg(theme.accent)
                        .add_modifier(Modifier::BOLD),
                ),
                Span::styled(dot, dot_style),
                Span::styled(
                    truncate_display_str(label, inner_w.saturating_sub(4)),
                    text_style,
                ),
            ]));
        };

        // 1. First-class Partition option pinned prominently at top (canonical index 8)
        push_mode_row(
            &mut lines,
            8,
            TrackSortMode::PlatformDividers,
            "Partition by Platform & Playlist",
            true,
        );

        // Thin separator
        let sep_len = inner_w.saturating_sub(2);
        lines.push(Line::from(Span::styled(
            format!(" {}", "─".repeat(sep_len)),
            Style::default().fg(theme.border),
        )));

        // 2. Standard 8 sort modes (canonical indices 0..8)
        let standard_modes = [
            (0usize, TrackSortMode::LatestAdded, "Latest Added"),
            (1usize, TrackSortMode::OldestAdded, "Oldest Added"),
            (2usize, TrackSortMode::TitleAZ, "Title (A - Z)"),
            (3usize, TrackSortMode::TitleZA, "Title (Z - A)"),
            (4usize, TrackSortMode::ArtistAZ, "Artist (A - Z)"),
            (5usize, TrackSortMode::ArtistZA, "Artist (Z - A)"),
            (6usize, TrackSortMode::DurationShortest, "Shortest First"),
            (7usize, TrackSortMode::DurationLongest, "Longest First"),
        ];
        for (idx, mode, label) in standard_modes {
            push_mode_row(&mut lines, idx, mode, label, false);
        }

        // 3. Partition Settings header
        let hdr_prefix = " ── Partition Settings ";
        let hdr_fill = inner_w.saturating_sub(unicode_display_width(hdr_prefix) + 1);
        lines.push(Line::from(Span::styled(
            format!("{}{}", hdr_prefix, "─".repeat(hdr_fill)),
            Style::default()
                .fg(theme.secondary)
                .add_modifier(Modifier::BOLD),
        )));

        // 4. First platform pills: [Spotify] [Apple] [YouTube]
        let plat_y = inner.y.saturating_add(lines.len() as u16);
        let plat_prefix = " First : ";
        let mut cur_x = inner.x.saturating_add(plat_prefix.chars().count() as u16);
        let plat_specs = [
            (
                DividerPlatformPriority::SpotifyFirst,
                "Spotify",
                Color::Rgb(30, 215, 96),
            ),
            (
                DividerPlatformPriority::AppleMusicFirst,
                "Apple",
                Color::Rgb(255, 80, 120),
            ),
            (
                DividerPlatformPriority::YouTubeFirst,
                "YouTube",
                Color::LightRed,
            ),
        ];
        let mut plat_spans = vec![Span::styled(
            plat_prefix,
            Style::default().fg(theme.text_dim),
        )];
        for (i, (prio, name, color)) in plat_specs.iter().enumerate() {
            let active = self.divider_platform_priority == *prio;
            let pill = if active {
                format!("[●{}]", name)
            } else {
                format!("[{}]", name)
            };
            let w = pill.chars().count() as u16;
            if plat_y < max_y && cur_x.saturating_add(w) <= inner.x.saturating_add(inner.width) {
                self.hitboxes.sort_platform_pills[i] = Rect::new(cur_x, plat_y, w, 1);
            }
            let st = if active {
                Style::default().fg(*color).add_modifier(Modifier::BOLD)
            } else {
                Style::default().fg(theme.text_dim)
            };
            plat_spans.push(Span::styled(pill, st));
            cur_x = cur_x.saturating_add(w);
            if i + 1 < plat_specs.len() {
                plat_spans.push(Span::raw(" "));
                cur_x = cur_x.saturating_add(1);
            }
        }
        lines.push(Line::from(plat_spans));

        // 5. Inside-group sort pills (row 1: Newest, Oldest, Artist, Title)
        let sub1_y = inner.y.saturating_add(lines.len() as u16);
        let sub1_prefix = " Inside: ";
        let mut cur_x = inner.x.saturating_add(sub1_prefix.chars().count() as u16);
        let sub_row1 = [
            (0usize, DividerSubSort::LatestAdded, "Newest"),
            (1usize, DividerSubSort::OldestAdded, "Oldest"),
            (2usize, DividerSubSort::ArtistAZ, "Artist"),
            (3usize, DividerSubSort::TitleAZ, "Title"),
        ];
        let mut sub1_spans = vec![Span::styled(
            sub1_prefix,
            Style::default().fg(theme.text_dim),
        )];
        for (pos, (pill_idx, sub, name)) in sub_row1.iter().enumerate() {
            let active = self.divider_sub_sort == *sub;
            let pill = if active {
                format!("[●{}]", name)
            } else {
                format!("[{}]", name)
            };
            let w = pill.chars().count() as u16;
            if sub1_y < max_y && cur_x.saturating_add(w) <= inner.x.saturating_add(inner.width) {
                self.hitboxes.sort_subsort_pills[*pill_idx] = Rect::new(cur_x, sub1_y, w, 1);
            }
            let st = if active {
                Style::default()
                    .fg(theme.accent)
                    .add_modifier(Modifier::BOLD)
            } else {
                Style::default().fg(theme.text_dim)
            };
            sub1_spans.push(Span::styled(pill, st));
            cur_x = cur_x.saturating_add(w);
            if pos + 1 < sub_row1.len() {
                sub1_spans.push(Span::raw(" "));
                cur_x = cur_x.saturating_add(1);
            }
        }
        lines.push(Line::from(sub1_spans));

        // 6. Inside-group sort pills (row 2: Short, Long)
        let sub2_y = inner.y.saturating_add(lines.len() as u16);
        let sub2_prefix = "         ";
        let mut cur_x = inner.x.saturating_add(sub2_prefix.chars().count() as u16);
        let sub_row2 = [
            (4usize, DividerSubSort::DurationShortest, "Short"),
            (5usize, DividerSubSort::DurationLongest, "Long"),
        ];
        let mut sub2_spans = vec![Span::raw(sub2_prefix)];
        for (pos, (pill_idx, sub, name)) in sub_row2.iter().enumerate() {
            let active = self.divider_sub_sort == *sub;
            let pill = if active {
                format!("[●{}]", name)
            } else {
                format!("[{}]", name)
            };
            let w = pill.chars().count() as u16;
            if sub2_y < max_y && cur_x.saturating_add(w) <= inner.x.saturating_add(inner.width) {
                self.hitboxes.sort_subsort_pills[*pill_idx] = Rect::new(cur_x, sub2_y, w, 1);
            }
            let st = if active {
                Style::default()
                    .fg(theme.accent)
                    .add_modifier(Modifier::BOLD)
            } else {
                Style::default().fg(theme.text_dim)
            };
            sub2_spans.push(Span::styled(pill, st));
            cur_x = cur_x.saturating_add(w);
            if pos + 1 < sub_row2.len() {
                sub2_spans.push(Span::raw(" "));
                cur_x = cur_x.saturating_add(1);
            }
        }
        lines.push(Line::from(sub2_spans));

        // 7. Row Color pills: [Off] [Accent] [Full Row]
        let col_y = inner.y.saturating_add(lines.len() as u16);
        let col_prefix = " Colors: ";
        let mut cur_x = inner.x.saturating_add(col_prefix.chars().count() as u16);
        let color_specs = [
            (PlatformColorMode::None, "Off", theme.text),
            (PlatformColorMode::Accent, "Accent", theme.warning),
            (PlatformColorMode::Full, "Full Row", theme.success),
        ];
        let mut col_spans = vec![Span::styled(
            col_prefix,
            Style::default().fg(theme.text_dim),
        )];
        for (i, (mode, name, color)) in color_specs.iter().enumerate() {
            let active = self.platform_color_mode == *mode;
            let pill = if active {
                format!("[●{}]", name)
            } else {
                format!("[{}]", name)
            };
            let w = pill.chars().count() as u16;
            if col_y < max_y && cur_x.saturating_add(w) <= inner.x.saturating_add(inner.width) {
                self.hitboxes.sort_color_pills[i] = Rect::new(cur_x, col_y, w, 1);
            }
            let st = if active {
                Style::default().fg(*color).add_modifier(Modifier::BOLD)
            } else {
                Style::default().fg(theme.text_dim)
            };
            col_spans.push(Span::styled(pill, st));
            cur_x = cur_x.saturating_add(w);
            if i + 1 < color_specs.len() {
                col_spans.push(Span::raw(" "));
                cur_x = cur_x.saturating_add(1);
            }
        }
        lines.push(Line::from(col_spans));

        // 8. Footer hint
        lines.push(Line::from(vec![
            Span::styled(" Click any option · ", Style::default().fg(theme.text_dim)),
            Span::styled(
                "[Esc]",
                Style::default()
                    .fg(theme.accent)
                    .add_modifier(Modifier::BOLD),
            ),
            Span::styled(" Close", Style::default().fg(theme.text_dim)),
        ]));

        f.render_widget(Paragraph::new(lines), inner);
    }

    pub(super) fn render_match_picker_modal(
        &mut self,
        f: &mut ratatui::Frame,
        area: Rect,
        theme: &ThemePalette,
    ) {
        self.match_picker_hitboxes = MatchPickerHitboxes::default();

        let avail_w = area.width.saturating_sub(2);
        let avail_h = area.height.saturating_sub(2);
        let desired_w = (((area.width as u32) * 82) / 100).clamp(60, 96) as u16;
        let desired_h = (((area.height as u32) * 76) / 100).clamp(18, 28) as u16;
        let popup_w = desired_w.min(avail_w).max(area.width.min(24));
        let popup_h = desired_h.min(avail_h).max(area.height.min(10));

        let modal_area = Rect::new(
            area.x
                .saturating_add(area.width.saturating_sub(popup_w) / 2),
            area.y
                .saturating_add(area.height.saturating_sub(popup_h) / 2),
            popup_w,
            popup_h,
        );
        self.match_picker_hitboxes.modal_rect = modal_area;
        f.render_widget(Clear, modal_area);

        let title_str = if popup_w >= 66 {
            " Playback Source & Alternative Matches "
        } else {
            " Playback Source & Matches "
        };
        let block = Block::default()
            .title(Span::styled(
                title_str,
                Style::default()
                    .fg(theme.accent)
                    .add_modifier(Modifier::BOLD),
            ))
            .borders(Borders::ALL)
            .border_type(BorderType::Rounded)
            .border_style(Style::default().fg(theme.accent));
        let inner = block.inner(modal_area);
        f.render_widget(block, modal_area);

        if inner.width < 20 || inner.height < 8 {
            return;
        }

        let inner_w = inner.width as usize;
        let inner_h = inner.height as usize;
        let pad: usize = if inner_w >= 36 { 1 } else { 0 };
        let content_x = inner.x.saturating_add(pad as u16);
        let content_w = inner_w.saturating_sub(pad * 2);
        let pad_str = if pad > 0 { " " } else { "" };

        let wide = content_w >= 68 && inner_h >= 17;
        let spacious = wide && inner_h >= 21;

        let item_snapshot = self
            .find_index_by_entry_id(self.match_picker_entry_id)
            .and_then(|i| self.queue.get(i))
            .cloned();
        let meta_snapshot = item_snapshot
            .as_ref()
            .and_then(|it| self.match_metadata.get(&it.entry_id).cloned());

        let target_dur_secs: Option<u32> = item_snapshot.as_ref().and_then(|it| {
            it.duration_secs.filter(|&d| d > 0).or_else(|| {
                it.media_info
                    .as_ref()
                    .and_then(|m| m.duration_secs)
                    .filter(|&d| d > 0)
                    .map(|d| d as u32)
            })
        });

        let mut lines: Vec<Line<'static>> = Vec::with_capacity(inner_h);

        if spacious {
            lines.push(Line::from(""));
        }

        // ── 1. Header Row 1: Track Identity + Right-Aligned Origin Pill ─────────
        if let Some(ref item) = item_snapshot {
            let clean_artist = item.artist.trim();
            let track_label = if !clean_artist.is_empty()
                && !clean_artist.eq_ignore_ascii_case("search query")
                && !clean_artist.eq_ignore_ascii_case("unknown artist")
            {
                format!("{} — {}", clean_artist, item.title.trim())
            } else {
                item.title.trim().to_string()
            };
            let (origin_pill, origin_color) = match item.service {
                StreamingService::Spotify => (
                    if wide { "[ Spotify Origin ]" } else { "[Spotify]" },
                    Color::Rgb(30, 215, 96),
                ),
                StreamingService::AppleMusic => (
                    if wide { "[ Apple Origin ]" } else { "[Apple]" },
                    Color::Rgb(255, 80, 120),
                ),
                StreamingService::YouTubeMusic => (
                    if wide { "[ YouTube Origin ]" } else { "[YouTube]" },
                    Color::LightRed,
                ),
                StreamingService::LocalM3u => (
                    if wide { "[ Local M3U ]" } else { "[M3U]" },
                    theme.primary,
                ),
                StreamingService::Unknown => (
                    if wide { "[ Direct Search ]" } else { "[Search]" },
                    theme.secondary,
                ),
            };
            let pill_w = unicode_display_width(origin_pill);
            let title_max = content_w.saturating_sub(pill_w + 2);
            let title_cell = pad_display_str(&track_label, title_max);
            lines.push(Line::from(vec![
                Span::raw(pad_str.to_string()),
                Span::styled(
                    title_cell,
                    Style::default()
                        .fg(theme.text)
                        .add_modifier(Modifier::BOLD),
                ),
                Span::raw("  "),
                Span::styled(
                    origin_pill.to_string(),
                    Style::default()
                        .fg(origin_color)
                        .add_modifier(Modifier::BOLD),
                ),
            ]));

            // ── 2. Header Row 2: Source · Format · Target Duration ──────────────
            let raw_src = meta_snapshot
                .as_ref()
                .map(|m| short_source_label(&m.playback_source, m.from_cache))
                .unwrap_or_else(|| "Not resolved yet".to_string());
            let fmt_opt = item
                .media_info
                .as_ref()
                .map(|m| m.format_label())
                .filter(|s| !s.is_empty() && s != "Unknown");
            let target_opt = target_dur_secs.map(|d| format_track_time(d as f32));

            let mut meta_parts: Vec<String> = Vec::new();
            if wide {
                meta_parts.push(format!("Source: {}", raw_src));
                if let Some(fmt) = fmt_opt {
                    meta_parts.push(format!("Format: {}", fmt));
                }
                if let Some(t) = target_opt {
                    meta_parts.push(format!("Target: {}", t));
                }
            } else {
                meta_parts.push(raw_src);
                if let Some(fmt) = fmt_opt {
                    meta_parts.push(fmt);
                } else if let Some(t) = target_opt {
                    meta_parts.push(format!("Target {}", t));
                }
            }
            let meta_line = meta_parts.join("  │  ");
            lines.push(Line::from(vec![
                Span::raw(pad_str.to_string()),
                Span::styled(
                    truncate_display_str(&meta_line, content_w),
                    Style::default().fg(theme.text_dim),
                ),
            ]));
        } else {
            lines.push(Line::from(vec![
                Span::raw(pad_str.to_string()),
                Span::styled(
                    "Track no longer in queue.",
                    Style::default().fg(theme.text_dim),
                ),
            ]));
            lines.push(Line::from(""));
        }

        if spacious {
            lines.push(Line::from(""));
        }

        // ── 3. Inline Refine Query Bar + Search Button ──────────────────────────
        let refine_y = inner.y.saturating_add(lines.len() as u16);
        let label_txt = if wide { "Refine [/]  " } else { "[/] " };
        let search_btn_txt = if wide { "[ ↻ Search ]" } else { "[ ↻ ]" };
        let label_w = unicode_display_width(label_txt);
        let search_btn_w = unicode_display_width(search_btn_txt);
        let box_outer_w = content_w.saturating_sub(label_w + 1 + search_btn_w);
        if box_outer_w >= 8 {
            let box_inner_w = box_outer_w.saturating_sub(4);
            let (query_display, query_style, bracket_style) = if self.match_picker_editing_query {
                let tail = tail_display_str(&self.match_picker_query, box_inner_w.saturating_sub(1));
                let with_cursor = format!("{}▌", tail);
                (
                    pad_display_str(&with_cursor, box_inner_w),
                    Style::default()
                        .fg(Color::Yellow)
                        .add_modifier(Modifier::BOLD),
                    Style::default()
                        .fg(Color::Yellow)
                        .add_modifier(Modifier::BOLD),
                )
            } else if self.match_picker_query.is_empty() {
                (
                    pad_display_str("Press [/] to refine search query…", box_inner_w),
                    Style::default().fg(theme.text_dim),
                    Style::default().fg(theme.border),
                )
            } else {
                (
                    pad_display_str(&self.match_picker_query, box_inner_w),
                    Style::default().fg(theme.text),
                    Style::default().fg(theme.secondary),
                )
            };

            let box_x = content_x.saturating_add(label_w as u16);
            self.match_picker_hitboxes.query_rect =
                Rect::new(box_x, refine_y, box_outer_w as u16, 1);
            let btn_x = box_x.saturating_add((box_outer_w + 1) as u16);
            self.match_picker_hitboxes.btn_search =
                Rect::new(btn_x, refine_y, search_btn_w as u16, 1);

            lines.push(Line::from(vec![
                Span::raw(pad_str.to_string()),
                Span::styled(
                    label_txt.to_string(),
                    if self.match_picker_editing_query {
                        Style::default()
                            .fg(Color::Yellow)
                            .add_modifier(Modifier::BOLD)
                    } else {
                        Style::default().fg(theme.text_dim)
                    },
                ),
                Span::styled("[ ", bracket_style),
                Span::styled(query_display, query_style),
                Span::styled(" ]", bracket_style),
                Span::raw(" "),
                Span::styled(
                    search_btn_txt.to_string(),
                    Style::default()
                        .fg(theme.accent)
                        .add_modifier(Modifier::BOLD),
                ),
            ]));
        } else {
            lines.push(Line::from(""));
        }

        if spacious && inner_h >= 22 {
            lines.push(Line::from(""));
        }

        // ── 4. Compute Candidate Viewport & Scroll Pagination ───────────────────
        let footer_rows = 2usize; // thin separator + action bar
        let section_hdr_rows = 1usize;
        let used_above = lines.len();
        let candidate_area_h = inner_h.saturating_sub(used_above + section_hdr_rows + footer_rows);
        let card_stride = if wide {
            if candidate_area_h >= 8 {
                3
            } else {
                2
            }
        } else {
            1
        };
        let visible_slots = if wide && card_stride == 3 {
            ((candidate_area_h + 1) / 3).max(1)
        } else if wide {
            (candidate_area_h / 2).max(1)
        } else {
            candidate_area_h.max(1)
        };
        self.match_picker_visible_slots = visible_slots;
        self.ensure_match_picker_selection_visible(visible_slots);

        let total = self.match_picker_candidates.len();
        let can_up = self.match_picker_scroll > 0;
        let can_down = self.match_picker_scroll + visible_slots < total;

        let hdr_prefix = if self.match_picker_loading {
            if wide {
                "── Searching Alternative Recordings… ".to_string()
            } else {
                "── Searching… ".to_string()
            }
        } else if total == 0 {
            if wide {
                "── Alternative Recordings ".to_string()
            } else {
                "── Matches ".to_string()
            }
        } else {
            let first = self.match_picker_scroll + 1;
            let last = (self.match_picker_scroll + visible_slots).min(total);
            if wide {
                format!("── Alternative Recordings ({}–{} of {}) ", first, last, total)
            } else {
                format!("── Matches ({}–{} of {}) ", first, last, total)
            }
        };

        let show_arrows = can_up || can_down;
        let arrow_suffix_w = if show_arrows { 7 } else { 0 }; // " ▲ ▼ ──"
        let hdr_prefix_trunc = truncate_display_str(
            &hdr_prefix,
            content_w.saturating_sub(arrow_suffix_w + 1),
        );
        let fill_w = content_w
            .saturating_sub(unicode_display_width(&hdr_prefix_trunc) + arrow_suffix_w);
        let mut hdr_spans = vec![
            Span::raw(pad_str.to_string()),
            Span::styled(
                hdr_prefix_trunc,
                Style::default()
                    .fg(theme.secondary)
                    .add_modifier(Modifier::BOLD),
            ),
            Span::styled("─".repeat(fill_w), Style::default().fg(theme.border)),
        ];
        if show_arrows {
            hdr_spans.push(Span::raw(" "));
            hdr_spans.push(Span::styled(
                "▲",
                if can_up {
                    Style::default()
                        .fg(theme.accent)
                        .add_modifier(Modifier::BOLD)
                } else {
                    Style::default().fg(theme.border)
                },
            ));
            hdr_spans.push(Span::raw(" "));
            hdr_spans.push(Span::styled(
                "▼",
                if can_down {
                    Style::default()
                        .fg(theme.accent)
                        .add_modifier(Modifier::BOLD)
                } else {
                    Style::default().fg(theme.border)
                },
            ));
            hdr_spans.push(Span::styled(" ──", Style::default().fg(theme.border)));
        }
        lines.push(Line::from(hdr_spans));

        // ── 5. Candidate Cards (Wide 2-line) or Aligned Columns (Compact 1-line) ─
        let list_start_len = lines.len();
        if self.match_picker_loading {
            if spacious {
                lines.push(Line::from(""));
            }
            lines.push(Line::from(vec![
                Span::raw(pad_str.to_string()),
                Span::styled(
                    truncate_display_str(
                        "Searching alternative recordings via yt-dlp…",
                        content_w,
                    ),
                    Style::default()
                        .fg(theme.accent)
                        .add_modifier(Modifier::BOLD),
                ),
            ]));
            lines.push(Line::from(vec![
                Span::raw(pad_str.to_string()),
                Span::styled(
                    truncate_display_str(
                        "Tip: Press [/] to customize the search terms or paste a direct YouTube URL.",
                        content_w,
                    ),
                    Style::default().fg(theme.text_dim),
                ),
            ]));
        } else if let Some(ref err) = self.match_picker_error {
            if spacious {
                lines.push(Line::from(""));
            }
            lines.push(Line::from(vec![
                Span::raw(pad_str.to_string()),
                Span::styled(
                    truncate_display_str(&format!("Search error: {}", err), content_w),
                    Style::default()
                        .fg(theme.error)
                        .add_modifier(Modifier::BOLD),
                ),
            ]));
            lines.push(Line::from(vec![
                Span::raw(pad_str.to_string()),
                Span::styled(
                    truncate_display_str(
                        "Press [R] to retry or [/] to refine the query.",
                        content_w,
                    ),
                    Style::default().fg(theme.text_dim),
                ),
            ]));
        } else if self.match_picker_candidates.is_empty() {
            if spacious {
                lines.push(Line::from(""));
            }
            lines.push(Line::from(vec![
                Span::raw(pad_str.to_string()),
                Span::styled(
                    truncate_display_str(
                        "No alternative recordings loaded yet. Press [R] to search or [/] to refine.",
                        content_w,
                    ),
                    Style::default().fg(theme.text_dim),
                ),
            ]));
        } else {
            let active_url = item_snapshot
                .as_ref()
                .map(|it| it.source_query.trim().to_string())
                .unwrap_or_default();
            let active_rec = meta_snapshot
                .as_ref()
                .map(|m| m.matched_recording.clone())
                .unwrap_or_default();

            let end_idx = (self.match_picker_scroll + visible_slots).min(total);
            for idx in self.match_picker_scroll..end_idx {
                let cand = &self.match_picker_candidates[idx];
                let is_sel = idx == self.match_picker_selected;
                let is_active = (!active_url.is_empty() && active_url == cand.url.trim())
                    || (!active_rec.is_empty()
                        && !cand.title.is_empty()
                        && active_rec.contains(cand.title.as_str()));
                let is_time_match = match (target_dur_secs, cand.duration_secs) {
                    (Some(t), Some(c)) if t > 0 && c > 0 => t.abs_diff(c) <= 4,
                    _ => false,
                };
                let dur_str = cand
                    .duration_secs
                    .filter(|&d| d > 0)
                    .map(|d| format_track_time(d as f32))
                    .unwrap_or_else(|| "--:--".to_string());
                let dur_col = format!("{:>7}", dur_str);
                let prefix = format!("{}{:>2}. ", if is_sel { "▸ " } else { "  " }, idx + 1);
                let prefix_w = unicode_display_width(&prefix);

                let row_y = inner.y.saturating_add(lines.len() as u16);

                if wide {
                    let (badge_txt, badge_style) = if is_active {
                        (
                            "[● Active]",
                            Style::default()
                                .fg(theme.success)
                                .add_modifier(Modifier::BOLD),
                        )
                    } else if is_time_match {
                        ("[✓ Time]  ", Style::default().fg(theme.accent))
                    } else {
                        ("", Style::default())
                    };
                    let badge_w = unicode_display_width(badge_txt);
                    let badge_block_w = if badge_w > 0 { badge_w + 2 } else { 0 };
                    let title_max = content_w.saturating_sub(prefix_w + badge_block_w + 2 + 7);
                    let title_cell = pad_display_str(&cand.title, title_max);

                    let title_style = if is_sel {
                        Style::default()
                            .fg(theme.accent)
                            .add_modifier(Modifier::BOLD)
                    } else {
                        Style::default().fg(theme.text)
                    };
                    let dur_style = if is_sel {
                        Style::default()
                            .fg(theme.accent)
                            .add_modifier(Modifier::BOLD)
                    } else if is_time_match {
                        Style::default().fg(theme.success)
                    } else {
                        Style::default().fg(theme.text_dim)
                    };

                    let mut line1 = vec![
                        Span::raw(pad_str.to_string()),
                        Span::styled(
                            prefix,
                            if is_sel {
                                Style::default()
                                    .fg(theme.accent)
                                    .add_modifier(Modifier::BOLD)
                            } else {
                                Style::default().fg(theme.text_dim)
                            },
                        ),
                        Span::styled(title_cell, title_style),
                    ];
                    if badge_w > 0 {
                        line1.push(Span::raw("  "));
                        line1.push(Span::styled(badge_txt.to_string(), badge_style));
                    }
                    line1.push(Span::raw("  "));
                    line1.push(Span::styled(dur_col, dur_style));
                    lines.push(Line::from(line1));

                    let src_clean = short_source_label(&cand.source_label, false);
                    let sub_text = format!("{}  ·  {}", cand.uploader, src_clean);
                    let sub_max = content_w.saturating_sub(prefix_w);
                    lines.push(Line::from(vec![
                        Span::raw(pad_str.to_string()),
                        Span::raw(" ".repeat(prefix_w)),
                        Span::styled(
                            truncate_display_str(&sub_text, sub_max),
                            if is_sel {
                                Style::default().fg(theme.secondary)
                            } else {
                                Style::default().fg(theme.text_dim)
                            },
                        ),
                    ]));

                    self.match_picker_hitboxes
                        .candidate_rows
                        .push((Rect::new(content_x, row_y, content_w as u16, 2), idx));

                    if card_stride == 3 && idx + 1 < end_idx {
                        lines.push(Line::from(""));
                    }
                } else {
                    // Compact 1-line aligned columns: prefix + title + badge + uploader + duration
                    let (badge_txt, badge_style) = if is_active {
                        (
                            "● ",
                            Style::default()
                                .fg(theme.success)
                                .add_modifier(Modifier::BOLD),
                        )
                    } else if is_time_match {
                        ("✓ ", Style::default().fg(theme.accent))
                    } else {
                        ("  ", Style::default().fg(theme.text_dim))
                    };
                    let fixed_w = prefix_w + 2 + 1 + 7; // prefix + badge + space + dur(7)
                    let rem = content_w.saturating_sub(fixed_w);

                    let title_style = if is_sel {
                        Style::default()
                            .fg(theme.accent)
                            .add_modifier(Modifier::BOLD)
                    } else {
                        Style::default().fg(theme.text)
                    };
                    let dur_style = if is_sel {
                        Style::default()
                            .fg(theme.accent)
                            .add_modifier(Modifier::BOLD)
                    } else {
                        Style::default().fg(theme.text_dim)
                    };

                    let mut row_spans = vec![
                        Span::raw(pad_str.to_string()),
                        Span::styled(
                            prefix,
                            if is_sel {
                                Style::default()
                                    .fg(theme.accent)
                                    .add_modifier(Modifier::BOLD)
                            } else {
                                Style::default().fg(theme.text_dim)
                            },
                        ),
                    ];
                    if rem >= 22 {
                        let uploader_w = (rem / 3).clamp(8, 18);
                        let title_w = rem.saturating_sub(uploader_w + 1);
                        row_spans.push(Span::styled(
                            pad_display_str(&cand.title, title_w),
                            title_style,
                        ));
                        row_spans.push(Span::raw(" "));
                        row_spans.push(Span::styled(badge_txt.to_string(), badge_style));
                        row_spans.push(Span::styled(
                            pad_display_str(&cand.uploader, uploader_w),
                            if is_sel {
                                Style::default().fg(theme.secondary)
                            } else {
                                Style::default().fg(theme.text_dim)
                            },
                        ));
                    } else {
                        row_spans.push(Span::styled(badge_txt.to_string(), badge_style));
                        row_spans.push(Span::styled(
                            pad_display_str(&cand.title, rem),
                            title_style,
                        ));
                    }
                    row_spans.push(Span::raw(" "));
                    row_spans.push(Span::styled(dur_col, dur_style));
                    lines.push(Line::from(row_spans));

                    self.match_picker_hitboxes
                        .candidate_rows
                        .push((Rect::new(content_x, row_y, content_w as u16, 1), idx));
                }
            }
        }

        // Pad remaining viewport lines so footer is pinned cleanly to the bottom 2 rows
        let target_before_footer = inner_h.saturating_sub(footer_rows);
        if lines.len() > target_before_footer {
            lines.truncate(target_before_footer.max(list_start_len));
        }
        while lines.len() < target_before_footer {
            lines.push(Line::from(""));
        }

        // ── 6. Footer Separator + Clickable Action Bar ──────────────────────────
        lines.push(Line::from(vec![
            Span::raw(pad_str.to_string()),
            Span::styled("─".repeat(content_w), Style::default().fg(theme.border)),
        ]));

        let footer_y = inner.y.saturating_add(lines.len() as u16);
        let has_cand = !self.match_picker_candidates.is_empty();

        let (lbl_play, lbl_refine, lbl_retry, lbl_copy, lbl_close, gap) = if content_w >= 76 {
            (
                "[ ▶ Play Match ]",
                "[ / Refine ]",
                "[ ↻ Retry ]",
                "[ Copy URL ]",
                "[ Close (Esc) ]",
                "  ",
            )
        } else if content_w >= 54 {
            (
                "[ ▶ Play ]",
                "[ / Refine ]",
                "[ ↻ ]",
                "[ Copy URL ]",
                "[ Close ]",
                " ",
            )
        } else {
            (
                "[ ▶ Play ]",
                "[ / ]",
                "[ ↻ ]",
                "[ URL ]",
                "[ Esc ]",
                " ",
            )
        };
        let gap_w = unicode_display_width(gap);
        let close_w = unicode_display_width(lbl_close);
        let play_style = if has_cand {
            Style::default()
                .fg(theme.success)
                .add_modifier(Modifier::BOLD)
        } else {
            Style::default().fg(theme.text_dim)
        };
        let refine_style = if self.match_picker_editing_query {
            Style::default()
                .fg(Color::Yellow)
                .add_modifier(Modifier::BOLD)
        } else {
            Style::default()
                .fg(theme.accent)
                .add_modifier(Modifier::BOLD)
        };
        let sec_style = Style::default().fg(theme.secondary);
        let close_style = Style::default()
            .fg(theme.text_dim)
            .add_modifier(Modifier::BOLD);

        let left_buttons: [(&str, Style, u8); 4] = [
            (lbl_play, play_style, 0),
            (lbl_refine, refine_style, 1),
            (lbl_retry, sec_style, 2),
            (lbl_copy, sec_style, 3),
        ];

        let mut footer_spans: Vec<Span<'static>> = vec![Span::raw(pad_str.to_string())];
        let mut used_left = 0usize;
        let max_left = content_w.saturating_sub(close_w + 1);
        for (i, (lbl, st, kind)) in left_buttons.iter().enumerate() {
            let bw = unicode_display_width(lbl);
            let need = if i == 0 { bw } else { gap_w + bw };
            if used_left + need > max_left {
                break;
            }
            if i > 0 {
                footer_spans.push(Span::raw(gap.to_string()));
                used_left += gap_w;
            }
            let bx = content_x.saturating_add(used_left as u16);
            let rect = Rect::new(bx, footer_y, bw as u16, 1);
            match kind {
                0 => self.match_picker_hitboxes.btn_play = rect,
                1 => self.match_picker_hitboxes.btn_refine = rect,
                2 => self.match_picker_hitboxes.btn_retry = rect,
                3 => self.match_picker_hitboxes.btn_copy_url = rect,
                _ => {}
            }
            footer_spans.push(Span::styled((*lbl).to_string(), *st));
            used_left += bw;
        }

        if content_w >= used_left + close_w {
            let spacer = content_w - used_left - close_w;
            if spacer > 0 {
                footer_spans.push(Span::raw(" ".repeat(spacer)));
            }
            let close_x = content_x.saturating_add((used_left + spacer) as u16);
            self.match_picker_hitboxes.btn_close = Rect::new(close_x, footer_y, close_w as u16, 1);
            footer_spans.push(Span::styled(lbl_close.to_string(), close_style));
        }

        lines.push(Line::from(footer_spans));
        f.render_widget(Paragraph::new(lines), inner);
    }
}

fn short_source_label(raw: &str, from_cache: bool) -> String {
    let base = raw
        .replace(" (yt-dlp)", "")
        .replace(" · local cache", "")
        .trim()
        .to_string();
    let label = if base.is_empty() {
        "YouTube Audio".to_string()
    } else {
        base
    };
    if from_cache || raw.contains("local cache") {
        format!("{} · Cached", label)
    } else {
        label
    }
}

fn tail_display_str(s: &str, max_w: usize) -> String {
    if max_w == 0 {
        return String::new();
    }
    if unicode_display_width(s) <= max_w {
        return s.to_string();
    }
    let chars: Vec<char> = s.chars().collect();
    let mut out_rev = Vec::new();
    let mut w = 0usize;
    for &c in chars.iter().rev() {
        let cw = unicode_display_width(&c.to_string());
        if w + cw > max_w {
            break;
        }
        w += cw;
        out_rev.push(c);
    }
    out_rev.into_iter().rev().collect()
}
