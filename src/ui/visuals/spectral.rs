//! Family A: Spectral & Frequency Domain renderers (8 modes).
//! Upgraded with smooth AGC auto-gain, true decaying peak-hold caps (no phantom dashes
//! on silent bands), and a high-density transparent thermal spectrogram ramp.

use ratatui::layout::Rect;
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;

use crate::ui::theme::ThemePalette;

use super::canvas::thermal_color;
use super::VisualsDashboard;

pub(super) fn build_dynamic_x_axis(graph_w: usize, num_bars: usize, bar_pitch: f32) -> String {
    let markers: &[(&str, usize)] = &[
        ("20", 0),
        ("31", 2),
        ("63", 5),
        ("125", 8),
        ("250", 11),
        ("500", 14),
        ("1k", 17),
        ("2k", 20),
        ("4k", 23),
        ("8k", 26),
        ("16k", 29),
        ("20k", 31),
    ];

    let mut buf = vec![' '; graph_w];
    let mut last_end = 0;

    for &(label, bar_idx) in markers {
        if bar_idx >= num_bars {
            continue;
        }
        let center = ((bar_idx as f32 + 0.5) * bar_pitch).round() as usize;
        let half = label.len() / 2;
        let start = center.saturating_sub(half);
        let end = start + label.len();

        if start >= last_end && end <= graph_w {
            for (i, c) in label.chars().enumerate() {
                buf[start + i] = c;
            }
            last_end = end + 1;
        }
    }

    buf.into_iter().collect()
}

impl VisualsDashboard {
    pub(super) fn render_spectrum_32(
        &self,
        f: &mut ratatui::Frame,
        area: Rect,
        theme: &ThemePalette,
        spectrum: &[f32; 32],
    ) {
        if area.height < 3 || area.width < 8 {
            return;
        }
        let w = area.width as usize;
        let h = area.height as usize;
        let blocks = [" ", "▁", "▂", "▃", "▄", "▅", "▆", "▇", "█"];

        let show_axis = w >= 36;
        let axis_w = if show_axis { 5 } else { 0 };
        let graph_w = w.saturating_sub(axis_w);
        let show_freqs = h >= 6;
        let graph_h = if show_freqs { h.saturating_sub(1) } else { h };

        let num_bars = 32.min(graph_w / 2).max(1);
        let bar_pitch = (graph_w as f32 / num_bars as f32).max(1.0);
        let gap_mod = bar_pitch.round().max(1.0) as usize;
        let agc = self.agc_norm_spectrum(spectrum);

        let mut lines = Vec::with_capacity(h);
        for row in 0..graph_h {
            let row_idx = graph_h - 1 - row;
            let mut spans = Vec::with_capacity(w);

            if show_axis {
                let top_db = self.agc_ceiling.round() as i32;
                let db_label = if row == 0 {
                    format!("{:>3}d┤", top_db)
                } else if row == graph_h / 2 {
                    format!("{:>4}┤", top_db - 22)
                } else if row == graph_h - 1 {
                    "-58 ┤".to_string()
                } else {
                    "    │".to_string()
                };
                spans.push(Span::styled(db_label, Style::default().fg(Color::DarkGray)));
            }

            for col in 0..graph_w {
                let bar_idx = ((col as f32 / bar_pitch) as usize).min(31);
                let col_in_bar = col % gap_mod;
                let is_gap = bar_pitch >= 2.0 && col_in_bar == gap_mod.saturating_sub(1);

                if is_gap {
                    spans.push(Span::styled(" ", Style::default()));
                    continue;
                }

                let norm = agc[bar_idx].clamp(0.0, 1.0);
                let peak_norm = self.agc_norm_db(self.peak_hold_32[bar_idx]);
                let full_eighths = (norm * (graph_h as f32) * 8.0) as usize;
                let step_in_row = full_eighths.saturating_sub(row_idx * 8).min(8);

                let row_pct = row_idx as f32 / graph_h.max(1) as f32;
                let color = if row_pct > 0.82 {
                    Color::Rgb(255, 64, 110)
                } else if row_pct > 0.55 {
                    theme.accent
                } else if row_pct > 0.25 {
                    theme.secondary
                } else {
                    theme.primary
                };

                let peak_row = (peak_norm * (graph_h as f32)).floor() as usize;
                let (ch, cell_style) = if step_in_row > 0 {
                    (blocks[step_in_row], Style::default().fg(color))
                } else if peak_norm > 0.08
                    && peak_norm > norm + 0.02
                    && row_idx == peak_row
                    && peak_row < graph_h
                {
                    (
                        "▔",
                        Style::default()
                            .fg(Color::Yellow)
                            .add_modifier(Modifier::BOLD),
                    )
                } else if row_idx > 0 && row_idx % (graph_h / 3).max(2) == 0 && col % 4 == 0 {
                    ("·", Style::default().fg(Color::Rgb(60, 66, 86)))
                } else {
                    (" ", Style::default())
                };
                spans.push(Span::styled(ch, cell_style));
            }
            lines.push(Line::from(spans));
        }

        if show_freqs {
            let mut f_spans = Vec::new();
            if show_axis {
                f_spans.push(Span::styled("     ", Style::default().fg(Color::DarkGray)));
            }
            let freq_line = build_dynamic_x_axis(graph_w, num_bars, bar_pitch);
            f_spans.push(Span::styled(
                freq_line,
                Style::default()
                    .fg(Color::DarkGray)
                    .add_modifier(Modifier::DIM),
            ));
            lines.push(Line::from(f_spans));
        }

        f.render_widget(Paragraph::new(lines), area);
    }

    pub(super) fn render_spectrum_64(
        &self,
        f: &mut ratatui::Frame,
        area: Rect,
        theme: &ThemePalette,
        spectrum: &[f32; 32],
    ) {
        if area.height < 3 || area.width < 8 {
            return;
        }
        let agc = self.agc_norm_spectrum(spectrum);
        let mut interp = [0.0f32; 64];
        let mut peak_interp = [0.0f32; 64];
        for i in 0..64 {
            let pos = i as f32 * 31.0 / 63.0;
            let b0 = pos.floor() as usize;
            let b1 = (b0 + 1).min(31);
            let frac = pos - b0 as f32;
            interp[i] = agc[b0] + (agc[b1] - agc[b0]) * frac;
            let p0 = self.agc_norm_db(self.peak_hold_32[b0]);
            let p1 = self.agc_norm_db(self.peak_hold_32[b1]);
            peak_interp[i] = p0 + (p1 - p0) * frac;
        }
        let w = area.width as usize;
        let h = area.height as usize;
        let blocks = [" ", "▁", "▂", "▃", "▄", "▅", "▆", "▇", "█"];

        let show_axis = w >= 40;
        let axis_w = if show_axis { 5 } else { 0 };
        let graph_w = w.saturating_sub(axis_w);
        let show_freqs = h >= 6;
        let graph_h = if show_freqs { h.saturating_sub(1) } else { h };

        let mut lines = Vec::with_capacity(h);
        for row in 0..graph_h {
            let row_idx = graph_h - 1 - row;
            let mut spans = Vec::with_capacity(w);

            if show_axis {
                let top_db = self.agc_ceiling.round() as i32;
                let db_label = if row == 0 {
                    format!("{:>3}d┤", top_db)
                } else if row == graph_h / 2 {
                    format!("{:>4}┤", top_db - 22)
                } else if row == graph_h - 1 {
                    "-58 ┤".to_string()
                } else {
                    "    │".to_string()
                };
                spans.push(Span::styled(db_label, Style::default().fg(Color::DarkGray)));
            }

            for col in 0..graph_w {
                let src_idx = ((col * 64) / graph_w.max(1)).min(63);
                let norm = interp[src_idx].clamp(0.0, 1.0);
                let peak_norm = peak_interp[src_idx].clamp(0.0, 1.0);
                let full_eighths = (norm * (graph_h as f32) * 8.0) as usize;
                let step_in_row = full_eighths.saturating_sub(row_idx * 8).min(8);

                let row_pct = row_idx as f32 / graph_h.max(1) as f32;
                let color = if row_pct > 0.82 {
                    Color::Rgb(255, 64, 110)
                } else if row_pct > 0.55 {
                    theme.accent
                } else if row_pct > 0.25 {
                    theme.secondary
                } else {
                    theme.primary
                };

                let peak_row = (peak_norm * (graph_h as f32)).floor() as usize;
                let (ch, cell_style) = if step_in_row > 0 {
                    (blocks[step_in_row], Style::default().fg(color))
                } else if peak_norm > 0.08
                    && peak_norm > norm + 0.02
                    && row_idx == peak_row
                    && peak_row < graph_h
                {
                    (
                        "▔",
                        Style::default()
                            .fg(Color::Yellow)
                            .add_modifier(Modifier::BOLD),
                    )
                } else {
                    (" ", Style::default())
                };
                spans.push(Span::styled(ch, cell_style));
            }
            lines.push(Line::from(spans));
        }

        if show_freqs {
            let mut f_spans = Vec::new();
            if show_axis {
                f_spans.push(Span::styled("     ", Style::default().fg(Color::DarkGray)));
            }
            let freq_line = build_dynamic_x_axis(graph_w, 32, graph_w as f32 / 32.0);
            f_spans.push(Span::styled(
                freq_line,
                Style::default()
                    .fg(Color::DarkGray)
                    .add_modifier(Modifier::DIM),
            ));
            lines.push(Line::from(f_spans));
        }

        f.render_widget(Paragraph::new(lines), area);
    }

    pub(super) fn render_spectrum_128(
        &self,
        f: &mut ratatui::Frame,
        area: Rect,
        theme: &ThemePalette,
        spectrum: &[f32; 32],
    ) {
        if area.height < 2 || area.width < 4 {
            return;
        }
        let w = area.width as usize;
        let h = area.height as usize;
        let agc = self.agc_norm_spectrum(spectrum);
        let blocks = [" ", "▁", "▂", "▃", "▄", "▅", "▆", "▇", "█"];
        let mut lines = Vec::with_capacity(h);
        for row in 0..h {
            let row_idx = h - 1 - row;
            let mut spans = Vec::with_capacity(w);
            for col in 0..w {
                let pos = col as f32 * 31.0 / (w - 1).max(1) as f32;
                let b0 = pos.floor() as usize;
                let b1 = (b0 + 1).min(31);
                let frac = pos - b0 as f32;
                let norm = (agc[b0] + (agc[b1] - agc[b0]) * frac).clamp(0.0, 1.0);
                let p0 = self.agc_norm_db(self.peak_hold_32[b0]);
                let p1 = self.agc_norm_db(self.peak_hold_32[b1]);
                let peak_norm = (p0 + (p1 - p0) * frac).clamp(0.0, 1.0);

                let full_eighths = (norm * (h as f32) * 8.0) as usize;
                let step_in_row = full_eighths.saturating_sub(row_idx * 8).min(8);

                let row_pct = row_idx as f32 / h.max(1) as f32;
                let color = if row_pct > 0.85 {
                    Color::Rgb(255, 64, 110)
                } else if row_pct > 0.60 {
                    theme.accent
                } else if row_pct > 0.30 {
                    theme.secondary
                } else {
                    theme.primary
                };

                let peak_row = (peak_norm * (h as f32)).floor() as usize;
                let (ch, cell_style) = if step_in_row > 0 {
                    (blocks[step_in_row], Style::default().fg(color))
                } else if peak_norm > 0.08
                    && peak_norm > norm + 0.02
                    && row_idx == peak_row
                    && peak_row < h
                {
                    (
                        "▔",
                        Style::default()
                            .fg(Color::Yellow)
                            .add_modifier(Modifier::BOLD),
                    )
                } else {
                    (" ", Style::default())
                };
                spans.push(Span::styled(ch, cell_style));
            }
            lines.push(Line::from(spans));
        }
        f.render_widget(Paragraph::new(lines), area);
    }

    pub(super) fn render_waterfall(
        &mut self,
        f: &mut ratatui::Frame,
        area: Rect,
        _theme: &ThemePalette,
        _spectrum: &[f32; 32],
    ) {
        if area.height < 2 || area.width < 4 {
            return;
        }
        let w = area.width as usize;
        let h = area.height as usize;
        let mut lines = Vec::with_capacity(h);
        for row in 0..h {
            let hist = self.waterfall_history.get(row);
            let mut spans = Vec::with_capacity(w);
            for col in 0..w {
                if let Some(h_data) = hist {
                    let bin = ((col * 32) / w.max(1)).min(31);
                    let db = h_data.get(bin).copied().unwrap_or(-60.0).clamp(-58.0, 0.0);
                    let norm = ((db + 58.0) / 58.0).clamp(0.0, 1.0);
                    let color = thermal_color(norm);

                    let ch = if norm < 0.06 {
                        " "
                    } else if norm < 0.22 {
                        "·"
                    } else if norm < 0.42 {
                        "░"
                    } else if norm < 0.64 {
                        "▒"
                    } else if norm < 0.84 {
                        "▓"
                    } else {
                        "█"
                    };
                    let style = if norm >= 0.84 {
                        Style::default().fg(color).add_modifier(Modifier::BOLD)
                    } else if norm >= 0.06 {
                        Style::default().fg(color)
                    } else {
                        Style::default()
                    };
                    spans.push(Span::styled(ch, style));
                } else {
                    spans.push(Span::styled(" ", Style::default()));
                }
            }
            lines.push(Line::from(spans));
        }
        f.render_widget(Paragraph::new(lines), area);
    }

    pub(super) fn render_isometric_waterfall(
        &self,
        f: &mut ratatui::Frame,
        area: Rect,
        theme: &ThemePalette,
        spectrum: &[f32; 32],
    ) {
        if area.height < 2 || area.width < 4 {
            return;
        }
        let h = area.height as usize;
        let w = area.width as usize;
        let mut lines = Vec::with_capacity(h);
        for r in 0..h {
            let skew = (h - 1 - r) % 4;
            let mut spans = Vec::with_capacity(w);
            for c in 0..w {
                let bin = ((c + skew) * 32) / (w + 4);
                let db = spectrum[bin.min(31)].clamp(-60.0, 0.0);
                let (ch, color) = if db > -12.0 {
                    ("▲", Color::Red)
                } else if db > -24.0 {
                    ("█", theme.accent)
                } else if db > -36.0 {
                    ("▓", theme.secondary)
                } else if db > -48.0 {
                    ("▒", theme.primary)
                } else {
                    ("─", Color::DarkGray)
                };
                spans.push(Span::styled(ch, Style::default().fg(color)));
            }
            lines.push(Line::from(spans));
        }
        f.render_widget(Paragraph::new(lines), area);
    }

    pub(super) fn render_spectral_centroid(
        &self,
        f: &mut ratatui::Frame,
        area: Rect,
        theme: &ThemePalette,
        spectrum: &[f32; 32],
    ) {
        if area.height < 2 || area.width < 4 {
            return;
        }
        let mut weighted_sum = 0.0f32;
        let mut total_energy = 0.0f32;
        for (i, &db) in spectrum.iter().enumerate() {
            let lin = 10.0f32.powf((db + 60.0).max(0.0) / 20.0);
            weighted_sum += i as f32 * lin;
            total_energy += lin;
        }
        let centroid_bin = if total_energy > 0.001 {
            weighted_sum / total_energy
        } else {
            16.0
        };
        let centroid_hz = 20.0 * 1000.0_f32.powf(centroid_bin / 31.0);

        let w = area.width as usize;
        let h = area.height as usize;
        let mut lines = Vec::with_capacity(h);

        let tilt_desc = if centroid_hz > 3500.0 {
            "Air / Bright"
        } else if centroid_hz > 1000.0 {
            "Balanced Mid"
        } else {
            "Warm / Bass"
        };
        let hdr = format!(" CENTROID: {:.0} Hz ({})", centroid_hz, tilt_desc);
        lines.push(Line::from(Span::styled(
            hdr.chars().take(w).collect::<String>(),
            Style::default()
                .fg(theme.primary)
                .add_modifier(Modifier::BOLD),
        )));

        let needle_pos = ((centroid_bin / 31.0) * (w.saturating_sub(1) as f32)).round() as usize;
        let mut needle_line = String::with_capacity(w);
        for col in 0..w {
            needle_line.push(if col == needle_pos { '▼' } else { ' ' });
        }
        lines.push(Line::from(Span::styled(
            needle_line,
            Style::default()
                .fg(Color::Yellow)
                .add_modifier(Modifier::BOLD),
        )));

        let mut ruler_spans = Vec::with_capacity(w);
        for col in 0..w {
            let b = (col * 32) / w.max(1);
            let ch = if col == needle_pos {
                "◆"
            } else if col % 8 == 0 {
                "┼"
            } else {
                "─"
            };
            let color = if b < 8 {
                theme.primary
            } else if b < 20 {
                theme.secondary
            } else {
                theme.accent
            };
            ruler_spans.push(Span::styled(ch, Style::default().fg(color)));
        }
        lines.push(Line::from(ruler_spans));

        let rem_rows = h.saturating_sub(3);
        let blocks = [" ", "▁", "▂", "▃", "▄", "▅", "▆", "▇", "█"];
        let agc = self.agc_norm_spectrum(spectrum);
        for row in 0..rem_rows {
            let row_idx = rem_rows - 1 - row;
            let mut spans = Vec::with_capacity(w);
            for col in 0..w {
                let b = ((col * 32) / w.max(1)).min(31);
                let norm = agc[b];
                let full_eighths = (norm * (rem_rows as f32) * 8.0) as usize;
                let step = full_eighths.saturating_sub(row_idx * 8).min(8);
                let color = if b < 10 {
                    theme.primary
                } else if b < 22 {
                    theme.secondary
                } else {
                    theme.accent
                };
                spans.push(Span::styled(blocks[step], Style::default().fg(color)));
            }
            lines.push(Line::from(spans));
        }

        f.render_widget(Paragraph::new(lines), area);
    }

    pub(super) fn render_octave_bands(
        &self,
        f: &mut ratatui::Frame,
        area: Rect,
        theme: &ThemePalette,
        spectrum: &[f32; 32],
    ) {
        if area.height < 2 || area.width < 4 {
            return;
        }
        let bands = [
            (
                "31.5Hz",
                spectrum[1]
                    .max(spectrum[2])
                    .max(spectrum[3])
                    .clamp(-60.0, 0.0),
            ),
            (
                "63 Hz ",
                spectrum[4]
                    .max(spectrum[5])
                    .max(spectrum[6])
                    .clamp(-60.0, 0.0),
            ),
            (
                "125 Hz",
                spectrum[7]
                    .max(spectrum[8])
                    .max(spectrum[9])
                    .clamp(-60.0, 0.0),
            ),
            (
                "250 Hz",
                spectrum[10]
                    .max(spectrum[11])
                    .max(spectrum[12])
                    .clamp(-60.0, 0.0),
            ),
            (
                "500 Hz",
                spectrum[13]
                    .max(spectrum[14])
                    .max(spectrum[15])
                    .clamp(-60.0, 0.0),
            ),
            (
                "1.0kHz",
                spectrum[16]
                    .max(spectrum[17])
                    .max(spectrum[18])
                    .clamp(-60.0, 0.0),
            ),
            (
                "2.0kHz",
                spectrum[19]
                    .max(spectrum[20])
                    .max(spectrum[21])
                    .clamp(-60.0, 0.0),
            ),
            (
                "4.0kHz",
                spectrum[22]
                    .max(spectrum[23])
                    .max(spectrum[24])
                    .clamp(-60.0, 0.0),
            ),
            (
                "8.0kHz",
                spectrum[25]
                    .max(spectrum[26])
                    .max(spectrum[27])
                    .clamp(-60.0, 0.0),
            ),
            (
                "16 kHz",
                spectrum[28]
                    .max(spectrum[29])
                    .max(spectrum[30])
                    .clamp(-60.0, 0.0),
            ),
        ];

        let w = area.width as usize;
        let h = area.height as usize;
        let mut lines = Vec::with_capacity(h);
        let bar_width = w.saturating_sub(18).max(4);

        for (idx, (label, db)) in bands.iter().enumerate() {
            if idx >= h {
                break;
            }
            let norm = self.agc_norm_db(*db);
            let filled = (norm * bar_width as f32).round() as usize;
            let empty = bar_width.saturating_sub(filled);
            let bar_str = format!("[{}{}]", "█".repeat(filled), "░".repeat(empty));
            let color = if idx < 3 {
                theme.primary
            } else if idx < 7 {
                theme.secondary
            } else {
                theme.accent
            };
            lines.push(Line::from(vec![
                Span::styled(
                    format!(" {:<6} ", label),
                    Style::default().fg(theme.text).add_modifier(Modifier::BOLD),
                ),
                Span::styled(bar_str, Style::default().fg(color)),
                Span::styled(format!(" {:>+5.1}dB", db), Style::default().fg(theme.text)),
            ]));
        }

        f.render_widget(Paragraph::new(lines), area);
    }

    pub(super) fn render_spectral_flatness(
        &self,
        f: &mut ratatui::Frame,
        area: Rect,
        theme: &ThemePalette,
        spectrum: &[f32; 32],
    ) {
        if area.height < 2 || area.width < 4 {
            return;
        }
        let mut log_sum = 0.0f32;
        let mut arith_sum = 0.0f32;
        for &db in spectrum {
            let p = 10.0f32.powf((db + 60.0).max(0.0) / 10.0) + 1e-6;
            log_sum += p.ln();
            arith_sum += p;
        }
        let geo_mean = (log_sum / 32.0).exp();
        let arith_mean = arith_sum / 32.0;
        let flatness = (geo_mean / arith_mean.max(1e-6)).clamp(0.0, 1.0);
        let tonality = 1.0 - flatness;

        let w = area.width as usize;
        let h = area.height as usize;
        let mut lines = Vec::with_capacity(h);

        let hdr = format!(
            " FLATNESS: {:.3} (Tonal {:.0}%)",
            flatness,
            tonality * 100.0
        );
        lines.push(Line::from(Span::styled(
            hdr.chars().take(w).collect::<String>(),
            Style::default()
                .fg(theme.primary)
                .add_modifier(Modifier::BOLD),
        )));

        let bar_w = w.saturating_sub(16).max(6);
        let flat_w = (flatness * bar_w as f32).round() as usize;
        let empty_w = bar_w.saturating_sub(flat_w);
        let bar_str = format!("[{}{}]", "█".repeat(flat_w), "░".repeat(empty_w));
        lines.push(Line::from(vec![
            Span::styled(" TONAL ", Style::default().fg(theme.success)),
            Span::styled(bar_str, Style::default().fg(theme.accent)),
            Span::styled(" NOISE ", Style::default().fg(Color::Red)),
        ]));

        let rem_rows = h.saturating_sub(2);
        let blocks = [" ", "▁", "▂", "▃", "▄", "▅", "▆", "▇", "█"];
        let agc = self.agc_norm_spectrum(spectrum);
        for row in 0..rem_rows {
            let row_idx = rem_rows - 1 - row;
            let mut spans = Vec::with_capacity(w);
            for col in 0..w {
                let b = ((col * 32) / w.max(1)).min(31);
                let norm = agc[b];
                let full_eighths = (norm * (rem_rows as f32) * 8.0) as usize;
                let step = full_eighths.saturating_sub(row_idx * 8).min(8);
                let color = if tonality > 0.5 {
                    theme.secondary
                } else {
                    theme.primary
                };
                spans.push(Span::styled(blocks[step], Style::default().fg(color)));
            }
            lines.push(Line::from(spans));
        }

        f.render_widget(Paragraph::new(lines), area);
    }
}
