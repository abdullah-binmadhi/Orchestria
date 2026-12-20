//! Rendering for 10-band graphic EQ and the 4-category Sound Enhancer workbench.

use std::collections::VecDeque;

use ratatui::layout::{Alignment, Constraint, Direction, Layout, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, BorderType, Borders, Paragraph};

use crate::dsp::enhancer::CrossfeedMode;

use super::render_header::truncate_text;
use super::render_routing::render_braille_curve;
use super::App;

impl App {
    pub(super) fn render_graphic_eq(&mut self, f: &mut ratatui::Frame, area: Rect) {
        let block = Block::default()
            .title(" 10-BAND ISO GRAPHIC EQUALIZER RAILS (-12.0 dB to +12.0 dB) ")
            .borders(Borders::ALL)
            .border_style(Style::default().fg(self.theme.border));
        let inner = block.inner(area);
        f.render_widget(block, area);

        let labels = [
            "31Hz", "62Hz", "125Hz", "250Hz", "500Hz", "1kHz", "2kHz", "4kHz", "8kHz", "16kHz",
        ];

        let col_constraints = vec![Constraint::Ratio(1, 10); 10];
        let cols = Layout::default()
            .direction(Direction::Horizontal)
            .constraints(col_constraints)
            .split(inner);

        for i in 0..10 {
            self.system_eq_hitboxes.eq_band_cols[i] = cols[i];
            let is_sel = i == self.selected_band;
            let gain = self.band_gains[i];
            let label = labels[i];

            let border_color = if is_sel {
                self.theme.accent
            } else {
                self.theme.border
            };

            let gain_str = if gain > 0.0 {
                format!("+{:>4.1}dB", gain)
            } else if gain < 0.0 {
                format!("{:>5.1}dB", gain)
            } else {
                "  0.0dB".to_string()
            };

            let gain_color = if gain > 0.0 {
                self.theme.accent
            } else if gain < 0.0 {
                self.theme.secondary
            } else {
                self.theme.text
            };

            let height = cols[i].height.saturating_sub(4) as usize;
            let mut rail_lines = Vec::new();

            let norm_gain = ((gain + 12.0) / 24.0).clamp(0.0, 1.0);
            let knob_pos = if height > 0 {
                ((1.0 - norm_gain) * (height.saturating_sub(1) as f32)).round() as usize
            } else {
                0
            };

            for row in 0..height {
                let track_char = if row == knob_pos {
                    "[#]"
                } else if row == height / 2 {
                    "---"
                } else {
                    " | "
                };

                let style = if row == knob_pos {
                    Style::default()
                        .fg(if is_sel { self.theme.accent } else { self.theme.primary })
                        .add_modifier(Modifier::BOLD)
                } else if row == height / 2 {
                    Style::default().fg(self.theme.border)
                } else {
                    Style::default().fg(self.theme.text_dim)
                };

                rail_lines.push(Line::from(vec![Span::styled(track_char, style)]));
            }

            let col_block = Block::default()
                .title(label)
                .borders(Borders::ALL)
                .border_style(Style::default().fg(border_color));
            let col_inner = col_block.inner(cols[i]);
            f.render_widget(col_block, cols[i]);

            let col_chunks = Layout::default()
                .direction(Direction::Vertical)
                .constraints([
                    Constraint::Length(1), // Gain readout
                    Constraint::Min(1),    // Slider track
                ])
                .split(col_inner);

            let p_gain = Paragraph::new(gain_str)
                .alignment(Alignment::Center)
                .style(
                    Style::default()
                        .fg(gain_color)
                        .add_modifier(if is_sel { Modifier::BOLD } else { Modifier::empty() }),
                );
            f.render_widget(p_gain, col_chunks[0]);

            let p_rail = Paragraph::new(rail_lines).alignment(Alignment::Center);
            f.render_widget(p_rail, col_chunks[1]);
        }
    }

    pub(super) fn render_mastering(&mut self, f: &mut ratatui::Frame, area: Rect) {
        // Keep category synced with selected_mastering_idx if changed externally
        if !mastering_controls_for_category(self.mastering_category)
            .contains(&self.selected_mastering_idx)
        {
            self.mastering_category = mastering_category_for_control(self.selected_mastering_idx);
        }

        let v_chunks = Layout::default()
            .direction(Direction::Vertical)
            .constraints([
                Constraint::Length(3), // Top Sound Style & Character bar
                Constraint::Min(10),   // Main 2-column Sound Controls + Live Visuals
            ])
            .split(area);

        // =========================================================================
        // 1. TOP BAR: Sound Style & Character + Reset All (clickable ◀/▶ & pills)
        // =========================================================================
        let top_block = Block::default()
            .title(" Sound Style & Character ")
            .borders(Borders::ALL)
            .border_type(BorderType::Rounded)
            .border_style(Style::default().fg(self.theme.border));
        let top_inner = top_block.inner(v_chunks[0]);
        f.render_widget(top_block, v_chunks[0]);

        let raw_preset_name = self
            .mastering_presets
            .get(self.active_mastering_preset_idx)
            .map(|p| p.name.as_ref())
            .unwrap_or("Audiophile Reference");
        let clean_preset_name = raw_preset_name
            .trim_start_matches(|c: char| c.is_ascii_digit() || c == '.' || c == ' ');
        let preset_budget = if top_inner.width < 92 { 16 } else { 24 };
        let preset_display = truncate_text(clean_preset_name, preset_budget);

        let cur_dac = self.streamer.current_dac_flavor();
        let dac_display = truncate_text(cur_dac.short_label(), 18);

        let mut top_spans: Vec<Span> = Vec::new();
        let mut tx = top_inner.x;
        let top_max_x = top_inner.x.saturating_add(top_inner.width);
        let ty = top_inner.y;

        let push_text = |spans: &mut Vec<Span>, x: &mut u16, txt: String, style: Style| -> Rect {
            let w = txt.chars().count() as u16;
            let rect = if *x + w <= top_max_x {
                Rect::new(*x, ty, w, 1)
            } else {
                Rect::default()
            };
            spans.push(Span::styled(txt, style));
            *x = x.saturating_add(w);
            rect
        };

        push_text(
            &mut top_spans,
            &mut tx,
            " Style: ".to_string(),
            Style::default().fg(self.theme.text_dim),
        );
        self.system_eq_hitboxes.mastering_preset_prev = push_text(
            &mut top_spans,
            &mut tx,
            "◀ ".to_string(),
            Style::default()
                .fg(self.theme.accent)
                .add_modifier(Modifier::BOLD),
        );
        self.system_eq_hitboxes.mastering_preset_label = push_text(
            &mut top_spans,
            &mut tx,
            preset_display,
            Style::default()
                .fg(self.theme.primary)
                .add_modifier(Modifier::BOLD),
        );
        self.system_eq_hitboxes.mastering_preset_next = push_text(
            &mut top_spans,
            &mut tx,
            " ▶".to_string(),
            Style::default()
                .fg(self.theme.accent)
                .add_modifier(Modifier::BOLD),
        );

        push_text(
            &mut top_spans,
            &mut tx,
            "   ·   Sound Flavor: ".to_string(),
            Style::default().fg(self.theme.text_dim),
        );
        self.system_eq_hitboxes.mastering_dac_prev = push_text(
            &mut top_spans,
            &mut tx,
            "◀ ".to_string(),
            Style::default()
                .fg(self.theme.accent)
                .add_modifier(Modifier::BOLD),
        );
        self.system_eq_hitboxes.mastering_dac_label = push_text(
            &mut top_spans,
            &mut tx,
            dac_display,
            Style::default()
                .fg(self.theme.secondary)
                .add_modifier(Modifier::BOLD),
        );
        self.system_eq_hitboxes.mastering_dac_next = push_text(
            &mut top_spans,
            &mut tx,
            " ▶".to_string(),
            Style::default()
                .fg(self.theme.accent)
                .add_modifier(Modifier::BOLD),
        );

        let reset_label = "[ Reset All ]";
        let reset_w = reset_label.chars().count() as u16;
        if tx.saturating_add(reset_w + 3) <= top_max_x {
            let gap = top_max_x.saturating_sub(tx + reset_w + 1);
            top_spans.push(Span::raw(" ".repeat(gap as usize)));
            tx = tx.saturating_add(gap);
            self.system_eq_hitboxes.mastering_reset_btn = push_text(
                &mut top_spans,
                &mut tx,
                reset_label.to_string(),
                Style::default()
                    .fg(self.theme.warning)
                    .add_modifier(Modifier::BOLD),
            );
        }
        f.render_widget(Paragraph::new(Line::from(top_spans)), top_inner);

        // =========================================================================
        // 2. SNAPSHOT LIVE DSP & ENHANCER STATE
        // =========================================================================
        let snap = self.streamer.telemetry_snapshot();
        let (peak_l, peak_r, phase_corr) = (
            snap.peak_left_db,
            snap.peak_right_db,
            snap.phase_correlation,
        );
        let (
            w,
            t,
            a,
            b,
            mono_bass,
            cf,
            tape,
            tape_drive,
            pultec,
            pultec_air,
            pultec_low,
            trans,
            trans_atk,
            de,
            comp,
            bf,
            lim,
            loudness_contour,
            ms_matrix,
            radar_eq,
            spike_shield,
        ) = if let Ok(pipe) = self.streamer.pipeline.lock() {
            (
                pipe.enhancer.spatial_width,
                pipe.enhancer.tube_warmth,
                pipe.enhancer.air_clarity_db,
                pipe.enhancer.bass_punch_db,
                pipe.enhancer.mono_bass,
                pipe.enhancer.crossfeed,
                pipe.enhancer.tape_emulation,
                pipe.enhancer.tape_drive,
                pipe.enhancer.pultec_enabled,
                pipe.enhancer.pultec_air_boost,
                pipe.enhancer.pultec_low_boost,
                pipe.enhancer.transient_shaper,
                pipe.enhancer.transient_attack_db,
                pipe.enhancer.deharsh_enabled || pipe.enhancer.deesser_enabled,
                pipe.enhancer.comp_enabled,
                pipe.enhancer.subsonic_filter,
                pipe.limiter.enabled,
                pipe.enhancer.loudness_contour,
                pipe.enhancer.ms_matrix_enabled,
                pipe.enhancer.radar_eq,
                pipe.enhancer.spike_shield,
            )
        } else {
            (
                1.0,
                0.0,
                0.0,
                0.0,
                false,
                CrossfeedMode::Off,
                false,
                0.0,
                false,
                0.0,
                0.0,
                false,
                0.0,
                false,
                false,
                true,
                true,
                false,
                false,
                false,
                false,
            )
        };
        let game_mode = self.streamer.is_game_mode_enabled();
        let sys_wide = self.streamer.is_input_capture_enabled();

        // =========================================================================
        // 3. MAIN BODY: Left 52% Controls & Explainer / Right 48% Live Visuals
        // =========================================================================
        let h_chunks = Layout::default()
            .direction(Direction::Horizontal)
            .constraints([Constraint::Percentage(52), Constraint::Percentage(48)])
            .split(v_chunks[1]);

        // --- LEFT PANE: Categorized Sound Controls + 2-Line Friendly Explainer ---
        let left_block = Block::default()
            .title(" Sound Controls ")
            .borders(Borders::ALL)
            .border_type(BorderType::Rounded)
            .border_style(Style::default().fg(self.theme.border));
        let left_inner = left_block.inner(h_chunks[0]);
        f.render_widget(left_block, h_chunks[0]);

        let about_h = if left_inner.height >= 13 { 4 } else { 3 };
        let left_parts = Layout::default()
            .direction(Direction::Vertical)
            .constraints([
                Constraint::Length(1),       // 4 category tabs
                Constraint::Length(1),       // Subtle divider
                Constraint::Min(5),          // Spacious control rows
                Constraint::Length(about_h), // Plain-English explainer card
            ])
            .split(left_inner);

        // Category tabs bar
        let cat_labels = if left_parts[0].width >= 58 {
            ["Tone & Space", "Polish & Clarity", "Analog & Depth", "Gaming"]
        } else {
            ["Tone", "Polish", "Analog", "Gaming"]
        };
        let mut cat_spans: Vec<Span> = Vec::new();
        cat_spans.push(Span::raw(" "));
        let mut cx = left_parts[0].x.saturating_add(1);
        let c_max_x = left_parts[0].x.saturating_add(left_parts[0].width);
        for (i, lbl) in cat_labels.iter().enumerate() {
            let active = i == self.mastering_category;
            let text = if active {
                format!("▸ {}", lbl)
            } else {
                format!("  {}", lbl)
            };
            let w_chars = text.chars().count() as u16;
            if cx + w_chars <= c_max_x {
                self.system_eq_hitboxes.mastering_cat_tabs[i] =
                    Rect::new(cx, left_parts[0].y, w_chars, 1);
            } else {
                self.system_eq_hitboxes.mastering_cat_tabs[i] = Rect::default();
            }
            let style = if active {
                Style::default()
                    .fg(self.theme.accent)
                    .add_modifier(Modifier::BOLD)
            } else {
                Style::default().fg(self.theme.text_dim)
            };
            cat_spans.push(Span::styled(text, style));
            cx = cx.saturating_add(w_chars);
            if i + 1 < cat_labels.len() {
                let sep = " │ ";
                cat_spans.push(Span::styled(sep, Style::default().fg(self.theme.border)));
                cx = cx.saturating_add(sep.chars().count() as u16);
            }
        }
        f.render_widget(Paragraph::new(Line::from(cat_spans)), left_parts[0]);

        // Divider
        let div_rule = "─".repeat(left_parts[1].width.saturating_sub(2) as usize);
        f.render_widget(
            Paragraph::new(Line::from(Span::styled(
                format!(" {}", div_rule),
                Style::default().fg(self.theme.border),
            ))),
            left_parts[1],
        );

        // Control rows for the active category
        self.system_eq_hitboxes.mastering_rows.clear();
        let controls = mastering_controls_for_category(self.mastering_category);
        let rows_area = left_parts[2];
        let row_step: u16 = if rows_area.height >= (controls.len() as u16 * 2 + 2) {
            2
        } else {
            1
        };
        let label_w: usize = if rows_area.width >= 52 { 19 } else { 15 };
        let slider_w: usize = if rows_area.width >= 54 { 14 } else { 10 };

        let make_sleek_slider = |val: f32, min: f32, max: f32, width: usize| -> String {
            let ratio = ((val - min) / (max - min)).clamp(0.0, 1.0);
            let knob = (ratio * (width.saturating_sub(1)) as f32).round() as usize;
            let mut s = String::with_capacity(width * 3);
            for pos in 0..width {
                if pos < knob {
                    s.push('━');
                } else if pos == knob {
                    s.push('●');
                } else {
                    s.push('─');
                }
            }
            s
        };

        let mut row_lines: Vec<Line> = Vec::new();
        for (row_idx, &ctrl_idx) in controls.iter().enumerate() {
            let y = rows_area.y.saturating_add((row_idx as u16) * row_step);
            if y >= rows_area.y.saturating_add(rows_area.height) {
                break;
            }
            let is_sel = ctrl_idx == self.selected_mastering_idx;
            let prefix = if is_sel { " ▸ " } else { "   " };
            let name = mastering_friendly_name(ctrl_idx);
            let padded_name = format!(
                "{:<width$}",
                truncate_text(name, label_w),
                width = label_w
            );

            let (control_widget_str, value_str, is_active_fx, is_slider) = match ctrl_idx {
                0 => (
                    make_sleek_slider(w, 0.5, 2.0, slider_w),
                    format!("{:>3.0}%", w * 100.0),
                    (w - 1.0).abs() > 0.04,
                    true,
                ),
                1 => {
                    let lbl = if t > 0.35 {
                        "Rich"
                    } else if t > 0.15 {
                        "Warm"
                    } else if t > 0.02 {
                        "Subtle"
                    } else {
                        "Off"
                    };
                    (
                        make_sleek_slider(t, 0.0, 0.6, slider_w),
                        lbl.to_string(),
                        t > 0.02,
                        true,
                    )
                }
                2 => (
                    make_sleek_slider(a, 0.0, 6.0, slider_w),
                    if a > 0.05 {
                        format!("+{:.1} dB", a)
                    } else {
                        "Off".to_string()
                    },
                    a > 0.05,
                    true,
                ),
                3 => (
                    make_sleek_slider(b, 0.0, 6.0, slider_w),
                    if b > 0.05 {
                        format!("+{:.1} dB", b)
                    } else {
                        "Off".to_string()
                    },
                    b > 0.05,
                    true,
                ),
                5 => {
                    let pill = match cf {
                        CrossfeedMode::Off => "[ ○ Off ]",
                        CrossfeedMode::Subtle => "[ ● Gentle ]",
                        CrossfeedMode::Standard => "[ ● Natural ]",
                    };
                    (pill.to_string(), String::new(), cf != CrossfeedMode::Off, false)
                }
                9 => (
                    if de { "[ ● ON ]" } else { "[ ○ OFF ]" }.to_string(),
                    String::new(),
                    de,
                    false,
                ),
                8 => {
                    let val = if trans { trans_atk } else { 0.0 };
                    (
                        make_sleek_slider(val, 0.0, 3.5, slider_w),
                        if trans && trans_atk > 0.05 {
                            format!("+{:.1} dB", trans_atk)
                        } else {
                            "Off".to_string()
                        },
                        trans && trans_atk > 0.05,
                        true,
                    )
                }
                13 => (
                    if loudness_contour { "[ ● ON ]" } else { "[ ○ OFF ]" }.to_string(),
                    String::new(),
                    loudness_contour,
                    false,
                ),
                10 => (
                    if comp { "[ ● ON ]" } else { "[ ○ OFF ]" }.to_string(),
                    String::new(),
                    comp,
                    false,
                ),
                12 => (
                    if lim { "[ ● ON ]" } else { "[ ○ OFF ]" }.to_string(),
                    String::new(),
                    lim,
                    false,
                ),
                4 => (
                    if mono_bass { "[ ● ON ]" } else { "[ ○ OFF ]" }.to_string(),
                    String::new(),
                    mono_bass,
                    false,
                ),
                6 => {
                    let pill = if !tape {
                        "[ ○ Off ]"
                    } else if tape_drive >= 1.4 {
                        "[ ● Warm ]"
                    } else {
                        "[ ● Soft ]"
                    };
                    (pill.to_string(), String::new(), tape, false)
                }
                7 => {
                    let pill = if !pultec || pultec_air <= 0.05 {
                        "[ ○ Off ]"
                    } else if pultec_air >= 2.5 {
                        "[ ● Bright ]"
                    } else {
                        "[ ● Gentle ]"
                    };
                    (
                        pill.to_string(),
                        if pultec && pultec_air > 0.05 {
                            format!("+{:.1} dB", pultec_air)
                        } else {
                            String::new()
                        },
                        pultec && pultec_air > 0.05,
                        false,
                    )
                }
                15 => (
                    make_sleek_slider(pultec_low, 0.0, 5.0, slider_w),
                    if pultec_low > 0.05 {
                        format!("+{:.1} dB", pultec_low)
                    } else {
                        "Off".to_string()
                    },
                    pultec_low > 0.05,
                    true,
                ),
                14 => (
                    if ms_matrix { "[ ● ON ]" } else { "[ ○ OFF ]" }.to_string(),
                    String::new(),
                    ms_matrix,
                    false,
                ),
                11 => (
                    if bf { "[ ● ON ]" } else { "[ ○ OFF ]" }.to_string(),
                    String::new(),
                    bf,
                    false,
                ),
                16 => (
                    if sys_wide { "[ ● ON ]" } else { "[ ○ OFF ]" }.to_string(),
                    String::new(),
                    sys_wide,
                    false,
                ),
                17 => (
                    if game_mode { "[ ● ON ]" } else { "[ ○ OFF ]" }.to_string(),
                    String::new(),
                    game_mode,
                    false,
                ),
                18 => (
                    if radar_eq { "[ ● ON ]" } else { "[ ○ OFF ]" }.to_string(),
                    String::new(),
                    radar_eq,
                    false,
                ),
                19 => (
                    if spike_shield { "[ ● ON ]" } else { "[ ○ OFF ]" }.to_string(),
                    String::new(),
                    spike_shield,
                    false,
                ),
                _ => ("[ ○ OFF ]".to_string(), String::new(), false, false),
            };

            let name_style = if is_sel {
                Style::default()
                    .fg(self.theme.accent)
                    .add_modifier(Modifier::BOLD)
            } else {
                Style::default().fg(self.theme.text)
            };
            let widget_style = if is_slider {
                if is_sel {
                    Style::default()
                        .fg(self.theme.accent)
                        .add_modifier(Modifier::BOLD)
                } else if is_active_fx {
                    Style::default().fg(self.theme.primary)
                } else {
                    Style::default().fg(self.theme.text_dim)
                }
            } else if is_active_fx {
                Style::default()
                    .fg(self.theme.success)
                    .add_modifier(Modifier::BOLD)
            } else if is_sel {
                Style::default()
                    .fg(self.theme.accent)
                    .add_modifier(Modifier::BOLD)
            } else {
                Style::default().fg(self.theme.text_dim)
            };
            let val_style = if is_active_fx || is_sel {
                Style::default()
                    .fg(self.theme.secondary)
                    .add_modifier(Modifier::BOLD)
            } else {
                Style::default().fg(self.theme.text_dim)
            };

            let widget_x = rows_area.x.saturating_add((3 + label_w + 1) as u16);
            let widget_w = control_widget_str.chars().count() as u16;
            let full_row_rect = Rect::new(rows_area.x, y, rows_area.width, 1);
            let ctrl_rect = Rect::new(
                widget_x,
                y,
                widget_w.min(rows_area.x + rows_area.width - widget_x.min(rows_area.x + rows_area.width)),
                1,
            );
            self.system_eq_hitboxes
                .mastering_rows
                .push((ctrl_idx, full_row_rect, ctrl_rect));

            let mut spans = vec![
                Span::styled(prefix, name_style),
                Span::styled(padded_name, name_style),
                Span::raw(" "),
                Span::styled(control_widget_str, widget_style),
            ];
            if !value_str.is_empty() {
                spans.push(Span::raw("  "));
                spans.push(Span::styled(value_str, val_style));
            }
            row_lines.push(Line::from(spans));
            if row_step == 2 {
                row_lines.push(Line::from(""));
            }
        }
        // Gentle interaction hint below controls if space permits
        if (row_lines.len() as u16) < rows_area.height {
            row_lines.push(Line::from(Span::styled(
                "   Click any slider or toggle · Scroll wheel to tune · Tab for categories",
                Style::default().fg(self.theme.text_dim),
            )));
        }
        f.render_widget(Paragraph::new(row_lines), rows_area);

        // Plain-English 2-Line Explainer Card
        let sel_name = mastering_friendly_name(self.selected_mastering_idx);
        let (what_it_does, best_for) = mastering_friendly_guide(self.selected_mastering_idx);
        let about_block = Block::default()
            .title(format!(" About: {} ", sel_name))
            .borders(Borders::ALL)
            .border_type(BorderType::Rounded)
            .border_style(Style::default().fg(self.theme.secondary));
        let about_inner = about_block.inner(left_parts[3]);
        f.render_widget(about_block, left_parts[3]);
        let about_w = about_inner.width.saturating_sub(2) as usize;
        let about_lines = vec![
            Line::from(Span::styled(
                format!(" {}", truncate_text(what_it_does, about_w)),
                Style::default().fg(self.theme.text),
            )),
            Line::from(vec![
                Span::styled(" Best for: ", Style::default().fg(self.theme.text_dim)),
                Span::styled(
                    truncate_text(best_for, about_w.saturating_sub(10)),
                    Style::default().fg(self.theme.success),
                ),
            ]),
        ];
        f.render_widget(Paragraph::new(about_lines), about_inner);

        // =========================================================================
        // 4. RIGHT PANE: Live Sound Shape + Volume & Stereo Stage + Active Effects
        // =========================================================================
        let right_parts = Layout::default()
            .direction(Direction::Vertical)
            .constraints([
                Constraint::Min(7),    // Live Sound Shape (Braille Tone Curve)
                Constraint::Length(7), // Volume & Stereo Stage
                Constraint::Length(5), // Active Effects summary pills
            ])
            .split(h_chunks[1]);

        // --- CARD 1: Live Sound Shape (Smooth Braille Tone Curve) ---
        let shape_block = Block::default()
            .title(" Live Sound Shape ")
            .borders(Borders::ALL)
            .border_type(BorderType::Rounded)
            .border_style(Style::default().fg(self.theme.border));
        let shape_inner = shape_block.inner(right_parts[0]);
        f.render_widget(shape_block, right_parts[0]);

        let curve_h = shape_inner.height.saturating_sub(2).max(2) as usize;
        let curve_w = shape_inner.width.saturating_sub(8).max(12) as usize;
        let mut tone_samples = VecDeque::with_capacity(curve_w);
        for i in 0..curve_w {
            let norm = i as f32 / (curve_w.saturating_sub(1).max(1)) as f32;
            // Smoothly sample effective 10-band EQ curve + enhancer bass/warmth/crispness/air
            let band_pos = norm * 9.0;
            let b0 = (band_pos.floor() as usize).min(9);
            let b1 = (b0 + 1).min(9);
            let frac = band_pos - b0 as f32;
            let eq_db = self.band_gains[b0] * (1.0 - frac) + self.band_gains[b1] * frac;

            let bass_env = (-((norm - 0.12) / 0.16).powi(2)).exp();
            let warm_env = (-((norm - 0.30) / 0.22).powi(2)).exp();
            let vocal_env = (-((norm - 0.56) / 0.16).powi(2)).exp();
            let air_env = (-((norm - 0.88) / 0.18).powi(2)).exp();

            let enhancer_db = bass_env * (b * 0.75 + pultec_low * 0.65)
                + warm_env * (t * 4.5 + if tape { tape_drive * 0.8 } else { 0.0 })
                + vocal_env * (if radar_eq { 3.5 } else { 0.0 })
                + air_env * (a * 0.75 + if pultec { pultec_air * 0.7 } else { 0.0 });
            tone_samples.push_back((eq_db * 0.5 + enhancer_db).clamp(-6.0, 6.0));
        }

        let mut shape_lines = render_braille_curve(
            &tone_samples,
            -6.0,
            6.0,
            curve_w,
            curve_h,
            [" +6 ", "  0 ", " -6 "],
            self.theme.primary,
            self.theme.accent,
            self.theme.text_dim,
            false,
            Some(0.0),
        );

        // Clean plain-English X-axis labels (Bass · Vocals · Sparkle)
        let axis_pad = curve_w.saturating_sub(20);
        let left_pad = axis_pad / 2;
        let right_pad = axis_pad.saturating_sub(left_pad);
        shape_lines.push(Line::from(Span::styled(
            format!(
                "       Bass{}Vocals{}Sparkle",
                " ".repeat(left_pad.max(1)),
                " ".repeat(right_pad.max(1))
            ),
            Style::default().fg(self.theme.text_dim),
        )));

        // Friendly tonal signature summary
        let bass_boost = b + pultec_low + self.band_gains[0].max(0.0) * 0.5;
        let high_boost = a + if pultec { pultec_air } else { 0.0 } + self.band_gains[9].max(0.0) * 0.5;
        let signature_label = if bass_boost > 2.5 && high_boost > 2.0 {
            "Fun & Lively (Full Bass + Sparkle)"
        } else if bass_boost > 2.5 {
            "Deep & Punchy Bass"
        } else if t > 0.15 || tape {
            "Warm & Smooth Analog"
        } else if high_boost > 2.0 || radar_eq {
            "Crisp & Detailed"
        } else if w > 1.15 || ms_matrix {
            "Wide & Open Soundstage"
        } else {
            "Balanced & Natural"
        };
        shape_lines.push(Line::from(vec![
            Span::styled("  Signature: ", Style::default().fg(self.theme.text_dim)),
            Span::styled(
                format!("● {}", signature_label),
                Style::default()
                    .fg(self.theme.success)
                    .add_modifier(Modifier::BOLD),
            ),
        ]));
        f.render_widget(Paragraph::new(shape_lines), shape_inner);

        // --- CARD 2: Volume & Stereo Stage ---
        let stage_block = Block::default()
            .title(" Volume & Stereo Stage ")
            .borders(Borders::ALL)
            .border_type(BorderType::Rounded)
            .border_style(Style::default().fg(self.theme.border));
        let stage_inner = stage_block.inner(right_parts[1]);
        f.render_widget(stage_block, right_parts[1]);

        let bar_w = stage_inner.width.saturating_sub(24).clamp(10, 26) as usize;
        let make_level_bar = |db: f32| -> (String, &'static str, Color) {
            let ratio = ((db.clamp(-54.0, 0.0) + 54.0) / 54.0).clamp(0.0, 1.0);
            let filled = (ratio * bar_w as f32).round() as usize;
            let bar = format!(
                "{}{}",
                "▰".repeat(filled),
                "▱".repeat(bar_w.saturating_sub(filled))
            );
            if db >= -0.3 {
                (bar, "Too Loud!", self.theme.error)
            } else if db >= -8.0 {
                (bar, "Loud", self.theme.warning)
            } else if db > -48.0 {
                (bar, "Ideal", self.theme.success)
            } else {
                (bar, "Quiet", self.theme.text_dim)
            }
        };
        let (l_bar, l_word, l_col) = make_level_bar(peak_l);
        let (r_bar, r_word, r_col) = make_level_bar(peak_r);

        // Visual Stereo Stage Width Arc
        let half_arms = ((w - 0.5) / 1.5 * 8.0).round().clamp(2.0, 9.0) as usize;
        let stage_visual = format!(
            "◀{} ● {}▶",
            "━".repeat(half_arms),
            "━".repeat(half_arms)
        );
        let stage_word = if w >= 1.35 {
            format!("Extra Wide ({:.0}%)", w * 100.0)
        } else if w >= 1.1 {
            format!("Wide ({:.0}%)", w * 100.0)
        } else if w >= 0.9 {
            format!("Natural ({:.0}%)", w * 100.0)
        } else {
            format!("Focused ({:.0}%)", w * 100.0)
        };
        let balance_word = if phase_corr >= 0.7 {
            "Centered & Clean"
        } else if phase_corr >= 0.25 {
            "Spacious Stereo"
        } else if phase_corr >= 0.0 {
            "Very Wide Ambience"
        } else {
            "Check Stereo Balance"
        };

        let stage_lines = vec![
            Line::from(vec![
                Span::styled("  Left   ", Style::default().fg(self.theme.text_dim)),
                Span::styled(l_bar, Style::default().fg(l_col)),
                Span::styled(
                    format!("  {}", l_word),
                    Style::default().fg(l_col).add_modifier(Modifier::BOLD),
                ),
            ]),
            Line::from(vec![
                Span::styled("  Right  ", Style::default().fg(self.theme.text_dim)),
                Span::styled(r_bar, Style::default().fg(r_col)),
                Span::styled(
                    format!("  {}", r_word),
                    Style::default().fg(r_col).add_modifier(Modifier::BOLD),
                ),
            ]),
            Line::from(""),
            Line::from(vec![
                Span::styled("  Stage  ", Style::default().fg(self.theme.text_dim)),
                Span::styled(
                    stage_visual,
                    Style::default()
                        .fg(self.theme.secondary)
                        .add_modifier(Modifier::BOLD),
                ),
                Span::styled(format!("  {}", stage_word), Style::default().fg(self.theme.text)),
            ]),
            Line::from(vec![
                Span::styled("  Focus  ", Style::default().fg(self.theme.text_dim)),
                Span::styled(balance_word, Style::default().fg(self.theme.accent)),
            ]),
        ];
        f.render_widget(Paragraph::new(stage_lines), stage_inner);

        // --- CARD 3: Active Effects Summary Strip ---
        let mut active_tags: Vec<String> = Vec::new();
        if (w - 1.0).abs() > 0.04 {
            active_tags.push(format!("Room Width {:.0}%", w * 100.0));
        }
        if t > 0.02 {
            active_tags.push("Warmth".to_string());
        }
        if a > 0.05 {
            active_tags.push(format!("Crispness +{:.1}dB", a));
        }
        if b > 0.05 {
            active_tags.push(format!("Deep Bass +{:.1}dB", b));
        }
        if cf != CrossfeedMode::Off {
            active_tags.push("Headphone Relief".to_string());
        }
        if de {
            active_tags.push("Smooth Harshness".to_string());
        }
        if trans && trans_atk > 0.05 {
            active_tags.push("Punch".to_string());
        }
        if loudness_contour {
            active_tags.push("Evening Balance".to_string());
        }
        if comp {
            active_tags.push("Volume Glue".to_string());
        }
        if lim {
            active_tags.push("Clipping Shield".to_string());
        }
        if mono_bass {
            active_tags.push("Tight Bass".to_string());
        }
        if tape {
            active_tags.push("Tape Glow".to_string());
        }
        if pultec && pultec_air > 0.05 {
            active_tags.push("Silky Highs".to_string());
        }
        if pultec_low > 0.05 {
            active_tags.push(format!("Bass Body +{:.1}dB", pultec_low));
        }
        if ms_matrix {
            active_tags.push("3D Ambience".to_string());
        }
        if bf {
            active_tags.push("Clean Edges".to_string());
        }
        if game_mode {
            active_tags.push("Game Mode".to_string());
        }
        if radar_eq {
            active_tags.push("Footstep Clarity".to_string());
        }
        if spike_shield {
            active_tags.push("Loud-Sound Shield".to_string());
        }

        let fx_block = Block::default()
            .title(format!(" Active Effects ({} On) ", active_tags.len()))
            .borders(Borders::ALL)
            .border_type(BorderType::Rounded)
            .border_style(Style::default().fg(self.theme.border));
        let fx_inner = fx_block.inner(right_parts[2]);
        f.render_widget(fx_block, right_parts[2]);

        let max_line_w = fx_inner.width.saturating_sub(2) as usize;
        let mut fx_lines: Vec<Line> = Vec::new();
        if active_tags.is_empty() {
            fx_lines.push(Line::from(Span::styled(
                "  ● Pure Direct Sound (No extra effects active)",
                Style::default().fg(self.theme.text_dim),
            )));
        } else {
            let mut cur_spans: Vec<Span> = vec![Span::raw("  ")];
            let mut cur_w: usize = 2;
            for tag in active_tags {
                let chip = format!("● {}   ", tag);
                let chip_w = chip.chars().count();
                if cur_w + chip_w > max_line_w && cur_w > 2 {
                    fx_lines.push(Line::from(std::mem::take(&mut cur_spans)));
                    if fx_lines.len() >= fx_inner.height as usize {
                        break;
                    }
                    cur_spans = vec![Span::raw("  ")];
                    cur_w = 2;
                }
                cur_spans.push(Span::styled(
                    chip,
                    Style::default()
                        .fg(self.theme.success)
                        .add_modifier(Modifier::BOLD),
                ));
                cur_w += chip_w;
            }
            if !cur_spans.is_empty() && fx_lines.len() < fx_inner.height as usize {
                fx_lines.push(Line::from(cur_spans));
            }
        }
        f.render_widget(Paragraph::new(fx_lines), fx_inner);
    }

}

/// Controls grouped into 4 intuitive plain-English categories for `[2] Sound Enhancer`.
pub(super) fn mastering_controls_for_category(category: usize) -> &'static [usize] {
    match category {
        0 => &[0, 1, 2, 3, 5],          // Tone & Space
        1 => &[9, 8, 13, 10, 12, 4],    // Polish & Clarity
        2 => &[6, 7, 15, 14, 11],       // Analog & Depth
        3 => &[16, 17, 18, 19],         // Gaming & Focus
        _ => &[0, 1, 2, 3, 5],
    }
}

pub(super) fn mastering_category_for_control(ctrl_idx: usize) -> usize {
    for cat in 0..4 {
        if mastering_controls_for_category(cat).contains(&ctrl_idx) {
            return cat;
        }
    }
    0
}

pub(super) fn mastering_friendly_name(ctrl_idx: usize) -> &'static str {
    match ctrl_idx {
        0 => "Room Width",
        1 => "Warmth",
        2 => "Crispness",
        3 => "Deep Bass",
        4 => "Tight Bass Center",
        5 => "Headphone Relief",
        6 => "Vintage Tape Glow",
        7 => "Silky Highs",
        8 => "Punch & Impact",
        9 => "Smooth Harshness",
        10 => "Volume Glue",
        11 => "Clean Audio Edges",
        12 => "Clipping Shield",
        13 => "Evening Balance",
        14 => "3D Room Ambience",
        15 => "Full Bass Body",
        16 => "System-Wide Sound",
        17 => "Low-Delay Game Mode",
        18 => "Footstep Clarity",
        19 => "Loud-Sound Shield",
        _ => "Sound Control",
    }
}

pub(super) fn mastering_friendly_guide(ctrl_idx: usize) -> (&'static str, &'static str) {
    match ctrl_idx {
        0 => (
            "Makes music feel wider, more open, and more spacious.",
            "Headphones, live concerts, orchestral & movies.",
        ),
        1 => (
            "Adds cozy, smooth warmth and takes the sharp edge off vocals.",
            "Acoustic music, jazz, vinyl feel & relaxed listening.",
        ),
        2 => (
            "Adds gentle sparkle and fine detail to cymbals, strings & voices.",
            "Darker headphones, older recordings & acoustic guitars.",
        ),
        3 => (
            "Boosts deep, felt bass rumble without muddying vocals.",
            "Hip-hop, electronic, pop & movie soundtracks.",
        ),
        4 => (
            "Keeps deep bass centered and punchy instead of scattered.",
            "Earbuds, headphones & bass-heavy electronic tracks.",
        ),
        5 => (
            "Gently blends left and right channels so headphones feel like speakers.",
            "Long listening sessions & reducing ear fatigue.",
        ),
        6 => (
            "Adds subtle classic analog warmth that blends instruments smoothly.",
            "Rock, indie, R&B & classic albums.",
        ),
        7 => (
            "Adds airy, silky brightness to the very top of the music.",
            "Vocals, strings, acoustic instruments & airy mixes.",
        ),
        8 => (
            "Makes drums, snares, and guitar plucks feel snappier and livelier.",
            "Rock, funk, drums & energetic playlists.",
        ),
        9 => (
            "Softens sharp 'S' sounds and piercing treble automatically.",
            "Bright earbuds/headphones & loud modern pop tracks.",
        ),
        10 => (
            "Gently evens out quiet and loud parts so songs feel cohesive.",
            "Everyday listening, podcasts & mixed playlists.",
        ),
        11 => (
            "Trims inaudible rumble and hiss to keep sound clean and clear.",
            "All music, older recordings & protecting speakers.",
        ),
        12 => (
            "Prevents harsh distortion or crackling when music gets loud.",
            "Always-on protection for every song and video.",
        ),
        13 => (
            "Keeps bass and treble rich and full even at quiet volume levels.",
            "Late-night listening & low-volume background music.",
        ),
        14 => (
            "Expands background ambience while keeping lead vocals centered.",
            "Live albums, movie scores & atmospheric tracks.",
        ),
        15 => (
            "Adds rich, full-bodied low-end weight to kick drums and basslines.",
            "Jazz bass, soul, electronic & thin laptop speakers.",
        ),
        16 => (
            "Routes sound from all apps and browsers through Orchestria EQ.",
            "YouTube, Spotify, movies, games & desktop audio.",
        ),
        17 => (
            "Switches to ultra-fast audio response for zero noticeable delay.",
            "Competitive games, rhythm games & fast action.",
        ),
        18 => (
            "Highlights footsteps and important in-game sound cues clearly.",
            "Shooters, battle royales & tactical multiplayer games.",
        ),
        19 => (
            "Softens sudden loud explosions and screams to protect your ears.",
            "Shooters, voice chat & late-night gaming sessions.",
        ),
        _ => (
            "Fine-tunes your sound playback in real time.",
            "Music, videos & everyday listening.",
        ),
    }
}

