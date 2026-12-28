//! Family E: Hardware Diagnostics, Bits & DSP renderers (7 modes).

use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;

use crate::ui::theme::ThemePalette;

use super::VisualsDashboard;

impl VisualsDashboard {
    pub(super) fn render_bit_activity_matrix(
        &self,
        f: &mut ratatui::Frame,
        area: Rect,
        theme: &ThemePalette,
        peak_l: f32,
        peak_r: f32,
    ) {
        if area.height < 2 || area.width < 8 {
            return;
        }
        let active_bits = (((peak_l.max(peak_r) + 96.0) / 96.0) * 24.0).round() as usize;
        let mut row_spans = Vec::new();
        for b in (0..24).rev() {
            let is_on = b <= active_bits;
            let sym = if is_on { "1" } else { "0" };
            let style = if is_on {
                Style::default()
                    .fg(theme.success)
                    .add_modifier(Modifier::BOLD)
            } else {
                Style::default().fg(theme.text_dim)
            };
            row_spans.push(Span::styled(sym, style));
            if b % 4 == 0 && b != 0 {
                row_spans.push(Span::raw(" "));
            }
        }
        let lines = vec![
            Line::from(Span::styled(
                " 24-Bit Dynamic Scale (Peak-Derived)",
                Style::default()
                    .fg(theme.primary)
                    .add_modifier(Modifier::BOLD),
            )),
            Line::from(""),
            Line::from(row_spans),
            Line::from(""),
            Line::from(Span::styled(
                format!(
                    " Peak Level: {:>+5.1} dBFS ({}/24 scale steps)",
                    peak_l.max(peak_r),
                    active_bits.min(24)
                ),
                Style::default().fg(theme.secondary),
            )),
        ];
        f.render_widget(Paragraph::new(lines), area);
    }

    pub(super) fn render_bit_scope_hex(
        &self,
        f: &mut ratatui::Frame,
        area: Rect,
        theme: &ThemePalette,
        peak_l: f32,
        peak_r: f32,
    ) {
        if area.height < 2 || area.width < 8 {
            return;
        }
        let l_bits = peak_l.to_bits();
        let r_bits = peak_r.to_bits();
        let lines = vec![
            Line::from(Span::styled(
                " Peak dBFS Float32 Bit Pattern",
                Style::default()
                    .fg(theme.primary)
                    .add_modifier(Modifier::BOLD),
            )),
            Line::from(Span::styled(
                format!(" CH-L: 0x{:08X} ({:+.2} dBFS)", l_bits, peak_l),
                Style::default().fg(theme.secondary),
            )),
            Line::from(Span::styled(
                format!(" CH-R: 0x{:08X} ({:+.2} dBFS)", r_bits, peak_r),
                Style::default().fg(theme.accent),
            )),
            Line::from(Span::styled(
                " PCM Entropy: Unavailable (unmeasured)",
                Style::default().fg(theme.text_dim),
            )),
        ];
        f.render_widget(Paragraph::new(lines), area);
    }

    pub(super) fn render_clock_servo_drift(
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
                    " Clock Servo Telemetry",
                    Style::default()
                        .fg(theme.primary)
                        .add_modifier(Modifier::BOLD),
                )),
                Line::from(vec![
                    Span::styled(" Drift: ", Style::default().fg(theme.text_dim)),
                    Span::styled(
                        "Unavailable (stale or no active stream)",
                        Style::default().fg(theme.text_dim),
                    ),
                ]),
            ];
            f.render_widget(Paragraph::new(lines), area);
            return;
        };

        let drift_col = if diag.drift_ppm.abs() > 500.0 {
            theme.warning
        } else {
            theme.success
        };
        let lines = vec![
            Line::from(Span::styled(
                " Clock Servo Telemetry (Live)",
                Style::default()
                    .fg(theme.primary)
                    .add_modifier(Modifier::BOLD),
            )),
            Line::from(vec![
                Span::styled(" Drift:     ", Style::default().fg(theme.text_dim)),
                Span::styled(
                    if diag.servo_active {
                        format!("{:+.1} ppm", diag.drift_ppm)
                    } else {
                        "Unavailable (servo idle)".to_string()
                    },
                    Style::default().fg(drift_col).add_modifier(Modifier::BOLD),
                ),
            ]),
            Line::from(vec![
                Span::styled(" Rendered:  ", Style::default().fg(theme.text_dim)),
                Span::styled(
                    format!("{} frames", diag.frames_rendered),
                    Style::default().fg(theme.text),
                ),
            ]),
            Line::from(vec![
                Span::styled(" Drops/UR:  ", Style::default().fg(theme.text_dim)),
                Span::styled(
                    format!(
                        "{} dropped · {} underruns",
                        diag.frames_dropped, diag.ring_underrun_events
                    ),
                    Style::default().fg(
                        if diag.frames_dropped > 0 || diag.ring_underrun_events > 0 {
                            theme.warning
                        } else {
                            theme.success
                        },
                    ),
                ),
            ]),
        ];
        f.render_widget(Paragraph::new(lines), area);
    }

    pub(super) fn render_ring_buffer_tank(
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
                    " Ring Buffer Cushion & Drops",
                    Style::default()
                        .fg(theme.primary)
                        .add_modifier(Modifier::BOLD),
                )),
                Line::from(Span::styled(
                    " Occupancy: Unavailable (stale or no active stream)",
                    Style::default().fg(theme.text_dim),
                )),
            ];
            f.render_widget(Paragraph::new(lines), area);
            return;
        };

        let target = diag.servo_target_frames.max(1);
        let pct = ((diag.servo_available_frames as f32 / target as f32) * 100.0).clamp(0.0, 200.0);
        let bar_w = (area.width as usize).saturating_sub(14).clamp(6, 32);
        let filled = (((pct / 100.0).clamp(0.0, 1.0)) * bar_w as f32).round() as usize;
        let has_drops = diag.frames_dropped > 0 || diag.ring_overflow_events > 0;
        let lines = vec![
            Line::from(Span::styled(
                format!(
                    " Ring Cushion: {} / {} f (cap {})",
                    diag.servo_available_frames,
                    diag.servo_target_frames,
                    diag.servo_capacity_frames
                ),
                Style::default()
                    .fg(theme.primary)
                    .add_modifier(Modifier::BOLD),
            )),
            Line::from(vec![
                Span::styled(" Fill: [", Style::default().fg(theme.text_dim)),
                Span::styled("█".repeat(filled), Style::default().fg(theme.secondary)),
                Span::styled(
                    "·".repeat(bar_w.saturating_sub(filled)),
                    Style::default().fg(theme.text_dim),
                ),
                Span::styled(format!("] {:>3.0}%", pct), Style::default().fg(theme.text)),
            ]),
            Line::from(vec![
                Span::styled(" Frames: ", Style::default().fg(theme.text_dim)),
                Span::styled(
                    format!(
                        "req {} · acc {} · drop {}",
                        diag.frames_requested, diag.frames_accepted, diag.frames_dropped
                    ),
                    Style::default().fg(if has_drops { theme.warning } else { theme.text }),
                ),
            ]),
            Line::from(vec![
                Span::styled(" Overflows: ", Style::default().fg(theme.text_dim)),
                Span::styled(
                    if has_drops {
                        format!(
                            "{} overflow(s) ({} frames dropped)",
                            diag.ring_overflow_events, diag.frames_dropped
                        )
                    } else {
                        "0 (clean)".to_string()
                    },
                    Style::default()
                        .fg(if has_drops {
                            theme.error
                        } else {
                            theme.success
                        })
                        .add_modifier(if has_drops {
                            Modifier::BOLD
                        } else {
                            Modifier::empty()
                        }),
                ),
            ]),
        ];
        f.render_widget(Paragraph::new(lines), area);
    }

    pub(super) fn render_thd_distortion(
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
        if let Some(diag) = self.fresh_diag() {
            if diag.thd_n_stimulus_active {
                if let (Some(pct), Some(db)) = (diag.thd_n_percent, diag.thd_n_db) {
                    let lines = vec![
                        Line::from(Span::styled(
                            " Harmonic Distortion (THD+N — Active Test)",
                            Style::default()
                                .fg(theme.primary)
                                .add_modifier(Modifier::BOLD),
                        )),
                        Line::from(vec![
                            Span::styled(" Measured THD+N: ", Style::default().fg(theme.text_dim)),
                            Span::styled(
                                format!("{:.4}% ({:+.1} dB)", pct, db),
                                Style::default()
                                    .fg(theme.success)
                                    .add_modifier(Modifier::BOLD),
                            ),
                        ]),
                        Line::from(Span::styled(
                            " Setup: 1 kHz -7.96 dBFS Sine · 2048-pt Hann FFT",
                            Style::default().fg(theme.text_dim),
                        )),
                    ];
                    f.render_widget(Paragraph::new(lines), area);
                    return;
                }
            }
        }
        let lines = vec![
            Line::from(Span::styled(
                " Harmonic Distortion (THD+N)",
                Style::default()
                    .fg(theme.primary)
                    .add_modifier(Modifier::BOLD),
            )),
            Line::from(Span::styled(
                " Measurement: Unavailable",
                Style::default().fg(theme.text_dim),
            )),
            Line::from(Span::styled(
                " Enable 1 kHz Reference Sine test stimulus to measure",
                Style::default().fg(theme.text_dim),
            )),
        ];
        f.render_widget(Paragraph::new(lines), area);
    }

    pub(super) fn render_deesser_clamp_scope(
        &self,
        f: &mut ratatui::Frame,
        area: Rect,
        theme: &ThemePalette,
        spectrum: &[f32; 32],
    ) {
        if area.height < 2 || area.width < 8 {
            return;
        }
        let sibilance_band = spectrum[24..28].iter().copied().sum::<f32>() / 4.0;
        let is_high = sibilance_band > -20.0;
        let gr_line = if let Some(diag) = self.fresh_diag() {
            Line::from(vec![
                Span::styled(" Measured GR: ", Style::default().fg(theme.text_dim)),
                Span::styled(
                    format!(
                        "De-Esser {:+.1} dB · De-Harsh {:+.1} dB",
                        diag.audio.deesser_gr_db, diag.audio.deharsh_gr_db
                    ),
                    Style::default().fg(theme.secondary),
                ),
            ])
        } else {
            Line::from(Span::styled(
                " Measured GR: Unavailable (stale)",
                Style::default().fg(theme.text_dim),
            ))
        };
        let lines = vec![
            Line::from(Span::styled(
                " Sibilance & De-Harsh Monitor (6.5 kHz)",
                Style::default()
                    .fg(theme.primary)
                    .add_modifier(Modifier::BOLD),
            )),
            Line::from(vec![
                Span::styled(" Band:        ", Style::default().fg(theme.text_dim)),
                Span::styled(
                    format!(
                        "{:>+5.1} dBFS ({})",
                        sibilance_band,
                        if is_high { "HIGH" } else { "NORMAL" }
                    ),
                    Style::default().fg(if is_high { theme.accent } else { theme.success }),
                ),
            ]),
            gr_line,
        ];
        f.render_widget(Paragraph::new(lines), area);
    }

    pub(super) fn render_dsp_signal_flow(
        &self,
        f: &mut ratatui::Frame,
        area: Rect,
        theme: &ThemePalette,
        eq_gains: &[f32; 10],
    ) {
        if area.height < 2 || area.width < 8 {
            return;
        }
        let is_eq_active = eq_gains.iter().any(|&g| g.abs() > 0.01);
        let Some(diag) = self.fresh_diag() else {
            let lines = vec![
                Line::from(vec![
                    Span::styled(" [Input] -> [EQ: ", Style::default().fg(theme.primary)),
                    Span::styled(
                        if is_eq_active { "ON" } else { "FLAT" },
                        Style::default().fg(if is_eq_active {
                            theme.success
                        } else {
                            theme.text_dim
                        }),
                    ),
                    Span::styled(
                        "] -> [Enhancer] -> [Limiter]",
                        Style::default().fg(theme.secondary),
                    ),
                ]),
                Line::from(Span::styled(
                    " Timing & Latency: Unavailable (stale or no active stream)",
                    Style::default().fg(theme.text_dim),
                )),
            ];
            f.render_widget(Paragraph::new(lines), area);
            return;
        };

        let lim_lbl = match diag.audio.limiter_mode {
            crate::dsp::LimiterMode::TruePeak => {
                format!(
                    "True-Peak Limiter ({:.1}ms)",
                    diag.audio.limiter_lookahead_ms
                )
            }
            crate::dsp::LimiterMode::SamplePeak => "Sample-Peak Limiter".to_string(),
        };
        let phys_lbl = match diag.latency.measured_physical_latency_ms {
            Some(ms) => format!("{:.1} ms", ms),
            None => "Unmeasured".to_string(),
        };
        let lines = vec![
            Line::from(vec![
                Span::styled(" [In] -> [EQ: ", Style::default().fg(theme.primary)),
                Span::styled(
                    if is_eq_active { "ON" } else { "FLAT" },
                    Style::default().fg(if is_eq_active {
                        theme.success
                    } else {
                        theme.text_dim
                    }),
                ),
                Span::styled("] -> [Enhancer] -> [", Style::default().fg(theme.secondary)),
                Span::styled(lim_lbl, Style::default().fg(theme.accent)),
                Span::styled("]", Style::default().fg(theme.secondary)),
            ]),
            Line::from(Span::styled(
                format!(
                    " Compute: {:.0}us (p99 {:.0}us · max {:.0}us · misses {})",
                    diag.callback.last_us,
                    diag.callback.p99_us,
                    diag.callback.max_us,
                    diag.callback.missed_deadlines
                ),
                Style::default().fg(theme.text),
            )),
            Line::from(Span::styled(
                format!(
                    " Buffer Target: {:.1}ms (HW {:.1} + Ring {:.1}, requested {:.1}) · Physical: {}",
                    diag.latency.total_buffer_target_ms,
                    diag.latency.hw_buffer_target_ms,
                    diag.latency.ring_buffer_target_ms,
                    diag.latency.ring_buffer_requested_ms,
                    phys_lbl
                ),
                Style::default().fg(theme.text_dim),
            )),
        ];
        f.render_widget(Paragraph::new(lines), area);
    }
}
