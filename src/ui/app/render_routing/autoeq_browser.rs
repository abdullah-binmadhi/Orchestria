//! Panel renderer for Tab [4] Presets & Gear browser and AutoEQ library.

use ratatui::layout::{Constraint, Direction, Layout, Rect};
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, BorderType, Borders, List, ListItem, Paragraph};

use super::super::render_header::truncate_text;
use super::super::{App, FREQS_10_BAND};

impl App {
    pub(crate) fn render_autoeq_browser(
        &mut self,
        f: &mut ratatui::Frame,
        area: Rect,
        available: Rect,
    ) {
        let v_chunks = Layout::default()
            .direction(Direction::Vertical)
            .constraints([Constraint::Length(3), Constraint::Min(0)])
            .split(area);

        // Top Banner: Intuitive Active Gear Dropdown + Calibrate New Button
        let block = Block::default()
            .borders(Borders::ALL)
            .border_type(BorderType::Rounded)
            .title(" [4] PRESETS & GEAR ")
            .border_style(Style::default().fg(self.theme.primary));
        let inner = block.inner(v_chunks[0]);
        f.render_widget(block, v_chunks[0]);

        let prefix = " ACTIVE GEAR: ";
        let arrow = if self.gear_dropdown_open {
            "▴"
        } else {
            "▾"
        };
        let new_lbl = "[ + Calibrate New (G) ]";
        let max_pill_w = inner
            .width
            .saturating_sub((prefix.chars().count() + new_lbl.chars().count() + 4) as u16)
            .max(18) as usize;
        let short_meta = format!(
            "{} · {}",
            self.gear_profile.form_factor_label(),
            self.gear_profile.tonal_label()
        );
        let full_pill_text = format!(" {} ({}) {} ", self.gear_profile.name, short_meta, arrow);
        let pill_text = if full_pill_text.chars().count() > max_pill_w {
            let cut: String = self
                .gear_profile
                .name
                .chars()
                .take(max_pill_w.saturating_sub(6))
                .collect();
            format!(" {}... {} ", cut, arrow)
        } else {
            full_pill_text
        };
        let pill_display = format!("[{}]", pill_text.trim());

        let px = inner.x + prefix.chars().count() as u16;
        let pw = pill_display.chars().count() as u16;
        self.system_eq_hitboxes.autoeq_gear_btn = Rect::new(px, inner.y, pw, 1);

        let nx =
            (px + pw + 2).min(inner.x + inner.width.saturating_sub(new_lbl.chars().count() as u16));
        let nw = new_lbl.chars().count() as u16;
        self.system_eq_hitboxes.autoeq_gear_new_btn = if nx + nw <= inner.x + inner.width {
            Rect::new(nx, inner.y, nw, 1)
        } else {
            Rect::default()
        };

        let banner_line = Line::from(vec![
            Span::styled(
                prefix,
                Style::default()
                    .fg(self.theme.secondary)
                    .add_modifier(Modifier::BOLD),
            ),
            Span::styled(
                pill_display,
                Style::default()
                    .fg(self.theme.accent)
                    .add_modifier(Modifier::BOLD),
            ),
            Span::raw("  "),
            Span::styled(
                new_lbl,
                Style::default()
                    .fg(self.theme.warning)
                    .add_modifier(Modifier::BOLD),
            ),
        ]);
        f.render_widget(Paragraph::new(banner_line), inner);

        // Unified Presets Browser
        self.render_autoeq_presets_browser(f, v_chunks[1]);

        // Render saved-gear dropdown overlay on top when open
        if self.gear_dropdown_open {
            self.render_gear_dropdown(f, available);
        } else {
            self.system_eq_hitboxes.gear_dropdown_area = Rect::default();
            self.system_eq_hitboxes.gear_dropdown_rows.clear();
            self.system_eq_hitboxes.gear_dropdown_new_row = Rect::default();
        }
    }

    fn render_gear_dropdown(&mut self, f: &mut ratatui::Frame, tab_area: Rect) {
        self.system_eq_hitboxes.gear_dropdown_rows.clear();
        self.system_eq_hitboxes.gear_dropdown_new_row = Rect::default();

        let anchor = self.system_eq_hitboxes.autoeq_gear_btn;
        let max_rows = (tab_area.height.saturating_sub(7) as usize).clamp(3, 10);
        let visible_gears = self.gear_library.gears.len().min(max_rows);
        let popup_w = tab_area.width.saturating_sub(4).clamp(50, 68);
        let popup_h = (visible_gears as u16) + 4; // border(2) + sep(1) + "+ Calibrate New"(1)
        let popup_x = anchor
            .x
            .min(tab_area.x + tab_area.width.saturating_sub(popup_w));
        let popup_y = (anchor.y + 2).min(tab_area.y + tab_area.height.saturating_sub(popup_h));
        let popup = Rect::new(popup_x, popup_y, popup_w, popup_h);
        self.system_eq_hitboxes.gear_dropdown_area = popup;

        f.render_widget(ratatui::widgets::Clear, popup);
        let block = Block::default()
            .title(" Saved Audio Gear ")
            .borders(Borders::ALL)
            .border_type(BorderType::Rounded)
            .border_style(Style::default().fg(self.theme.accent));
        let inner = block.inner(popup);
        f.render_widget(block, popup);

        let mut y = inner.y;
        let active_id = self.gear_library.active_gear_id.as_deref().unwrap_or("");
        for (idx, gear) in self.gear_library.gears.iter().take(max_rows).enumerate() {
            if y >= inner.y + inner.height.saturating_sub(2) {
                break;
            }
            let is_active = gear.id == active_id;
            let is_sel = idx == self.gear_dropdown_idx;
            let row_w = inner.width;
            let del_w = 5u16; // "[Del]"
            let edit_w = 6u16; // "[Edit]"
            let actions_start = inner.x + row_w.saturating_sub(edit_w + 1 + del_w + 1);
            let edit_rect = Rect::new(actions_start, y, edit_w, 1);
            let del_rect = Rect::new(actions_start + edit_w + 1, y, del_w, 1);
            let sel_rect = Rect::new(inner.x, y, actions_start.saturating_sub(inner.x), 1);
            self.system_eq_hitboxes.gear_dropdown_rows.push((
                gear.id.clone(),
                sel_rect,
                edit_rect,
                del_rect,
            ));

            let marker = if is_active { "● " } else { "  " };
            let ptr = if is_sel { "▸" } else { " " };
            let name_w = (sel_rect.width as usize).saturating_sub(22).clamp(10, 26);
            let meta = format!("{} · {}", gear.form_factor_label(), gear.tonal_label());
            let name_style = if is_sel {
                Style::default()
                    .fg(self.theme.accent)
                    .add_modifier(Modifier::BOLD)
            } else if is_active {
                Style::default()
                    .fg(self.theme.success)
                    .add_modifier(Modifier::BOLD)
            } else {
                Style::default().fg(self.theme.text)
            };
            let line = Line::from(vec![
                Span::styled(ptr, name_style),
                Span::styled(marker, Style::default().fg(self.theme.success)),
                Span::styled(
                    format!(
                        "{:<width$}",
                        truncate_text(&gear.name, name_w),
                        width = name_w
                    ),
                    name_style,
                ),
                Span::styled(
                    format!(" {}", truncate_text(&meta, 18)),
                    Style::default().fg(self.theme.text_dim),
                ),
            ]);
            f.render_widget(Paragraph::new(line), sel_rect);
            f.render_widget(
                Paragraph::new(Span::styled(
                    "[Edit]",
                    Style::default().fg(self.theme.primary),
                )),
                edit_rect,
            );
            f.render_widget(
                Paragraph::new(Span::styled("[Del]", Style::default().fg(self.theme.error))),
                del_rect,
            );
            y += 1;
        }

        // Divider + "+ Calibrate New Gear" footer row
        if y < inner.y + inner.height {
            let sep = "─".repeat(inner.width as usize);
            f.render_widget(
                Paragraph::new(Span::styled(sep, Style::default().fg(self.theme.border))),
                Rect::new(inner.x, y, inner.width, 1),
            );
            y += 1;
        }
        if y < inner.y + inner.height {
            let new_rect = Rect::new(inner.x, y, inner.width, 1);
            self.system_eq_hitboxes.gear_dropdown_new_row = new_rect;
            f.render_widget(
                Paragraph::new(Span::styled(
                    "  + Calibrate New Gear  (Enter select · E edit · D del · Esc close)",
                    Style::default().fg(self.theme.warning),
                )),
                new_rect,
            );
        }
    }

    fn render_autoeq_presets_browser(&mut self, f: &mut ratatui::Frame, area: Rect) {
        let block = Block::default()
            .title(format!(" AUDIOPHILE MOOD & MASTERING PRESETS ({}) [Tab: Headphone DB | G: Acoustic Gear Wizard] ", self.mastering_presets.len()))
            .borders(Borders::ALL)
            .border_style(Style::default().fg(self.theme.border));
        let inner = block.inner(area);
        f.render_widget(block, area);

        let h_chunks = Layout::default()
            .direction(Direction::Horizontal)
            .constraints([Constraint::Percentage(42), Constraint::Percentage(58)])
            .split(inner);

        // LEFT PANE: 20 Presets List
        let list_block = Block::default()
            .title(format!(
                " PRESET LIBRARY ({}) [Up/Down: Select | Enter: Apply] ",
                self.mastering_presets.len()
            ))
            .borders(Borders::ALL)
            .border_style(Style::default().fg(self.theme.border));
        let list_inner = list_block.inner(h_chunks[0]);
        self.system_eq_hitboxes.autoeq_preset_list = list_inner;
        f.render_widget(list_block, h_chunks[0]);

        let col_w = h_chunks[0].width as usize;
        let items: Vec<ListItem> = self
            .mastering_presets
            .iter()
            .enumerate()
            .map(|(i, p)| {
                let is_sel = i == self.selected_mastering_preset_idx;
                let is_act = i == self.active_mastering_preset_idx;
                let sel_marker = if is_sel { "▸" } else { " " };
                let act_marker = if is_act { "[●]" } else { "   " };
                let clean_name = p
                    .name
                    .trim_start_matches(|c: char| c.is_ascii_digit() || c == '.' || c == ' ');
                let clean_chars: Vec<char> = clean_name.chars().collect();
                let max_name_len = col_w.saturating_sub(10);
                let display_name = if clean_chars.len() > max_name_len && max_name_len > 3 {
                    let prefix: String = clean_chars.into_iter().take(max_name_len - 2).collect();
                    format!("{}..", prefix)
                } else {
                    clean_name.to_string()
                };
                let text = format!(
                    "{} {} {:>2}. {}",
                    sel_marker,
                    act_marker,
                    i + 1,
                    display_name
                );
                let style = if is_sel {
                    Style::default()
                        .fg(self.theme.accent)
                        .add_modifier(Modifier::BOLD)
                } else if is_act {
                    Style::default()
                        .fg(self.theme.success)
                        .add_modifier(Modifier::BOLD)
                } else {
                    Style::default().fg(self.theme.text)
                };
                ListItem::new(text).style(style)
            })
            .collect();

        let list = List::new(items)
            .highlight_style(
                Style::default()
                    .fg(self.theme.accent)
                    .add_modifier(Modifier::BOLD),
            )
            .highlight_symbol("");

        self.mastering_preset_list_state
            .select(Some(self.selected_mastering_preset_idx));
        f.render_stateful_widget(list, list_inner, &mut self.mastering_preset_list_state);

        // RIGHT COLUMN: Traditional Frequency Response Plot (Top) and DSP Rack + Gear Profiling (Bottom)
        let right_chunks = Layout::default()
            .direction(Direction::Vertical)
            .constraints([Constraint::Percentage(52), Constraint::Percentage(48)])
            .split(h_chunks[1]);

        let sel_preset = &self.mastering_presets[self.selected_mastering_preset_idx];

        // TOP RIGHT: Traditional 2D Frequency Response Cartesian Plot
        let eq_block = Block::default()
            .title(" EQ Frequency Curve ")
            .borders(Borders::ALL)
            .border_style(Style::default().fg(self.theme.border));
        self.system_eq_hitboxes.autoeq_graph_area = right_chunks[0];
        let eq_inner = eq_block.inner(right_chunks[0]);
        f.render_widget(eq_block, right_chunks[0]);

        // Evaluate 10-band peaking filters across 20Hz - 20kHz
        let eval_10_band = |freq: f32| -> f32 {
            let mut sum_db = 0.0f32;
            for (band_idx, &f0) in FREQS_10_BAND.iter().enumerate() {
                let g = sel_preset.eq_10_band[band_idx];
                if g.abs() > 0.01 {
                    let octaves = (freq / f0).log2().abs();
                    let bw = 1.0 / 1.414;
                    if octaves < bw * 2.5 {
                        sum_db +=
                            g * (-(octaves * octaves) / (2.0 * (bw * 0.5) * (bw * 0.5))).exp();
                    }
                }
            }
            sum_db
        };

        let total_w = eq_inner.width as usize;
        let total_h = eq_inner.height as usize;
        let axis_w = 7;
        let graph_w = total_w.saturating_sub(axis_w).max(10);
        let graph_h = total_h.saturating_sub(4).max(4);

        let mut freqs: Vec<f32> = Vec::with_capacity(graph_w);
        for col in 0..graph_w {
            let ratio = if graph_w > 1 {
                col as f32 / (graph_w - 1) as f32
            } else {
                0.5
            };
            freqs.push(20.0 * (1000.0_f32).powf(ratio));
        }
        let sub_w = graph_w * 2;
        let sub_h = graph_h * 4;
        let min_db = -12.0f32;
        let max_db = 12.0f32;

        let mut sub_ys = Vec::with_capacity(sub_w);
        let mut sub_gains = Vec::with_capacity(sub_w);
        for sx in 0..sub_w {
            let ratio = if sub_w > 1 {
                sx as f32 / (sub_w - 1) as f32
            } else {
                0.5
            };
            let f = 20.0 * (1000.0_f32).powf(ratio);
            let g = eval_10_band(f).clamp(min_db, max_db);
            let sy = ((max_db - g) / (max_db - min_db) * (sub_h - 1) as f32).round() as i32;
            let clamped_sy = sy.clamp(0, (sub_h - 1) as i32) as usize;
            sub_ys.push(clamped_sy);
            sub_gains.push(g);
        }

        // 2x4 Braille Dot Matrix Canvas
        let mut cell_masks = vec![vec![0u8; graph_w]; graph_h];
        let mut cell_gains = vec![vec![0.0f32; graph_w]; graph_h];

        let set_dot =
            |masks: &mut Vec<Vec<u8>>, gains: &mut Vec<Vec<f32>>, x: usize, y: usize, gain: f32| {
                let col = x / 2;
                let row = y / 4;
                let sub_col = x % 2;
                let sub_row = y % 4;
                if col < graph_w && row < graph_h {
                    let bit = match (sub_col, sub_row) {
                        (0, 0) => 0x01,
                        (0, 1) => 0x02,
                        (0, 2) => 0x04,
                        (0, 3) => 0x40,
                        (1, 0) => 0x08,
                        (1, 1) => 0x10,
                        (1, 2) => 0x20,
                        (1, 3) => 0x80,
                        _ => 0,
                    };
                    masks[row][col] |= bit;
                    gains[row][col] = gain;
                }
            };

        // Plot continuous vector line with vertical interpolation
        for sx in 0..sub_w {
            let curr_y = sub_ys[sx];
            let curr_g = sub_gains[sx];
            if sx == 0 {
                set_dot(&mut cell_masks, &mut cell_gains, sx, curr_y, curr_g);
            } else {
                let prev_y = sub_ys[sx - 1];
                let y_start = prev_y.min(curr_y);
                let y_end = prev_y.max(curr_y);
                for y in y_start..=y_end {
                    let col_idx =
                        if (y as i32 - prev_y as i32).abs() < (y as i32 - curr_y as i32).abs() {
                            sx - 1
                        } else {
                            sx
                        };
                    set_dot(&mut cell_masks, &mut cell_gains, col_idx, y, curr_g);
                }
            }
        }

        let mut plot_lines = Vec::new();

        // 1. Header Line showing selected preset clean name and gain values
        let clean_preset_name = sel_preset
            .name
            .trim_start_matches(|c: char| c.is_ascii_digit() || c == '.' || c == ' ');
        let full_header_text = format!(
            "Profile: {} | Target: {}",
            clean_preset_name, sel_preset.target
        );
        let avail_w = eq_inner.width.saturating_sub(2) as usize;

        if full_header_text.chars().count() + 2 <= avail_w {
            plot_lines.push(Line::from(vec![
                Span::styled(
                    " Profile: ",
                    Style::default()
                        .fg(self.theme.secondary)
                        .add_modifier(Modifier::BOLD),
                ),
                Span::styled(
                    clean_preset_name,
                    Style::default()
                        .fg(self.theme.primary)
                        .add_modifier(Modifier::BOLD),
                ),
                Span::styled(
                    " | Target: ",
                    Style::default()
                        .fg(self.theme.secondary)
                        .add_modifier(Modifier::BOLD),
                ),
                Span::styled(
                    sel_preset.target.as_ref(),
                    Style::default().fg(self.theme.accent),
                ),
            ]));
        } else {
            // Stock market running tape ticker
            let now_ms = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_millis() as u64)
                .unwrap_or(0);
            let tape_content = format!(
                "Profile: {}   |   Target: {}    +++    ",
                clean_preset_name, sel_preset.target
            );
            let chars: Vec<char> = tape_content.chars().collect();
            let tape_len = chars.len();
            let window_w = avail_w.saturating_sub(10).max(10);
            let step = (now_ms / 200) as usize;
            let offset = step % tape_len;
            let mut window = String::with_capacity(window_w);
            for i in 0..window_w {
                window.push(chars[(offset + i) % tape_len]);
            }
            plot_lines.push(Line::from(vec![
                Span::styled(
                    " [TAPE] ",
                    Style::default()
                        .fg(self.theme.warning)
                        .add_modifier(Modifier::BOLD),
                ),
                Span::styled(
                    window,
                    Style::default()
                        .fg(self.theme.primary)
                        .add_modifier(Modifier::BOLD),
                ),
            ]));
        }

        let zero_r = ((max_db - 0.0) / (max_db - min_db) * (graph_h - 1) as f32).round() as usize;

        // 2. Multi-Row Cartesian Graph with Braille Vector Line
        for r in 0..graph_h {
            let db_val = max_db - (r as f32 / (graph_h - 1) as f32) * (max_db - min_db);
            let label = if (db_val - 12.0).abs() < 1.0 {
                "+12dB|"
            } else if (db_val - 6.0).abs() < 1.0 {
                " +6dB|"
            } else if db_val.abs() < 1.0 {
                "  0dB|"
            } else if (db_val - (-6.0)).abs() < 1.0 {
                " -6dB|"
            } else if (db_val - (-12.0)).abs() < 1.0 {
                "-12dB|"
            } else {
                "     |"
            };

            let mut spans = vec![Span::styled(
                label,
                Style::default().fg(self.theme.text_dim),
            )];

            for c in 0..graph_w {
                let mask = cell_masks[r][c];
                if mask > 0 {
                    let ch = char::from_u32(0x2800 + mask as u32).unwrap_or('·');
                    let g = cell_gains[r][c];
                    let style = if g > 0.05 {
                        Style::default()
                            .fg(self.theme.primary)
                            .add_modifier(Modifier::BOLD)
                    } else if g < -0.05 {
                        Style::default()
                            .fg(self.theme.accent)
                            .add_modifier(Modifier::BOLD)
                    } else {
                        Style::default().fg(self.theme.secondary)
                    };
                    spans.push(Span::styled(ch.to_string(), style));
                } else if r == zero_r {
                    spans.push(Span::styled("·", Style::default().fg(self.theme.surface)));
                } else {
                    spans.push(Span::styled(" ", Style::default()));
                }
            }
            plot_lines.push(Line::from(spans));
        }

        // 3. Frequency X-axis line: +──────────────
        let axis_chars = vec!['─'; graph_w];
        let mut spans_axis = vec![Span::styled(
            "     +",
            Style::default().fg(self.theme.text_dim),
        )];
        let axis_str: String = axis_chars.into_iter().collect();
        spans_axis.push(Span::styled(
            axis_str,
            Style::default().fg(self.theme.text_dim),
        ));
        plot_lines.push(Line::from(spans_axis));

        // 4. Logarithmic frequency text markers
        let markers: [(f32, &str); 10] = [
            (20.0, "20Hz"),
            (50.0, "50"),
            (100.0, "100"),
            (250.0, "250"),
            (500.0, "500"),
            (1000.0, "1kHz"),
            (2000.0, "2k"),
            (4000.0, "4k"),
            (8000.0, "8k"),
            (20000.0, "20kHz"),
        ];

        let mut label_chars = vec![' '; graph_w];
        let mut last_end = 0;
        for (target_f, text) in markers {
            let best_col = freqs
                .iter()
                .enumerate()
                .min_by(|(_, a), (_, b)| {
                    ((*a - target_f).abs())
                        .partial_cmp(&((*b - target_f).abs()))
                        .unwrap_or(std::cmp::Ordering::Equal)
                })
                .map(|(i, _)| i)
                .unwrap_or(0);

            let pos = best_col.saturating_sub(text.len() / 2);
            if pos >= last_end && pos + text.len() <= graph_w {
                for (j, c) in text.chars().enumerate() {
                    label_chars[pos + j] = c;
                }
                last_end = pos + text.len() + 1;
            }
        }
        let f_label_str: String = label_chars.into_iter().collect();
        plot_lines.push(Line::from(vec![
            Span::styled("      ", Style::default().fg(self.theme.text_dim)),
            Span::styled(f_label_str, Style::default().fg(self.theme.accent)),
        ]));

        let p_plot = Paragraph::new(plot_lines);
        f.render_widget(p_plot, eq_inner);

        // BOTTOM RIGHT: DSP Enhancer Modules & Acoustic Gear Profile
        let dsp_block = Block::default()
            .title(" DSP MODULES & ACOUSTIC GEAR PROFILE ")
            .borders(Borders::ALL)
            .border_style(Style::default().fg(self.theme.border));
        let dsp_inner = dsp_block.inner(right_chunks[1]);
        f.render_widget(dsp_block, right_chunks[1]);

        let dsp_lines = vec![
            Line::from(vec![
                Span::styled(
                    " Profile Intent: ",
                    Style::default()
                        .fg(self.theme.secondary)
                        .add_modifier(Modifier::BOLD),
                ),
                Span::styled(
                    sel_preset.description.as_ref(),
                    Style::default().fg(self.theme.text),
                ),
            ]),
            Line::from(vec![
                Span::styled(
                    " Target Gear:    ",
                    Style::default()
                        .fg(self.theme.secondary)
                        .add_modifier(Modifier::BOLD),
                ),
                Span::styled(
                    sel_preset.target.as_ref(),
                    Style::default().fg(self.theme.accent),
                ),
            ]),
            Line::from(""),
            Line::from(vec![Span::styled(
                " [DSP Rack Configuration]",
                Style::default()
                    .fg(self.theme.primary)
                    .add_modifier(Modifier::BOLD),
            )]),
            Line::from(vec![
                Span::styled(
                    "   * Soundstage Aperture: ",
                    Style::default().fg(self.theme.text_dim),
                ),
                Span::styled(
                    format!("{:.2}x width", sel_preset.spatial_width),
                    Style::default().fg(self.theme.text),
                ),
                Span::styled(
                    "   * Class-A Tube Warmth: ",
                    Style::default().fg(self.theme.text_dim),
                ),
                Span::styled(
                    format!("{:.2} drive", sel_preset.tube_warmth),
                    Style::default().fg(self.theme.text),
                ),
            ]),
            Line::from(vec![
                Span::styled(
                    "   * Bass Punch: ",
                    Style::default().fg(self.theme.text_dim),
                ),
                Span::styled(
                    format!("+{}dB", sel_preset.bass_punch_db),
                    Style::default().fg(self.theme.text),
                ),
                Span::styled(
                    "   * Air Clarity: ",
                    Style::default().fg(self.theme.text_dim),
                ),
                Span::styled(
                    format!("+{}dB", sel_preset.air_clarity_db),
                    Style::default().fg(self.theme.text),
                ),
            ]),
            Line::from(vec![
                Span::styled(
                    "   * 1/2-Inch Master Tape: ",
                    Style::default().fg(self.theme.text_dim),
                ),
                Span::styled(
                    if sel_preset.tape_emulation {
                        format!("Active ({:.1}x drive)", sel_preset.tape_drive)
                    } else {
                        "Bypassed".to_string()
                    },
                    Style::default().fg(self.theme.text),
                ),
                Span::styled(
                    "   * Mono Sub-Bass: ",
                    Style::default().fg(self.theme.text_dim),
                ),
                Span::styled(
                    if sel_preset.mono_bass {
                        format!("Active (<{}Hz)", sel_preset.mono_bass_freq)
                    } else {
                        "Stereo Wide".to_string()
                    },
                    Style::default().fg(self.theme.text),
                ),
            ]),
            Line::from(""),
            Line::from(vec![
                Span::styled(
                    " [Active Gear Acoustic Calibration]",
                    Style::default()
                        .fg(self.theme.accent)
                        .add_modifier(Modifier::BOLD),
                ),
                Span::styled(
                    format!("  \"{}\"", self.gear_profile.name),
                    Style::default()
                        .fg(self.theme.primary)
                        .add_modifier(Modifier::BOLD),
                ),
            ]),
            Line::from(vec![
                Span::styled(
                    "   * Transducer: ",
                    Style::default().fg(self.theme.text_dim),
                ),
                Span::styled(
                    format!(
                        "{} ({})",
                        self.gear_profile.form_factor_label(),
                        self.gear_profile.enclosure_label()
                    ),
                    Style::default().fg(self.theme.text),
                ),
                Span::styled("   * Drivers: ", Style::default().fg(self.theme.text_dim)),
                Span::styled(
                    self.gear_profile.driver_summary(),
                    Style::default().fg(self.theme.text),
                ),
            ]),
            Line::from(vec![
                Span::styled("   * Coupling: ", Style::default().fg(self.theme.text_dim)),
                Span::styled(
                    format!("{:?}", self.gear_profile.coupling),
                    Style::default().fg(self.theme.text),
                ),
                Span::styled(
                    "   * Innate Balance: ",
                    Style::default().fg(self.theme.text_dim),
                ),
                Span::styled(
                    self.gear_profile.tonal_label(),
                    Style::default().fg(self.theme.text),
                ),
                Span::styled(
                    "   * Source Amp: ",
                    Style::default().fg(self.theme.text_dim),
                ),
                Span::styled(
                    format!("{:?}", self.gear_profile.source_amp),
                    Style::default().fg(self.theme.text),
                ),
            ]),
            Line::from(""),
            Line::from(vec![Span::styled(
                " [Enter] Apply Preset & Retune DSP  [G] Calibrate & Rename Gear  [S] Save Preset",
                Style::default()
                    .fg(self.theme.primary)
                    .add_modifier(Modifier::BOLD),
            )]),
        ];

        let p_dsp = Paragraph::new(dsp_lines).wrap(ratatui::widgets::Wrap { trim: true });
        f.render_widget(p_dsp, dsp_inner);
    }
}
