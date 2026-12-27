//! Family B: Stereo Imaging & Spatial renderers (6 modes).
//! Upgrades Lissajous Phase Scope to high-resolution 2x4 BrailleCanvas with concentric rings,
//! fading phosphor trail, and width-safe status header.

use ratatui::layout::Rect;
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;

use crate::ui::theme::ThemePalette;

use super::canvas::{brighten_rgb, gradient_rgb, BrailleCanvas};
use super::VisualsDashboard;

impl VisualsDashboard {
    pub(super) fn render_phase_scope(
        &self,
        f: &mut ratatui::Frame,
        area: Rect,
        theme: &ThemePalette,
        phase: f32,
        peak_l: f32,
        peak_r: f32,
    ) {
        if area.height < 3 || area.width < 6 {
            return;
        }
        let w = area.width as usize;

        // Width-safe status header on row 0
        let width_label = if phase >= 0.80 {
            "Mono"
        } else if phase >= 0.35 {
            "Stereo"
        } else if phase >= 0.0 {
            "Wide"
        } else {
            "Phase!"
        };
        let header_full = format!(
            " r = {:+.2} {} | L:{:>5.1} R:{:>5.1} dB",
            phase, width_label, peak_l, peak_r
        );
        let header_short = format!(" r = {:+.2} {}", phase, width_label);
        let hdr = if header_full.chars().count() <= w {
            header_full
        } else {
            header_short.chars().take(w).collect()
        };
        let hdr_rect = Rect::new(area.x, area.y, area.width, 1);
        f.render_widget(
            Paragraph::new(Line::from(Span::styled(
                hdr,
                Style::default()
                    .fg(if phase >= 0.0 {
                        theme.primary
                    } else {
                        Color::Rgb(255, 64, 110)
                    })
                    .add_modifier(Modifier::BOLD),
            ))),
            hdr_rect,
        );

        let plot_area = Rect::new(
            area.x,
            area.y + 1,
            area.width,
            area.height.saturating_sub(1),
        );
        if plot_area.height == 0 || plot_area.width == 0 {
            return;
        }

        let mut canvas = BrailleCanvas::new(plot_area.width as usize, plot_area.height as usize);
        let pw = canvas.pixel_width() as f32;
        let ph = canvas.pixel_height() as f32;
        let cx = pw * 0.5;
        let cy = ph * 0.5;
        let rx = (cx * 0.88).max(2.0);
        let ry = (cy * 0.88).max(2.0);

        // Subtle concentric rings + crosshairs
        let ref_col = Color::Rgb(78, 86, 112);
        canvas.draw_ellipse(cx, cy, rx, ry, ref_col, 1);
        canvas.draw_ellipse(cx, cy, rx * 0.5, ry * 0.5, ref_col, 1);
        canvas.draw_line_prio(cx, 0.0, cx, ph - 1.0, ref_col, 1);
        canvas.draw_line_prio(0.0, cy, pw - 1.0, cy, ref_col, 1);

        // Smooth fading phosphor trail
        const TRAIL_STOPS: &[(u8, u8, u8)] = &[
            (56, 189, 248),
            (0, 240, 255),
            (255, 0, 127),
            (254, 240, 138),
        ];
        let trail_len = self.lissajous_trail.len();
        for (i, &(tx, ty)) in self.lissajous_trail.iter().enumerate() {
            let age_t = if trail_len > 1 {
                i as f32 / (trail_len - 1) as f32
            } else {
                1.0
            };
            let px = (cx + tx * rx * 0.92).round() as isize;
            let py = (cy - ty * ry * 0.92).round() as isize;
            let col = brighten_rgb(gradient_rgb(TRAIL_STOPS, age_t), age_t * 0.25);
            canvas.set_prio(px, py, col, 2 + (age_t * 2.0) as u8);
        }

        // Active glowing Lissajous curve
        let amp = ((peak_l.max(peak_r) + 58.0) / 58.0).clamp(0.18, 1.0);
        let t = self.anim_phase as f32;
        let spread = (1.0 - phase * 0.45).clamp(0.22, 1.25);
        let steps = 140usize;
        for i in 0..steps {
            let theta = (i as f32 / steps as f32) * std::f32::consts::TAU;
            let x = (theta + t * 1.1).sin() * rx * amp * spread;
            let y = (theta + phase * 1.57 - t * 0.7).cos() * ry * amp;
            let px = (cx + x).round() as isize;
            let py = (cy - y).round() as isize;
            let c = gradient_rgb(TRAIL_STOPS, (i as f32 / steps as f32).clamp(0.0, 1.0));
            canvas.set_prio(px, py, c, 4);
        }

        canvas.render(f, plot_area);
    }

    pub(super) fn render_polar_soundstage(
        &self,
        f: &mut ratatui::Frame,
        area: Rect,
        theme: &ThemePalette,
        peak_l: f32,
        peak_r: f32,
        phase: f32,
    ) {
        if area.height < 3 || area.width < 6 {
            return;
        }
        let h = area.height as usize;
        let w = area.width as usize;
        let mut grid = vec![vec![(' ', Style::default()); w]; h];

        let center_x = w / 2;
        let center_y = h.saturating_sub(1);
        let balance = (peak_r - peak_l).clamp(-12.0, 12.0) / 12.0;
        let bal_angle = balance * 55.0;
        let spread_angle = 15.0 + (1.0 - phase).clamp(0.0, 1.5) * 45.0;

        for y in 1..h {
            for x in 0..w {
                let dx = (x as f32 - center_x as f32) / (center_x.max(1) as f32);
                let dy = (center_y as f32 - y as f32) / (center_y.max(1) as f32);
                let dist = (dx * dx + dy * dy).sqrt();
                let angle = dx.atan2(dy) * 180.0 / std::f32::consts::PI;

                if (dist - 1.0).abs() < 0.08 {
                    grid[y][x] = ('─', Style::default().fg(Color::DarkGray));
                } else if (dist - 0.55).abs() < 0.06 {
                    grid[y][x] = ('·', Style::default().fg(Color::DarkGray));
                } else if dist < 1.0 {
                    let diff = (angle - bal_angle).abs();
                    if diff < spread_angle {
                        let energy_norm = (1.0 - diff / spread_angle) * (1.0 - dist * 0.4);
                        if energy_norm > 0.75 {
                            grid[y][x] = ('█', Style::default().fg(Color::Rgb(255, 64, 110)));
                        } else if energy_norm > 0.50 {
                            grid[y][x] = ('▓', Style::default().fg(theme.accent));
                        } else if energy_norm > 0.25 {
                            grid[y][x] = ('▒', Style::default().fg(theme.secondary));
                        } else {
                            grid[y][x] = ('░', Style::default().fg(theme.primary));
                        }
                    }
                }
            }
        }

        grid[center_y][center_x] = (
            '▲',
            Style::default()
                .fg(theme.primary)
                .add_modifier(Modifier::BOLD),
        );
        if center_x >= 12 && center_x + 12 < w {
            for (i, c) in "[-90 L]".chars().enumerate() {
                grid[center_y][i + 1] = (c, Style::default().fg(theme.text_dim));
            }
            for (i, c) in "[R +90]".chars().enumerate() {
                let x = w.saturating_sub(9) + i;
                if x < w {
                    grid[center_y][x] = (c, Style::default().fg(theme.text_dim));
                }
            }
        }

        let status_str = format!(
            " POLAR STAGE: Pan {:+.1} deg | Spread: {:.0} deg | r: {:+.2}",
            bal_angle,
            spread_angle * 2.0,
            phase
        );
        for (i, ch) in status_str.chars().enumerate().take(w) {
            grid[0][i] = (
                ch,
                Style::default()
                    .fg(theme.primary)
                    .add_modifier(Modifier::BOLD),
            );
        }

        let lines: Vec<Line> = grid
            .into_iter()
            .map(|row| {
                Line::from(
                    row.into_iter()
                        .map(|(ch, st)| Span::styled(ch.to_string(), st))
                        .collect::<Vec<_>>(),
                )
            })
            .collect();
        f.render_widget(Paragraph::new(lines), area);
    }

    pub(super) fn render_stereo_correlation(
        &self,
        f: &mut ratatui::Frame,
        area: Rect,
        theme: &ThemePalette,
        phase: f32,
    ) {
        if area.height < 3 || area.width < 6 {
            return;
        }
        let w = area.width as usize;
        let h = area.height as usize;
        let mut lines = Vec::with_capacity(h);

        let coherence_str = if phase >= 0.80 {
            "MONO COHERENT"
        } else if phase >= 0.40 {
            "STABLE STEREO"
        } else if phase >= 0.0 {
            "WIDE STEREO"
        } else {
            "OUT-OF-PHASE!"
        };
        let verdict_color = if phase >= 0.40 {
            theme.success
        } else if phase >= 0.0 {
            theme.warning
        } else {
            Color::Red
        };
        let hdr = format!(" CORR: {:>+5.2} [{}]", phase, coherence_str);
        lines.push(Line::from(Span::styled(
            hdr.chars().take(w).collect::<String>(),
            Style::default()
                .fg(verdict_color)
                .add_modifier(Modifier::BOLD),
        )));

        let gauge_w = w.saturating_sub(14).max(6);
        let pos = (((phase + 1.0) / 2.0) * (gauge_w.saturating_sub(1) as f32)).round() as usize;
        let mut gauge_spans = Vec::new();
        gauge_spans.push(Span::styled(" -1 [", Style::default().fg(Color::Red)));
        for col in 0..gauge_w {
            if col == pos {
                gauge_spans.push(Span::styled(
                    "▲",
                    Style::default()
                        .fg(Color::Yellow)
                        .add_modifier(Modifier::BOLD),
                ));
            } else if col == gauge_w / 2 {
                gauge_spans.push(Span::styled("┼", Style::default().fg(Color::White)));
            } else if col < gauge_w / 2 {
                gauge_spans.push(Span::styled("─", Style::default().fg(Color::Red)));
            } else {
                gauge_spans.push(Span::styled("─", Style::default().fg(theme.success)));
            }
        }
        gauge_spans.push(Span::styled("] +1", Style::default().fg(theme.success)));
        lines.push(Line::from(gauge_spans));

        let rem_rows = h.saturating_sub(2);
        for r in 0..rem_rows {
            let hist_phase = self.correlation_history.get(r).copied().unwrap_or(phase);
            let bar_w = w.saturating_sub(14).max(4);
            let h_pos =
                (((hist_phase + 1.0) / 2.0) * (bar_w.saturating_sub(1) as f32)).round() as usize;
            let mut strip_spans = Vec::new();
            strip_spans.push(Span::styled(
                format!(" T-{:<2}[", r),
                Style::default().fg(theme.text_dim),
            ));
            for c in 0..bar_w {
                if c == h_pos {
                    strip_spans.push(Span::styled(
                        "█",
                        Style::default().fg(if hist_phase >= 0.4 {
                            theme.success
                        } else {
                            Color::Red
                        }),
                    ));
                } else if c == bar_w / 2 {
                    strip_spans.push(Span::styled("│", Style::default().fg(Color::DarkGray)));
                } else {
                    strip_spans.push(Span::styled("·", Style::default().fg(Color::DarkGray)));
                }
            }
            strip_spans.push(Span::styled(
                format!("]{:>+4.2}", hist_phase),
                Style::default().fg(theme.text_dim),
            ));
            lines.push(Line::from(strip_spans));
        }

        f.render_widget(Paragraph::new(lines), area);
    }

    pub(super) fn render_mid_side_ratio(
        &self,
        f: &mut ratatui::Frame,
        area: Rect,
        theme: &ThemePalette,
        peak_l: f32,
        peak_r: f32,
    ) {
        if area.height < 3 || area.width < 6 {
            return;
        }
        let mid = (peak_l + peak_r) / 2.0;
        let side = (peak_l - peak_r).abs();
        let total = mid.abs() + side.abs() + 1e-4;
        let mid_ratio = (mid.abs() / total).clamp(0.0, 1.0);
        let side_ratio = 1.0 - mid_ratio;

        let w = area.width as usize;
        let h = area.height as usize;
        let mut lines = Vec::with_capacity(h);

        let hdr = format!(
            " M/S: M {:>4.1}dB ({:.0}%)  S {:>4.1}dB ({:.0}%)",
            mid,
            mid_ratio * 100.0,
            side,
            side_ratio * 100.0
        );
        lines.push(Line::from(Span::styled(
            hdr.chars().take(w).collect::<String>(),
            Style::default()
                .fg(theme.primary)
                .add_modifier(Modifier::BOLD),
        )));

        let bar_w = w.saturating_sub(18).max(4);
        let mid_filled = (mid_ratio * bar_w as f32).round() as usize;
        let mid_empty = bar_w.saturating_sub(mid_filled);
        lines.push(Line::from(vec![
            Span::styled(" MID:  ", Style::default().fg(theme.text)),
            Span::styled(
                format!("[{}{}]", "█".repeat(mid_filled), "░".repeat(mid_empty)),
                Style::default().fg(theme.primary),
            ),
            Span::styled(
                format!(" {:>4.0}%", mid_ratio * 100.0),
                Style::default().fg(theme.text),
            ),
        ]));

        let side_filled = (side_ratio * bar_w as f32).round() as usize;
        let side_empty = bar_w.saturating_sub(side_filled);
        lines.push(Line::from(vec![
            Span::styled(" SIDE: ", Style::default().fg(theme.text)),
            Span::styled(
                format!("[{}{}]", "█".repeat(side_filled), "░".repeat(side_empty)),
                Style::default().fg(theme.accent),
            ),
            Span::styled(
                format!(" {:>4.0}%", side_ratio * 100.0),
                Style::default().fg(theme.text),
            ),
        ]));

        let mono_safe = if side_ratio > 0.65 {
            "Heavy Side"
        } else {
            "Mono Safe"
        };
        lines.push(Line::from(vec![
            Span::styled(" CHECK: ", Style::default().fg(theme.text_dim)),
            Span::styled(
                mono_safe,
                Style::default()
                    .fg(if side_ratio > 0.65 {
                        Color::Red
                    } else {
                        theme.success
                    })
                    .add_modifier(Modifier::BOLD),
            ),
        ]));

        let rem_rows = h.saturating_sub(4);
        let blocks = [" ", "▁", "▂", "▃", "▄", "▅", "▆", "▇", "█"];
        for r in 0..rem_rows {
            let row_idx = rem_rows - 1 - r;
            let mut spans = Vec::with_capacity(w);
            for c in 0..w {
                let is_mid_side = c < w / 2;
                let ratio = if is_mid_side { mid_ratio } else { side_ratio };
                let full_steps = (ratio * rem_rows as f32 * 8.0) as usize;
                let step = full_steps.saturating_sub(row_idx * 8).min(8);
                let color = if is_mid_side {
                    theme.primary
                } else {
                    theme.accent
                };
                spans.push(Span::styled(blocks[step], Style::default().fg(color)));
            }
            lines.push(Line::from(spans));
        }

        f.render_widget(Paragraph::new(lines), area);
    }

    pub(super) fn render_binaural_aperture(
        &self,
        f: &mut ratatui::Frame,
        area: Rect,
        theme: &ThemePalette,
        phase: f32,
    ) {
        if area.height < 3 || area.width < 6 {
            return;
        }
        let w = area.width as usize;
        let h = area.height as usize;
        let mut lines = Vec::with_capacity(h);

        let max_spread = w.saturating_sub(18) / 2;
        let spread = (((phase.max(0.0) + 0.3) * 16.0) as usize).min(max_spread);

        let hdr = format!(" STEREO APERTURE (Illustrative) | r = {:+.2}", phase);
        lines.push(Line::from(Span::styled(
            hdr.chars().take(w).collect::<String>(),
            Style::default()
                .fg(theme.primary)
                .add_modifier(Modifier::BOLD),
        )));

        let pad = w.saturating_sub(spread * 2 + 16) / 2;
        let line_str = format!(
            "{}[L] <{} (YOU) {}> [R]",
            " ".repeat(pad),
            "═".repeat(spread),
            "═".repeat(spread)
        );
        lines.push(Line::from(Span::styled(
            line_str.chars().take(w).collect::<String>(),
            Style::default()
                .fg(theme.accent)
                .add_modifier(Modifier::BOLD),
        )));

        let rem_rows = h.saturating_sub(2);
        for r in 0..rem_rows {
            let row_pct = (r + 1) as f32 / rem_rows.max(1) as f32;
            let cur_spread = (spread as f32 * row_pct) as usize;
            let cur_pad = w.saturating_sub(cur_spread * 2 + 3) / 2;
            let mut spans = Vec::new();
            spans.push(Span::raw(" ".repeat(cur_pad)));
            spans.push(Span::styled("╭", Style::default().fg(theme.primary)));
            spans.push(Span::styled(
                "─".repeat(cur_spread),
                Style::default().fg(theme.secondary),
            ));
            spans.push(Span::styled("◆", Style::default().fg(theme.accent)));
            spans.push(Span::styled(
                "─".repeat(cur_spread),
                Style::default().fg(theme.secondary),
            ));
            spans.push(Span::styled("╮", Style::default().fg(theme.primary)));
            lines.push(Line::from(spans));
        }

        f.render_widget(Paragraph::new(lines), area);
    }

    pub(super) fn render_diamond_vectorscope(
        &self,
        f: &mut ratatui::Frame,
        area: Rect,
        theme: &ThemePalette,
        peak_l: f32,
        peak_r: f32,
        phase: f32,
    ) {
        if area.height < 3 || area.width < 6 {
            return;
        }
        let h = area.height as usize;
        let w = area.width as usize;
        let mut grid = vec![vec![(' ', Style::default()); w]; h];
        let mid_y = h / 2;
        let mid_x = w / 2;

        let radius_y = mid_y.saturating_sub(1);
        let radius_x = (radius_y * 2).min(mid_x.saturating_sub(1));

        for i in 0..=radius_y {
            let dx = (i * radius_x) / radius_y.max(1);
            let y_top = mid_y.saturating_sub(i);
            let y_bot = (mid_y + i).min(h.saturating_sub(1));
            let x_left = mid_x.saturating_sub(dx);
            let x_right = (mid_x + dx).min(w.saturating_sub(1));

            grid[y_top][x_left] = ('╱', Style::default().fg(Color::DarkGray));
            grid[y_top][x_right] = ('╲', Style::default().fg(Color::DarkGray));
            grid[y_bot][x_left] = ('╲', Style::default().fg(Color::DarkGray));
            grid[y_bot][x_right] = ('╱', Style::default().fg(Color::DarkGray));
        }

        grid[mid_y.saturating_sub(radius_y)][mid_x] = ('▲', Style::default().fg(theme.primary));
        grid[(mid_y + radius_y).min(h - 1)][mid_x] = ('▼', Style::default().fg(theme.primary));
        grid[mid_y][mid_x.saturating_sub(radius_x)] = ('◄', Style::default().fg(theme.accent));
        grid[mid_y][(mid_x + radius_x).min(w - 1)] = ('►', Style::default().fg(theme.accent));

        let num_cloud = (w * 2).clamp(40, 160);
        let amp = ((peak_l.max(peak_r) + 60.0) / 60.0).clamp(0.1, 1.0);
        let balance = (peak_r - peak_l).clamp(-12.0, 12.0) / 12.0;

        for k in 0..num_cloud {
            let angle = k as f32 * std::f32::consts::TAU / num_cloud as f32;
            let rx = (angle.cos() * radius_x as f32 * amp * (1.0 - phase * 0.4) + balance * 6.0)
                as isize;
            let ry = (angle.sin() * radius_y as f32 * amp) as isize;
            let cx = (mid_x as isize + rx).clamp(0, w as isize - 1) as usize;
            let cy = (mid_y as isize - ry).clamp(1, h as isize - 1) as usize;
            let (cloud_ch, cloud_color) = if k % 3 == 0 {
                ('█', Color::Rgb(255, 64, 110))
            } else if k % 2 == 0 {
                ('●', theme.accent)
            } else {
                ('·', theme.secondary)
            };
            grid[cy][cx] = (cloud_ch, Style::default().fg(cloud_color));
        }

        let status_str = format!(
            " DIAMOND SCOPE: L:{:>4.1} R:{:>4.1} dB | r:{:+.2}",
            peak_l, peak_r, phase
        );
        for (i, ch) in status_str.chars().enumerate().take(w) {
            grid[0][i] = (
                ch,
                Style::default()
                    .fg(theme.primary)
                    .add_modifier(Modifier::BOLD),
            );
        }

        let lines: Vec<Line> = grid
            .into_iter()
            .map(|row| {
                Line::from(
                    row.into_iter()
                        .map(|(ch, st)| Span::styled(ch.to_string(), st))
                        .collect::<Vec<_>>(),
                )
            })
            .collect();
        f.render_widget(Paragraph::new(lines), area);
    }
}
