use super::{truncate_display_str, unicode_display_width, StreamingHubState};
use crate::harvest::library_sync::{
    DividerPlatformPriority, DividerSubSort, PlatformColorMode, TrackSortMode,
};
use crate::ui::theme::ThemePalette;
use ratatui::layout::Rect;
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, BorderType, Borders, Clear, Paragraph};

impl StreamingHubState {
    pub(super) fn render_sort_modal(&mut self, f: &mut ratatui::Frame, area: Rect, theme: &ThemePalette) {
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
                area.x.saturating_add(area.width.saturating_sub(popup_w) / 2),
                area.y.saturating_add(area.height.saturating_sub(popup_h) / 2),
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
                Style::default().fg(theme.accent).add_modifier(Modifier::BOLD),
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
        let mut push_mode_row = |lines_out: &mut Vec<Line<'static>>, mode_idx: usize, mode: TrackSortMode, label: &str, emphasize: bool| {
            let row_y = inner.y.saturating_add(lines_out.len() as u16);
            if row_y < max_y {
                self.hitboxes.sort_mode_rows[mode_idx] = Rect::new(inner.x, row_y, inner.width, 1);
            }
            let is_sel = mode_idx == self.sort_modal_selected_idx;
            let is_active = mode == self.sort_mode;
            let cursor = if is_sel { "▸ " } else { "  " };
            let dot = if is_active { "● " } else { "  " };
            let text_style = if is_sel {
                Style::default().fg(theme.accent).add_modifier(Modifier::BOLD)
            } else if is_active {
                Style::default().fg(theme.success).add_modifier(Modifier::BOLD)
            } else if emphasize {
                Style::default().fg(theme.primary).add_modifier(Modifier::BOLD)
            } else {
                Style::default().fg(theme.text)
            };
            let dot_style = if is_active {
                Style::default().fg(theme.success).add_modifier(Modifier::BOLD)
            } else {
                Style::default().fg(theme.text_dim)
            };
            lines_out.push(Line::from(vec![
                Span::styled(cursor, Style::default().fg(theme.accent).add_modifier(Modifier::BOLD)),
                Span::styled(dot, dot_style),
                Span::styled(truncate_display_str(label, inner_w.saturating_sub(4)), text_style),
            ]));
        };

        // 1. First-class Partition option pinned prominently at top (canonical index 8)
        push_mode_row(&mut lines, 8, TrackSortMode::PlatformDividers, "Partition by Platform & Playlist", true);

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
            Style::default().fg(theme.secondary).add_modifier(Modifier::BOLD),
        )));

        // 4. First platform pills: [Spotify] [Apple] [YouTube]
        let plat_y = inner.y.saturating_add(lines.len() as u16);
        let plat_prefix = " First : ";
        let mut cur_x = inner.x.saturating_add(plat_prefix.chars().count() as u16);
        let plat_specs = [
            (DividerPlatformPriority::SpotifyFirst, "Spotify", Color::Rgb(30, 215, 96)),
            (DividerPlatformPriority::AppleMusicFirst, "Apple", Color::Rgb(255, 80, 120)),
            (DividerPlatformPriority::YouTubeFirst, "YouTube", Color::LightRed),
        ];
        let mut plat_spans = vec![Span::styled(plat_prefix, Style::default().fg(theme.text_dim))];
        for (i, (prio, name, color)) in plat_specs.iter().enumerate() {
            let active = self.divider_platform_priority == *prio;
            let pill = if active { format!("[●{}]", name) } else { format!("[{}]", name) };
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
        let mut sub1_spans = vec![Span::styled(sub1_prefix, Style::default().fg(theme.text_dim))];
        for (pos, (pill_idx, sub, name)) in sub_row1.iter().enumerate() {
            let active = self.divider_sub_sort == *sub;
            let pill = if active { format!("[●{}]", name) } else { format!("[{}]", name) };
            let w = pill.chars().count() as u16;
            if sub1_y < max_y && cur_x.saturating_add(w) <= inner.x.saturating_add(inner.width) {
                self.hitboxes.sort_subsort_pills[*pill_idx] = Rect::new(cur_x, sub1_y, w, 1);
            }
            let st = if active {
                Style::default().fg(theme.accent).add_modifier(Modifier::BOLD)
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
            let pill = if active { format!("[●{}]", name) } else { format!("[{}]", name) };
            let w = pill.chars().count() as u16;
            if sub2_y < max_y && cur_x.saturating_add(w) <= inner.x.saturating_add(inner.width) {
                self.hitboxes.sort_subsort_pills[*pill_idx] = Rect::new(cur_x, sub2_y, w, 1);
            }
            let st = if active {
                Style::default().fg(theme.accent).add_modifier(Modifier::BOLD)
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
        let mut col_spans = vec![Span::styled(col_prefix, Style::default().fg(theme.text_dim))];
        for (i, (mode, name, color)) in color_specs.iter().enumerate() {
            let active = self.platform_color_mode == *mode;
            let pill = if active { format!("[●{}]", name) } else { format!("[{}]", name) };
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
            Span::styled("[Esc]", Style::default().fg(theme.accent).add_modifier(Modifier::BOLD)),
            Span::styled(" Close", Style::default().fg(theme.text_dim)),
        ]));

        f.render_widget(Paragraph::new(lines), inner);
    }
}
