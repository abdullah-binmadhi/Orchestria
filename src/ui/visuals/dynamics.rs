//! Family C: Dynamics, Loudness & Metering renderers (6 modes).
//! Fixes Analog VU clipping (`width - 17` bar math + responsive scale), adds decaying peak ticks,
//! L/R balance strip, and fills the lower half with a live Braille stereo loudness ribbon.

use ratatui::layout::Rect;
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;

use crate::ui::theme::ThemePalette;

use super::canvas::{gradient_rgb, BrailleCanvas};
use super::VisualsDashboard;

impl VisualsDashboard {
    pub(super) fn render_analog_vu(
        &self,
        f: &mut ratatui::Frame,
        area: Rect,
        theme: &ThemePalette,
        peak_l: f32,
        peak_r: f32,
    ) {
        if area.height < 2 || area.width < 12 {
            return;
        }
        let w = area.width as usize;
        let h = area.height as usize;

        // Exact overhead: " L [" (4) + "] " (2) + "-12.3dB" (7) = 13 chars on compact tiles,
        // or " CH-L: [" (8) + "] " (2) + "-12.3dB" (7) = 17 chars on normal tiles.
        let use_short_label = w < 30;
        let (lbl_l, lbl_r, bar_overhead) = if use_short_label {
            (" L [", " R [", 13usize)
        } else {
            (" CH-L: [", " CH-R: [", 17usize)
        };
        let bar_w = w.saturating_sub(bar_overhead).max(4);

        let build_meter_line =
            |prefix: &str, db: f32, hold_db: f32, base_col: Color| -> Line<'static> {
                let norm = ((db + 48.0) / 48.0).clamp(0.0, 1.0);
                let hold_norm = ((hold_db + 48.0) / 48.0).clamp(0.0, 1.0);
                let filled = (norm * bar_w as f32).round() as usize;
                let hold_col =
                    ((hold_norm * bar_w as f32).round() as usize).min(bar_w.saturating_sub(1));

                let mut spans = Vec::with_capacity(bar_w + 4);
                spans.push(Span::styled(
                    prefix.to_string(),
                    Style::default().fg(base_col).add_modifier(Modifier::BOLD),
                ));
                for i in 0..bar_w {
                    if i < filled {
                        let t = i as f32 / bar_w.max(1) as f32;
                        let c = if t > 0.88 {
                            Color::Rgb(255, 64, 110)
                        } else if t > 0.72 {
                            theme.accent
                        } else {
                            base_col
                        };
                        spans.push(Span::styled("█", Style::default().fg(c)));
                    } else if hold_norm > 0.05 && i == hold_col {
                        spans.push(Span::styled(
                            "│",
                            Style::default()
                                .fg(Color::Yellow)
                                .add_modifier(Modifier::BOLD),
                        ));
                    } else {
                        spans.push(Span::styled(
                            "·",
                            Style::default().fg(Color::Rgb(60, 66, 86)),
                        ));
                    }
                }
                let db_text = format!("] {:>5.1}dB", db.clamp(-99.9, 9.9));
                spans.push(Span::styled(db_text, Style::default().fg(theme.text)));
                Line::from(spans)
            };

        // Responsive scale line that never clips -6dB to -6d
        let label_start = if use_short_label { 4 } else { 8 };
        let mut scale_chars = vec![' '; w];
        let marks: &[(&str, f32)] = if bar_w >= 34 {
            &[
                ("-48", 0.0),
                ("-36", 0.25),
                ("-24", 0.50),
                ("-12", 0.75),
                ("-6", 0.875),
                ("0dB", 1.0),
            ]
        } else if bar_w >= 18 {
            &[("-48", 0.0), ("-24", 0.50), ("-12", 0.75), ("0dB", 1.0)]
        } else {
            &[("-48", 0.0), ("-12", 0.75), ("0dB", 1.0)]
        };
        let mut last_end = 0usize;
        for &(lbl, frac) in marks {
            let center = label_start + (frac * (bar_w.saturating_sub(1)) as f32).round() as usize;
            let start = if (frac - 1.0).abs() < f32::EPSILON {
                (label_start + bar_w)
                    .saturating_sub(lbl.len())
                    .max(last_end)
            } else {
                center.saturating_sub(lbl.len() / 2)
            };
            let end = start + lbl.len();
            if start >= last_end && end <= w {
                for (i, ch) in lbl.chars().enumerate() {
                    scale_chars[start + i] = ch;
                }
                last_end = end + 1;
            }
        }
        let scale_line = Line::from(Span::styled(
            scale_chars.into_iter().collect::<String>(),
            Style::default().fg(theme.text_dim),
        ));

        // L/R stereo balance strip
        let balance = ((peak_r - peak_l) / 24.0).clamp(-1.0, 1.0);
        let bal_w = w.saturating_sub(10).max(6);
        let bal_pos = (((balance + 1.0) * 0.5) * (bal_w.saturating_sub(1)) as f32).round() as usize;
        let mut bal_spans = Vec::with_capacity(bal_w + 4);
        bal_spans.push(Span::styled(" L ", Style::default().fg(theme.primary)));
        for i in 0..bal_w {
            if i == bal_pos {
                bal_spans.push(Span::styled(
                    "◆",
                    Style::default()
                        .fg(theme.accent)
                        .add_modifier(Modifier::BOLD),
                ));
            } else if i == bal_w / 2 {
                bal_spans.push(Span::styled("┼", Style::default().fg(theme.text_dim)));
            } else {
                bal_spans.push(Span::styled(
                    "─",
                    Style::default().fg(Color::Rgb(68, 76, 102)),
                ));
            }
        }
        bal_spans.push(Span::styled(" R", Style::default().fg(theme.secondary)));

        let mut header_lines = vec![
            build_meter_line(lbl_l, peak_l, self.peak_l_hold, theme.primary),
            build_meter_line(lbl_r, peak_r, self.peak_r_hold, theme.secondary),
            scale_line,
        ];
        if h >= 4 {
            header_lines.push(Line::from(bal_spans));
        }

        let top_h = (header_lines.len() as u16).min(area.height);
        f.render_widget(
            Paragraph::new(header_lines),
            Rect::new(area.x, area.y, area.width, top_h),
        );

        // Fill remaining lower height with a smooth Braille stereo loudness ribbon
        let rem_h = area.height.saturating_sub(top_h);
        if rem_h >= 2 {
            let ribbon_area = Rect::new(area.x, area.y + top_h, area.width, rem_h);
            let mut canvas =
                BrailleCanvas::new(ribbon_area.width as usize, ribbon_area.height as usize);
            let pw = canvas.pixel_width();
            let ph = canvas.pixel_height() as f32;
            const RIBBON_STOPS: &[(u8, u8, u8)] = &[(0, 240, 255), (255, 0, 127), (255, 214, 102)];
            let hist_len = self.loudness_history.len();
            for px in 0..pw {
                let norm_x = px as f32 / pw.max(1) as f32;
                let db = if hist_len > 0 {
                    let hi = ((1.0 - norm_x) * (hist_len - 1) as f32).round() as usize;
                    self.loudness_history.get(hi).copied().unwrap_or(-60.0)
                } else {
                    peak_l.max(peak_r)
                };
                let norm = ((db + 58.0) / 58.0).clamp(0.0, 1.0);
                let y = (ph - 1.0 - norm * (ph - 2.0)).clamp(0.0, ph - 1.0) as isize;
                let c = gradient_rgb(RIBBON_STOPS, norm);
                canvas.set_prio(px as isize, y, c, 3);
                if y + 1 < ph as isize {
                    canvas.set_prio(px as isize, y + 1, c, 1);
                }
            }
            canvas.render(f, ribbon_area);
        }
    }

    pub(super) fn render_ebu_r128_radar(
        &self,
        f: &mut ratatui::Frame,
        area: Rect,
        theme: &ThemePalette,
        _peak_l: f32,
        _peak_r: f32,
    ) {
        if area.height < 2 || area.width < 8 {
            return;
        }
        let Some(diag) = self.fresh_diag() else {
            let lines = vec![
                Line::from(Span::styled(
                    " EBU R128 / ITU-R BS.1770-5 Loudness",
                    Style::default()
                        .fg(theme.primary)
                        .add_modifier(Modifier::BOLD),
                )),
                Line::from(Span::styled(
                    " Status: Unavailable (stale or no active stream)",
                    Style::default().fg(theme.text_dim),
                )),
            ];
            f.render_widget(Paragraph::new(lines), area);
            return;
        };

        let a = &diag.audio;
        let fmt_lufs = |v: f32| {
            if v <= -90.0 {
                "  --.- LUFS".to_string()
            } else {
                format!("{:>+6.1} LUFS", v)
            }
        };
        let loc_lbl = match a.measurement_location {
            crate::dsp::LoudnessMeasurementLocation::PostProcessingOutput => "Post-DSP",
            crate::dsp::LoudnessMeasurementLocation::BypassInput => "Bypass In",
        };
        let lines = vec![
            Line::from(vec![
                Span::styled(
                    " EBU R128 / BS.1770-5 ",
                    Style::default()
                        .fg(theme.primary)
                        .add_modifier(Modifier::BOLD),
                ),
                Span::styled(
                    format!("({})", loc_lbl),
                    Style::default().fg(theme.text_dim),
                ),
            ]),
            Line::from(vec![
                Span::styled(" Momentary (400ms): ", Style::default().fg(theme.text_dim)),
                Span::styled(
                    fmt_lufs(a.lufs_momentary),
                    Style::default()
                        .fg(theme.secondary)
                        .add_modifier(Modifier::BOLD),
                ),
            ]),
            Line::from(vec![
                Span::styled(" Short-Term (3.0s): ", Style::default().fg(theme.text_dim)),
                Span::styled(
                    fmt_lufs(a.lufs_short_term),
                    Style::default()
                        .fg(theme.accent)
                        .add_modifier(Modifier::BOLD),
                ),
            ]),
            Line::from(vec![
                Span::styled(" Integrated (Gate): ", Style::default().fg(theme.text_dim)),
                Span::styled(
                    fmt_lufs(a.lufs_integrated),
                    Style::default()
                        .fg(theme.success)
                        .add_modifier(Modifier::BOLD),
                ),
            ]),
            Line::from(vec![
                Span::styled(" True Peak:         ", Style::default().fg(theme.text_dim)),
                Span::styled(
                    format!("{:>+6.2} dBTP", a.true_peak_db),
                    Style::default()
                        .fg(if a.true_peak_db > -0.2 {
                            theme.warning
                        } else {
                            theme.text
                        })
                        .add_modifier(Modifier::BOLD),
                ),
            ]),
        ];
        f.render_widget(Paragraph::new(lines), area);
    }

    pub(super) fn render_dynamic_crest_history(
        &self,
        f: &mut ratatui::Frame,
        area: Rect,
        theme: &ThemePalette,
        _peak_l: f32,
        _peak_r: f32,
    ) {
        if area.height < 2 || area.width < 8 {
            return;
        }
        let Some(diag) = self.fresh_diag() else {
            let lines = vec![
                Line::from(Span::styled(
                    " Crest Factor & Dynamics",
                    Style::default()
                        .fg(theme.primary)
                        .add_modifier(Modifier::BOLD),
                )),
                Line::from(Span::styled(
                    " Measurement: Unavailable (stale or no active stream)",
                    Style::default().fg(theme.text_dim),
                )),
            ];
            f.render_widget(Paragraph::new(lines), area);
            return;
        };

        let a = &diag.audio;
        let peak = a.peak_left_db.max(a.peak_right_db);
        let w = (area.width as usize).saturating_sub(2);
        let hist_len = w.min(self.crest_history.len());
        let mut strip = String::new();
        for i in 0..hist_len {
            let c = self.crest_history[i];
            strip.push(if c >= 14.0 {
                '█'
            } else if c >= 10.0 {
                '▆'
            } else if c >= 6.0 {
                '▄'
            } else if c >= 2.0 {
                '▂'
            } else {
                '·'
            });
        }
        let lines = vec![
            Line::from(vec![
                Span::styled(" Measured Crest: ", Style::default().fg(theme.text_dim)),
                Span::styled(
                    format!("{:>4.1} dB", a.crest_factor_db),
                    Style::default()
                        .fg(theme.primary)
                        .add_modifier(Modifier::BOLD),
                ),
                Span::styled(
                    format!("  (Peak {:+.1} dBFS)", peak),
                    Style::default().fg(theme.text_dim),
                ),
            ]),
            Line::from(vec![
                Span::styled(" Integrated LUFS: ", Style::default().fg(theme.text_dim)),
                Span::styled(
                    if a.lufs_integrated <= -90.0 {
                        "Unavailable (silent)".to_string()
                    } else {
                        format!("{:+.1} LUFS", a.lufs_integrated)
                    },
                    Style::default().fg(theme.secondary),
                ),
            ]),
            Line::from(Span::styled(strip, Style::default().fg(theme.primary))),
        ];
        f.render_widget(Paragraph::new(lines), area);
    }

    pub(super) fn render_limiter_gr_scope(
        &self,
        f: &mut ratatui::Frame,
        area: Rect,
        theme: &ThemePalette,
    ) {
        if area.height < 2 || area.width < 8 {
            return;
        }
        let Some(diag) = self.fresh_diag() else {
            let lines = vec![
                Line::from(Span::styled(
                    " Brickwall Limiter Gain Reduction",
                    Style::default()
                        .fg(theme.primary)
                        .add_modifier(Modifier::BOLD),
                )),
                Line::from(Span::styled(
                    " Measured GR: Unavailable (stale or no active stream)",
                    Style::default().fg(theme.text_dim),
                )),
            ];
            f.render_widget(Paragraph::new(lines), area);
            return;
        };

        let a = &diag.audio;
        let mode_lbl = match a.limiter_mode {
            crate::dsp::LimiterMode::TruePeak => {
                format!("True-Peak ({:.1}ms lookahead)", a.limiter_lookahead_ms)
            }
            crate::dsp::LimiterMode::SamplePeak => "Sample-Peak (0ms)".to_string(),
        };
        let w = (area.width as usize).saturating_sub(2);
        let hist_len = w.min(self.gr_history.len());
        let mut strip = String::new();
        for i in 0..hist_len {
            let g = self.gr_history[i];
            strip.push(if g > 3.0 {
                '█'
            } else if g > 1.0 {
                '▆'
            } else if g > 0.1 {
                '▂'
            } else {
                '·'
            });
        }
        let lines = vec![
            Line::from(Span::styled(
                format!(
                    " Limiter: {} · Ceiling {:+.1} dB",
                    mode_lbl, a.limiter_ceiling_db
                ),
                Style::default()
                    .fg(theme.primary)
                    .add_modifier(Modifier::BOLD),
            )),
            Line::from(vec![
                Span::styled(" Measured GR: ", Style::default().fg(theme.text_dim)),
                Span::styled(
                    format!("{:>5.2} dB", a.limiter_gr_db),
                    Style::default()
                        .fg(if a.limiter_gr_db < -0.5 {
                            theme.warning
                        } else {
                            theme.success
                        })
                        .add_modifier(Modifier::BOLD),
                ),
            ]),
            Line::from(Span::styled(strip, Style::default().fg(theme.warning))),
        ];
        f.render_widget(Paragraph::new(lines), area);
    }

    pub(super) fn render_dynamic_histogram(
        &self,
        f: &mut ratatui::Frame,
        area: Rect,
        theme: &ThemePalette,
        peak_l: f32,
        peak_r: f32,
    ) {
        if area.height < 2 || area.width < 12 {
            return;
        }
        let mut lines = Vec::new();
        lines.push(Line::from(Span::styled(
            " Peak Amplitude Distribution (Rolling dBFS)",
            Style::default()
                .fg(theme.primary)
                .add_modifier(Modifier::BOLD),
        )));
        let w = (area.width as usize).saturating_sub(17).max(4);
        let mut counts = [0usize; 5];
        let total = if self.loudness_history.is_empty() {
            let p = peak_l.max(peak_r);
            let idx = if p > -6.0 {
                0
            } else if p > -12.0 {
                1
            } else if p > -24.0 {
                2
            } else if p > -48.0 {
                3
            } else {
                4
            };
            counts[idx] = 1;
            1usize
        } else {
            for &db in &self.loudness_history {
                let idx = if db > -6.0 {
                    0
                } else if db > -12.0 {
                    1
                } else if db > -24.0 {
                    2
                } else if db > -48.0 {
                    3
                } else {
                    4
                };
                counts[idx] += 1;
            }
            self.loudness_history.len()
        };
        let labels = [
            " 0 to -6 dB  ",
            "-6 to -12 dB ",
            "-12 to -24 dB",
            "-24 to -48 dB",
            "< -48 dBFS   ",
        ];
        for (label, count) in labels.iter().zip(counts.iter()) {
            let pct = (*count * 100) / total.max(1);
            let filled = (pct * w / 100).min(w);
            lines.push(Line::from(vec![
                Span::styled(*label, Style::default().fg(theme.text)),
                Span::styled(
                    format!(
                        " [{}{}]",
                        "█".repeat(filled),
                        " ".repeat(w.saturating_sub(filled))
                    ),
                    Style::default().fg(theme.secondary),
                ),
            ]));
        }
        f.render_widget(Paragraph::new(lines), area);
    }

    pub(super) fn render_isp_guard(
        &self,
        f: &mut ratatui::Frame,
        area: Rect,
        theme: &ThemePalette,
        _peak_l: f32,
        _peak_r: f32,
    ) {
        if area.height < 2 || area.width < 8 {
            return;
        }
        let Some(diag) = self.fresh_diag() else {
            let lines = vec![
                Line::from(Span::styled(
                    " True-Peak & Inter-Sample Guard",
                    Style::default()
                        .fg(theme.primary)
                        .add_modifier(Modifier::BOLD),
                )),
                Line::from(Span::styled(
                    " True Peak: Unavailable (stale or no active stream)",
                    Style::default().fg(theme.text_dim),
                )),
            ];
            f.render_widget(Paragraph::new(lines), area);
            return;
        };

        let a = &diag.audio;
        let sample_peak = a.peak_left_db.max(a.peak_right_db);
        let tp = a.true_peak_db;
        let over_ceil = tp > a.limiter_ceiling_db + 0.05;
        let lines = vec![
            Line::from(vec![
                Span::styled(
                    " True Peak (BS.1770-5): ",
                    Style::default().fg(theme.text_dim),
                ),
                Span::styled(
                    format!("{:>+6.2} dBTP", tp),
                    Style::default()
                        .fg(if over_ceil {
                            theme.warning
                        } else {
                            theme.success
                        })
                        .add_modifier(Modifier::BOLD),
                ),
            ]),
            Line::from(vec![
                Span::styled(
                    " Sample Peak:           ",
                    Style::default().fg(theme.text_dim),
                ),
                Span::styled(
                    format!("{:>+6.2} dBFS", sample_peak),
                    Style::default().fg(theme.secondary),
                ),
            ]),
            Line::from(vec![
                Span::styled(
                    " Limiter GR / Ceiling:  ",
                    Style::default().fg(theme.text_dim),
                ),
                Span::styled(
                    format!(
                        "{:>+5.2} dB / {:+.1} dBTP",
                        a.limiter_gr_db, a.limiter_ceiling_db
                    ),
                    Style::default().fg(if a.limiter_gr_db < -0.5 {
                        theme.warning
                    } else {
                        theme.success
                    }),
                ),
            ]),
        ];
        f.render_widget(Paragraph::new(lines), area);
    }
}
