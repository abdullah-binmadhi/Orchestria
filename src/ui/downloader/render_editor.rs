//! Editor layout, transport header, editing controls and merge sequence.

mod canvas;
mod export;

use super::state::DownloaderState;
use super::types::safe_truncate;
use crate::ui::theme::ThemePalette;
use ratatui::layout::{Constraint, Direction, Layout, Rect};
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, BorderType, Borders, Paragraph};

fn format_timecode(secs: f32) -> String {
    let clamped = secs.max(0.0);
    let mins = (clamped / 60.0).floor() as u64;
    let rem = clamped - (mins as f32 * 60.0);
    format!("{:02}:{:05.2}", mins, rem)
}

fn format_sample_rate(hz: f32) -> String {
    let rounded = hz.round() as u32;
    if rounded % 1000 == 0 {
        format!("{}kHz", rounded / 1000)
    } else {
        format!("{:.1}kHz", rounded as f32 / 1000.0)
    }
}

/// One playback snapshot keeps the header and waveform in sync during a draw.
struct EditorPosition {
    cur_s: f32,
    total_s: f32,
    dur_s: f32,
    cur_frame: usize,
    player_total_frames: usize,
    sel_str: String,
}

impl DownloaderState {
    pub(super) fn render_editor_tab(
        &mut self,
        f: &mut ratatui::Frame,
        area: Rect,
        theme: &ThemePalette,
    ) {
        let chunks = Layout::default()
            .direction(Direction::Vertical)
            .constraints([
                Constraint::Length(3), // Header / markers / undo-redo
                Constraint::Min(8),    // Full-height Waveform timeline
                Constraint::Length(8), // Operations + Merge queue
            ])
            .split(area);

        let (cur_s, total_s) = self.player.position();
        let (cur_frame, player_total_frames) = self.player.position_frame();
        let dur_s = self.editor.duration_secs();
        let sel_str = self
            .editor
            .selected_range()
            .map(|(s, e)| format_timecode(self.editor.frame_to_secs(e - s)))
            .unwrap_or_else(|| "Full".to_string());
        let position = EditorPosition {
            cur_s,
            total_s,
            dur_s,
            cur_frame,
            player_total_frames,
            sel_str,
        };
        self.render_editor_header(f, theme, chunks[0], &position);
        self.render_editor_timeline(f, theme, chunks[1], &position);
        let bottom = Layout::default()
            .direction(Direction::Horizontal)
            .constraints([Constraint::Percentage(46), Constraint::Percentage(54)])
            .split(chunks[2]);

        self.render_editor_operations(f, theme, bottom[0]);
        self.render_editor_merge(f, theme, bottom[1]);
    }

    fn render_editor_header(
        &mut self,
        f: &mut ratatui::Frame,
        theme: &ThemePalette,
        area: Rect,
        position: &EditorPosition,
    ) {
        let mod_badge = if self.editor.is_modified {
            " (Modified*)"
        } else {
            ""
        };
        let header_title = format!(
            " AUDIO EDITOR: {}{} · {} Stereo · Edits: {} ",
            safe_truncate(&self.editor.track_title, 34),
            mod_badge,
            format_sample_rate(self.editor.sample_rate),
            self.editor.edit_count
        );
        let h_block = Block::default()
            .title(Span::styled(
                header_title,
                Style::default()
                    .fg(theme.secondary)
                    .add_modifier(Modifier::BOLD),
            ))
            .borders(Borders::ALL)
            .border_type(BorderType::Rounded)
            .border_style(Style::default().fg(theme.primary));
        let h_inner = h_block.inner(area);
        f.render_widget(h_block, area);

        let shown_total = if position.dur_s > 0.0 {
            position.dur_s
        } else {
            position.total_s
        };
        let play_state = if self.player.is_playing() {
            "[▶ PLAYING]"
        } else {
            "[❚❚ PAUSED]"
        };
        let play_color = if self.player.is_playing() {
            theme.success
        } else {
            theme.warning
        };
        let in_str = self
            .editor
            .in_point
            .map(|fr| format_timecode(self.editor.frame_to_secs(fr)))
            .unwrap_or_else(|| "--:--.--".to_string());
        let out_str = self
            .editor
            .out_point
            .map(|fr| format_timecode(self.editor.frame_to_secs(fr)))
            .unwrap_or_else(|| "--:--.--".to_string());
        let loop_str = if self.editor.loop_preview {
            "ON"
        } else {
            "OFF"
        };

        let undo_lbl = format!("[Undo:{}]", self.editor.undo_stack.len());
        let redo_lbl = format!("[Redo:{}]", self.editor.redo_stack.len());
        let h_line = Line::from(vec![
            Span::styled(
                format!(" {} ", play_state),
                Style::default().fg(play_color).add_modifier(Modifier::BOLD),
            ),
            Span::styled(
                format!(
                    " {} / {}  ",
                    format_timecode(position.cur_s),
                    format_timecode(shown_total)
                ),
                Style::default()
                    .fg(theme.accent)
                    .add_modifier(Modifier::BOLD),
            ),
            Span::styled("│ A:", Style::default().fg(theme.text_dim)),
            Span::styled(format!("{} ", in_str), Style::default().fg(theme.primary)),
            Span::styled("B:", Style::default().fg(theme.text_dim)),
            Span::styled(format!("{} ", out_str), Style::default().fg(theme.primary)),
            Span::styled("Sel:", Style::default().fg(theme.text_dim)),
            Span::styled(
                format!("{} ", position.sel_str),
                Style::default().fg(theme.text),
            ),
            Span::styled("Loop:", Style::default().fg(theme.text_dim)),
            Span::styled(
                format!("[{}]  ", loop_str),
                Style::default()
                    .fg(if self.editor.loop_preview {
                        theme.success
                    } else {
                        theme.text_dim
                    })
                    .add_modifier(Modifier::BOLD),
            ),
            Span::styled(
                format!("{} ", undo_lbl),
                Style::default().fg(if self.editor.undo_stack.is_empty() {
                    theme.text_dim
                } else {
                    theme.secondary
                }),
            ),
            Span::styled(
                redo_lbl.clone(),
                Style::default().fg(if self.editor.redo_stack.is_empty() {
                    theme.text_dim
                } else {
                    theme.secondary
                }),
            ),
        ]);
        f.render_widget(Paragraph::new(h_line), h_inner);

        // Undo/Redo exact hitboxes matching cumulative span widths
        let prefix_chars = format!(" {} ", play_state).chars().count()
            + format!(
                " {} / {}  ",
                format_timecode(position.cur_s),
                format_timecode(shown_total)
            )
            .chars()
            .count()
            + "│ A:".chars().count()
            + format!("{} ", in_str).chars().count()
            + "B:".chars().count()
            + format!("{} ", out_str).chars().count()
            + "Sel:".chars().count()
            + format!("{} ", position.sel_str).chars().count()
            + "Loop:".chars().count()
            + format!("[{}]  ", loop_str).chars().count();
        let undo_w = undo_lbl.chars().count() as u16;
        let redo_w = redo_lbl.chars().count() as u16;
        let undo_x = h_inner.x.saturating_add(prefix_chars as u16);
        let redo_x = undo_x.saturating_add(undo_w + 1);
        self.hitboxes.editor_btn_undo = Rect::new(undo_x, h_inner.y, undo_w, 1);
        self.hitboxes.editor_btn_redo = Rect::new(redo_x, h_inner.y, redo_w, 1);
    }

    fn render_editor_operations(
        &mut self,
        f: &mut ratatui::Frame,
        theme: &ThemePalette,
        area: Rect,
    ) {
        let ops_block = Block::default()
            .title(Span::styled(
                " Edit Operations ",
                Style::default()
                    .fg(theme.primary)
                    .add_modifier(Modifier::BOLD),
            ))
            .borders(Borders::ALL)
            .border_type(BorderType::Rounded)
            .border_style(Style::default().fg(theme.border));
        let ops_inner = ops_block.inner(area);
        f.render_widget(ops_block, area);

        let loop_bake_lbl = format!("[O] Loop {}x", self.editor.loop_repeat_count);
        let ops_lines = vec![
            Line::from(vec![
                Span::styled(
                    " [A] Set In-Point    ",
                    Style::default()
                        .fg(theme.secondary)
                        .add_modifier(Modifier::BOLD),
                ),
                Span::styled(
                    "[B] Set Out-Point",
                    Style::default()
                        .fg(theme.secondary)
                        .add_modifier(Modifier::BOLD),
                ),
            ]),
            Line::from(vec![
                Span::styled(
                    " [T] Trim (Keep)     ",
                    Style::default()
                        .fg(theme.accent)
                        .add_modifier(Modifier::BOLD),
                ),
                Span::styled(
                    "[D] Cut Out (Del)",
                    Style::default()
                        .fg(theme.error)
                        .add_modifier(Modifier::BOLD),
                ),
            ]),
            Line::from(vec![
                Span::styled(
                    " [L] Loop A-B        ",
                    Style::default()
                        .fg(theme.primary)
                        .add_modifier(Modifier::BOLD),
                ),
                Span::styled(
                    format!("{}  ([P] xN)", loop_bake_lbl),
                    Style::default()
                        .fg(theme.primary)
                        .add_modifier(Modifier::BOLD),
                ),
            ]),
            Line::from(vec![
                Span::styled(
                    format!(" [F] Fade {:.1}s      ", self.editor.fade_secs),
                    Style::default().fg(theme.text),
                ),
                Span::styled("[N] Normalize -1dB", Style::default().fg(theme.text)),
            ]),
            Line::from(vec![Span::styled(
                " [X] Export Edited Track (+ Optional EQ)",
                Style::default()
                    .fg(theme.success)
                    .add_modifier(Modifier::BOLD),
            )]),
        ];
        f.render_widget(Paragraph::new(ops_lines), ops_inner);

        // Assign compact clickable hitboxes for the edit operation rows
        let half_w = ops_inner.width / 2;
        if ops_inner.height >= 5 {
            self.hitboxes.editor_btn_in = Rect::new(ops_inner.x, ops_inner.y, half_w, 1);
            self.hitboxes.editor_btn_out = Rect::new(ops_inner.x + half_w, ops_inner.y, half_w, 1);
            self.hitboxes.editor_btn_trim = Rect::new(ops_inner.x, ops_inner.y + 1, half_w, 1);
            self.hitboxes.editor_btn_cut =
                Rect::new(ops_inner.x + half_w, ops_inner.y + 1, half_w, 1);
            self.hitboxes.editor_btn_loop_preview =
                Rect::new(ops_inner.x, ops_inner.y + 2, half_w, 1);
            self.hitboxes.editor_btn_loop_bake =
                Rect::new(ops_inner.x + half_w, ops_inner.y + 2, half_w, 1);
            self.hitboxes.editor_btn_fade = Rect::new(ops_inner.x, ops_inner.y + 3, half_w, 1);
            self.hitboxes.editor_btn_norm =
                Rect::new(ops_inner.x + half_w, ops_inner.y + 3, half_w, 1);
            self.hitboxes.editor_btn_export =
                Rect::new(ops_inner.x, ops_inner.y + 4, ops_inner.width, 1);
        }
    }

    fn render_editor_merge(&mut self, f: &mut ratatui::Frame, theme: &ThemePalette, area: Rect) {
        let trans_label = self.editor.merge_transition.label();
        let merge_title = format!(
            " Merge Queue ({}) · [G] {} ",
            self.editor.merge_queue.len(),
            trans_label
        );
        let merge_block = Block::default()
            .title(Span::styled(
                merge_title,
                Style::default()
                    .fg(theme.secondary)
                    .add_modifier(Modifier::BOLD),
            ))
            .borders(Borders::ALL)
            .border_type(BorderType::Rounded)
            .border_style(Style::default().fg(theme.border));
        let merge_inner = merge_block.inner(area);
        f.render_widget(merge_block, area);
        self.hitboxes.editor_transition_btn =
            Rect::new(area.x + area.width.saturating_sub(20), area.y, 19, 1);
        self.hitboxes.editor_merge_rows.clear();

        let mut merge_lines: Vec<Line> = Vec::new();
        if self.editor.merge_queue.is_empty() {
            merge_lines.push(Line::from(Span::styled(
                " No tracks queued for merge.",
                Style::default().fg(theme.text_dim),
            )));
            merge_lines.push(Line::from(Span::styled(
                " Press [+] in [2] Library to add tracks to merge.",
                Style::default().fg(theme.text_dim),
            )));
        } else {
            let max_rows = merge_inner.height.saturating_sub(2) as usize;
            let row_w = merge_inner.width as usize;
            for (i, entry) in self.editor.merge_queue.iter().take(max_rows).enumerate() {
                let is_sel = i == self.editor.merge_selected_idx;
                let pfx = if is_sel { "▸ " } else { "  " };
                let dur = format!(
                    "{:02}:{:02}",
                    (entry.duration_secs as u64) / 60,
                    (entry.duration_secs as u64) % 60
                );
                let title_w = row_w.saturating_sub(14).max(8);
                let text = format!(
                    "{}{}. {:<w$} {}",
                    pfx,
                    i + 1,
                    safe_truncate(&entry.title, title_w),
                    dur,
                    w = title_w
                );
                let style = if is_sel {
                    Style::default()
                        .fg(theme.accent)
                        .add_modifier(Modifier::BOLD)
                } else {
                    Style::default().fg(theme.text)
                };
                merge_lines.push(Line::from(Span::styled(text, style)));
                let ry = merge_inner.y + i as u16;
                self.hitboxes
                    .editor_merge_rows
                    .push((Rect::new(merge_inner.x, ry, merge_inner.width, 1), i));
            }
            let est = self.editor.estimated_merge_duration();
            let est_str = format!("{:02}:{:02}", (est as u64) / 60, (est as u64) % 60);
            merge_lines.push(Line::from(Span::styled(
                format!(" Est. Combined: {} ({})", est_str, trans_label),
                Style::default().fg(theme.primary),
            )));
            merge_lines.push(Line::from(Span::styled(
                " [M] Bake Merge · [G] Transition · [Del] Remove",
                Style::default()
                    .fg(theme.success)
                    .add_modifier(Modifier::BOLD),
            )));
            if merge_inner.height >= 2 {
                self.hitboxes.editor_btn_merge = Rect::new(
                    merge_inner.x,
                    merge_inner.y + merge_inner.height - 1,
                    merge_inner.width,
                    1,
                );
            }
        }
        f.render_widget(Paragraph::new(merge_lines), merge_inner);
    }
}
