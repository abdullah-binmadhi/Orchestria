//! Rendering for `[4] Editor` (Waveform Cut/Trim/Loop/Merge Studio) and the
//! shared Export Processed Audio modal overlay.

use ratatui::layout::{Alignment, Constraint, Direction, Layout, Rect};
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, BorderType, Borders, Clear, Paragraph};

use crate::ui::theme::ThemePalette;

use super::editor::ExportSource;
use super::state::DownloaderState;
use super::types::safe_truncate;

fn format_timecode(secs: f32) -> String {
    let clamped = secs.max(0.0);
    let mins = (clamped / 60.0).floor() as u64;
    let rem = clamped - (mins as f32 * 60.0);
    format!("{:02}:{:05.2}", mins, rem)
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
                Constraint::Min(8),    // Waveform timeline
                Constraint::Length(8), // Operations + Merge queue
            ])
            .split(area);

        // 1. Header Bar
        let mod_badge = if self.editor.is_modified { " (Modified*)" } else { "" };
        let header_title = format!(
            " AUDIO EDITOR: {}{} · {:.0}kHz Stereo · Edits: {} ",
            safe_truncate(&self.editor.track_title, 34),
            mod_badge,
            self.editor.sample_rate / 1000.0,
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
        let h_inner = h_block.inner(chunks[0]);
        f.render_widget(h_block, chunks[0]);

        let (cur_s, total_s) = self.player.position();
        let dur_s = self.editor.duration_secs();
        let shown_total = if dur_s > 0.0 { dur_s } else { total_s };
        let play_state = if self.player.is_playing() { "[▶ PLAYING]" } else { "[❚❚ PAUSED]" };
        let play_color = if self.player.is_playing() { theme.success } else { theme.warning };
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
        let sel_str = self
            .editor
            .selected_range()
            .map(|(s, e)| format_timecode(self.editor.frame_to_secs(e - s)))
            .unwrap_or_else(|| "Full".to_string());
        let loop_str = if self.editor.loop_preview { "ON" } else { "OFF" };

        let undo_lbl = format!("[Undo:{}]", self.editor.undo_stack.len());
        let redo_lbl = format!("[Redo:{}]", self.editor.redo_stack.len());
        let h_line = Line::from(vec![
            Span::styled(format!(" {} ", play_state), Style::default().fg(play_color).add_modifier(Modifier::BOLD)),
            Span::styled(format!(" {} / {}  ", format_timecode(cur_s), format_timecode(shown_total)), Style::default().fg(theme.accent).add_modifier(Modifier::BOLD)),
            Span::styled("│ A:", Style::default().fg(theme.text_dim)),
            Span::styled(format!("{} ", in_str), Style::default().fg(theme.primary)),
            Span::styled("B:", Style::default().fg(theme.text_dim)),
            Span::styled(format!("{} ", out_str), Style::default().fg(theme.primary)),
            Span::styled("Sel:", Style::default().fg(theme.text_dim)),
            Span::styled(format!("{} ", sel_str), Style::default().fg(theme.text)),
            Span::styled("Loop:", Style::default().fg(theme.text_dim)),
            Span::styled(format!("[{}]  ", loop_str), Style::default().fg(if self.editor.loop_preview { theme.success } else { theme.text_dim }).add_modifier(Modifier::BOLD)),
            Span::styled(format!("{} ", undo_lbl), Style::default().fg(if self.editor.undo_stack.is_empty() { theme.text_dim } else { theme.secondary })),
            Span::styled(redo_lbl.clone(), Style::default().fg(if self.editor.redo_stack.is_empty() { theme.text_dim } else { theme.secondary })),
        ]);
        f.render_widget(Paragraph::new(h_line), h_inner);

        // Undo/Redo exact hitboxes matching cumulative span widths
        let prefix_chars = format!(" {} ", play_state).chars().count()
            + format!(" {} / {}  ", format_timecode(cur_s), format_timecode(shown_total)).chars().count()
            + "│ A:".chars().count()
            + format!("{} ", in_str).chars().count()
            + "B:".chars().count()
            + format!("{} ", out_str).chars().count()
            + "Sel:".chars().count()
            + format!("{} ", sel_str).chars().count()
            + "Loop:".chars().count()
            + format!("[{}]  ", loop_str).chars().count();
        let undo_w = undo_lbl.chars().count() as u16;
        let redo_w = redo_lbl.chars().count() as u16;
        let undo_x = h_inner.x.saturating_add(prefix_chars as u16);
        let redo_x = undo_x.saturating_add(undo_w + 1);
        self.hitboxes.editor_btn_undo = Rect::new(undo_x, h_inner.y, undo_w, 1);
        self.hitboxes.editor_btn_redo = Rect::new(redo_x, h_inner.y, redo_w, 1);

        // 2. Waveform Timeline
        let wf_title = format!(
            " WAVEFORM TIMELINE (Zoom: {:.1}x · [+/-] Zoom · [</>] Pan · Click to Seek) ",
            self.editor.zoom
        );
        let wf_block = Block::default()
            .title(Span::styled(wf_title, Style::default().fg(theme.secondary).add_modifier(Modifier::BOLD)))
            .borders(Borders::ALL)
            .border_type(BorderType::Rounded)
            .border_style(Style::default().fg(theme.border));
        let wf_inner = wf_block.inner(chunks[1]);
        f.render_widget(wf_block, chunks[1]);
        self.hitboxes.editor_waveform_area = wf_inner;

        if !self.editor.has_buffer() {
            let empty = vec![
                Line::from(""),
                Line::from(Span::styled(
                    "   No audio track loaded into the Editor yet.",
                    Style::default().fg(theme.text).add_modifier(Modifier::BOLD),
                )),
                Line::from(vec![
                    Span::styled("   Go to ", Style::default().fg(theme.text_dim)),
                    Span::styled("[2] Library", Style::default().fg(theme.accent).add_modifier(Modifier::BOLD)),
                    Span::styled(", select a song, and press ", Style::default().fg(theme.text_dim)),
                    Span::styled("[C]", Style::default().fg(theme.secondary).add_modifier(Modifier::BOLD)),
                    Span::styled(" (or right-click → Send to Audio Editor).", Style::default().fg(theme.text_dim)),
                ]),
            ];
            f.render_widget(Paragraph::new(empty), wf_inner);
        } else {
            let width = wf_inner.width.max(4) as usize;
            let (r0, r1) = self.editor.visible_ratio_range();
            let total_frames = self.editor.samples.len().max(1);
            let span_ratio = (r1 - r0).max(1e-6);

            let t_start = format_timecode(r0 * dur_s);
            let t_end = format_timecode(r1 * dur_s);
            let t_mid = format_timecode(((r0 + r1) * 0.5) * dur_s);
            let pad = width.saturating_sub(t_start.len() + t_mid.len() + t_end.len());
            let ruler = format!(
                "{}{}{}{}{}",
                t_start,
                " ".repeat(pad / 2),
                t_mid,
                " ".repeat(pad.saturating_sub(pad / 2)),
                t_end
            );

            let play_ratio = if dur_s > 0.0 {
                (cur_s / dur_s).clamp(0.0, 1.0)
            } else {
                0.0
            };
            let play_col = if play_ratio >= r0 && play_ratio <= r1 {
                Some((((play_ratio - r0) / span_ratio) * (width.saturating_sub(1) as f32)).round() as usize)
            } else {
                None
            };

            let sel_cols = if self.editor.has_explicit_selection() {
                self.editor.selected_range().map(|(s, e)| {
                    let sr0 = s as f32 / total_frames as f32;
                    let er0 = e as f32 / total_frames as f32;
                    let c0 = (((sr0 - r0) / span_ratio) * width as f32).floor() as isize;
                    let c1 = (((er0 - r0) / span_ratio) * width as f32).ceil() as isize;
                    (c0, c1)
                })
            } else {
                None
            };

            let peaks = self.editor.waveform_peaks(width).to_vec();
            let wf_rows = wf_inner.height.saturating_sub(3).clamp(1, 7) as usize;
            let blocks = ['▁', '▂', '▃', '▄', '▅', '▆', '▇', '█'];

            let mut lines = Vec::with_capacity(wf_rows + 3);
            lines.push(Line::from(Span::styled(ruler, Style::default().fg(theme.text_dim))));

            for r in (0..wf_rows).rev() {
                let low_thresh = r as f32 / wf_rows as f32;
                let high_thresh = (r + 1) as f32 / wf_rows as f32;
                let mut spans = Vec::with_capacity(width);
                for (c, &amp) in peaks.iter().enumerate() {
                    let is_play = play_col == Some(c);
                    let in_sel = sel_cols
                        .map(|(a, b)| (c as isize) >= a && (c as isize) < b)
                        .unwrap_or(false);

                    let ch = if is_play {
                        '│'
                    } else if amp >= high_thresh {
                        '█'
                    } else if amp > low_thresh {
                        let frac = ((amp - low_thresh) / (high_thresh - low_thresh)).clamp(0.0, 1.0);
                        blocks[(frac * 7.0).round() as usize]
                    } else if r == 0 {
                        '▁'
                    } else {
                        ' '
                    };

                    let style = if is_play {
                        Style::default().fg(theme.warning).add_modifier(Modifier::BOLD)
                    } else if in_sel {
                        Style::default().fg(theme.accent).add_modifier(Modifier::BOLD)
                    } else {
                        Style::default().fg(theme.primary)
                    };
                    spans.push(Span::styled(ch.to_string(), style));
                }
                lines.push(Line::from(spans));
            }

            // Selection marker ribbon below waveform
            let mut marker_chars = vec![' '; width];
            if let Some((a, b)) = sel_cols {
                let start = a.clamp(0, width.saturating_sub(1) as isize) as usize;
                let end = b.clamp(0, width as isize) as usize;
                for c in start..end.min(width) {
                    marker_chars[c] = '═';
                }
                if a >= 0 && (a as usize) < width {
                    marker_chars[a as usize] = 'A';
                }
                if b > 0 && ((b - 1) as usize) < width {
                    marker_chars[(b - 1) as usize] = 'B';
                }
            }
            lines.push(Line::from(Span::styled(
                marker_chars.into_iter().collect::<String>(),
                Style::default().fg(theme.accent),
            )));

            let hint = if self.editor.has_explicit_selection() {
                format!(
                    " SELECTED [A..B]: {} — [T] Trim  [D] Cut Out  [L] Loop Preview  [O] Bake {}x Loop",
                    sel_str, self.editor.loop_repeat_count
                )
            } else {
                " Press [A] Set In-Point · [B] Set Out-Point · [Space] Play/Pause · [←/→] Seek ±5s".to_string()
            };
            lines.push(Line::from(Span::styled(hint, Style::default().fg(theme.text_dim))));

            f.render_widget(Paragraph::new(lines), wf_inner);
        }

        // 3. Bottom Dual Panel: Edit Operations | Merge Sequence
        let bottom = Layout::default()
            .direction(Direction::Horizontal)
            .constraints([
                Constraint::Percentage(46),
                Constraint::Percentage(54),
            ])
            .split(chunks[2]);

        let ops_block = Block::default()
            .title(Span::styled(" Edit Operations ", Style::default().fg(theme.primary).add_modifier(Modifier::BOLD)))
            .borders(Borders::ALL)
            .border_type(BorderType::Rounded)
            .border_style(Style::default().fg(theme.border));
        let ops_inner = ops_block.inner(bottom[0]);
        f.render_widget(ops_block, bottom[0]);

        let loop_bake_lbl = format!("[O] Loop {}x", self.editor.loop_repeat_count);
        let ops_lines = vec![
            Line::from(vec![
                Span::styled(" [A] Set In-Point    ", Style::default().fg(theme.secondary).add_modifier(Modifier::BOLD)),
                Span::styled("[B] Set Out-Point", Style::default().fg(theme.secondary).add_modifier(Modifier::BOLD)),
            ]),
            Line::from(vec![
                Span::styled(" [T] Trim (Keep)     ", Style::default().fg(theme.accent).add_modifier(Modifier::BOLD)),
                Span::styled("[D] Cut Out (Del)", Style::default().fg(theme.error).add_modifier(Modifier::BOLD)),
            ]),
            Line::from(vec![
                Span::styled(" [L] Loop A-B        ", Style::default().fg(theme.primary).add_modifier(Modifier::BOLD)),
                Span::styled(format!("{}  ([P] xN)", loop_bake_lbl), Style::default().fg(theme.primary).add_modifier(Modifier::BOLD)),
            ]),
            Line::from(vec![
                Span::styled(format!(" [F] Fade {:.1}s      ", self.editor.fade_secs), Style::default().fg(theme.text)),
                Span::styled("[N] Normalize -1dB", Style::default().fg(theme.text)),
            ]),
            Line::from(vec![
                Span::styled(" [X] Export Edited Track (+ Optional EQ)", Style::default().fg(theme.success).add_modifier(Modifier::BOLD)),
            ]),
        ];
        f.render_widget(Paragraph::new(ops_lines), ops_inner);

        // Assign compact clickable hitboxes for the edit operation rows
        let half_w = ops_inner.width / 2;
        if ops_inner.height >= 5 {
            self.hitboxes.editor_btn_in = Rect::new(ops_inner.x, ops_inner.y, half_w, 1);
            self.hitboxes.editor_btn_out = Rect::new(ops_inner.x + half_w, ops_inner.y, half_w, 1);
            self.hitboxes.editor_btn_trim = Rect::new(ops_inner.x, ops_inner.y + 1, half_w, 1);
            self.hitboxes.editor_btn_cut = Rect::new(ops_inner.x + half_w, ops_inner.y + 1, half_w, 1);
            self.hitboxes.editor_btn_loop_preview = Rect::new(ops_inner.x, ops_inner.y + 2, half_w, 1);
            self.hitboxes.editor_btn_loop_bake = Rect::new(ops_inner.x + half_w, ops_inner.y + 2, half_w, 1);
            self.hitboxes.editor_btn_fade = Rect::new(ops_inner.x, ops_inner.y + 3, half_w, 1);
            self.hitboxes.editor_btn_norm = Rect::new(ops_inner.x + half_w, ops_inner.y + 3, half_w, 1);
            self.hitboxes.editor_btn_export = Rect::new(ops_inner.x, ops_inner.y + 4, ops_inner.width, 1);
        }

        // Merge Sequence Panel
        let trans_label = self.editor.merge_transition.label();
        let merge_title = format!(
            " Merge Queue ({}) · [G] {} ",
            self.editor.merge_queue.len(),
            trans_label
        );
        let merge_block = Block::default()
            .title(Span::styled(merge_title, Style::default().fg(theme.secondary).add_modifier(Modifier::BOLD)))
            .borders(Borders::ALL)
            .border_type(BorderType::Rounded)
            .border_style(Style::default().fg(theme.border));
        let merge_inner = merge_block.inner(bottom[1]);
        f.render_widget(merge_block, bottom[1]);
        self.hitboxes.editor_transition_btn = Rect::new(
            bottom[1].x + bottom[1].width.saturating_sub(20),
            bottom[1].y,
            19,
            1,
        );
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
                let dur = format!("{:02}:{:02}", (entry.duration_secs as u64) / 60, (entry.duration_secs as u64) % 60);
                let title_w = row_w.saturating_sub(14).max(8);
                let text = format!("{}{}. {:<w$} {}", pfx, i + 1, safe_truncate(&entry.title, title_w), dur, w = title_w);
                let style = if is_sel {
                    Style::default().fg(theme.accent).add_modifier(Modifier::BOLD)
                } else {
                    Style::default().fg(theme.text)
                };
                merge_lines.push(Line::from(Span::styled(text, style)));
                let ry = merge_inner.y + i as u16;
                self.hitboxes.editor_merge_rows.push((Rect::new(merge_inner.x, ry, merge_inner.width, 1), i));
            }
            let est = self.editor.estimated_merge_duration();
            let est_str = format!("{:02}:{:02}", (est as u64) / 60, (est as u64) % 60);
            merge_lines.push(Line::from(Span::styled(
                format!(" Est. Combined: {} ({})", est_str, trans_label),
                Style::default().fg(theme.primary),
            )));
            merge_lines.push(Line::from(Span::styled(
                " [M] Bake Merge · [G] Transition · [Del] Remove",
                Style::default().fg(theme.success).add_modifier(Modifier::BOLD),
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

    pub(super) fn render_export_modal(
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
                Style::default().fg(theme.accent).add_modifier(Modifier::BOLD)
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
                Span::styled(safe_truncate(&self.export_modal.source_label, mw.saturating_sub(16) as usize), Style::default().fg(theme.primary).add_modifier(Modifier::BOLD)),
            ]),
            Line::from(""),
            Line::from(vec![
                Span::styled(" Filename: ", hl(0)),
                Span::styled(
                    if is_batch {
                        "(batch keeps track names)".to_string()
                    } else {
                        format!("[ {}{} ]", safe_truncate(&self.export_modal.filename, mw.saturating_sub(24) as usize), if focus == 0 { "_" } else { "" })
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
                Span::styled(format!("[ {}   ◀/▶ ]", self.export_modal.format.label()), hl(2)),
            ]),
            Line::from(""),
            Line::from(Span::styled(" Processing Pipeline:", Style::default().fg(theme.secondary).add_modifier(Modifier::BOLD))),
            Line::from(Span::styled(
                format!("  {} Bake Active 10-Band EQ Lab Curve (+ HPF / Air Boost)", chk(self.export_modal.apply_eq)),
                hl(3),
            )),
            Line::from(Span::styled(
                format!("  {} Lossless Spectral Restoration (for lossy MP3 sources)", chk(self.export_modal.apply_restoration)),
                hl(4),
            )),
            Line::from(Span::styled(
                format!("  {} True-Peak Brickwall Limiter (-1.0 dBFS anti-clipping)", chk(self.export_modal.apply_limiter)),
                hl(5),
            )),
            Line::from(Span::styled(
                format!("  {} Preserve Metadata Tags & Cover Art", chk(self.export_modal.preserve_tags)),
                hl(6),
            )),
            Line::from(""),
        ];

        if self.export_modal.is_exporting {
            lines.push(Line::from(Span::styled(
                format!(" ⏳ {}", if self.export_modal.progress_msg.is_empty() { "Exporting audio..." } else { &self.export_modal.progress_msg }),
                Style::default().fg(theme.warning).add_modifier(Modifier::BOLD),
            )));
        } else {
            let btn_row = Line::from(vec![
                Span::styled(
                    " [ Export Now (Enter) ] ",
                    if focus == 7 {
                        Style::default().fg(theme.success).add_modifier(Modifier::BOLD)
                    } else {
                        Style::default().fg(theme.primary).add_modifier(Modifier::BOLD)
                    },
                ),
                Span::raw("      "),
                Span::styled(" [ Cancel (Esc) ] ", Style::default().fg(theme.text_dim)),
            ]);
            lines.push(btn_row);
            let btn_y = inner.y + (lines.len().saturating_sub(1) as u16).min(inner.height.saturating_sub(1));
            let cx = inner.x + inner.width / 2;
            self.hitboxes.export_confirm_btn = Rect::new(inner.x, btn_y, cx.saturating_sub(inner.x), 1);
            self.hitboxes.export_cancel_btn = Rect::new(cx, btn_y, inner.x + inner.width - cx, 1);
        }

        f.render_widget(Paragraph::new(lines).alignment(Alignment::Left), inner);
    }
}
