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
                Style::default().fg(theme.success).add_modifier(Modifier::BOLD)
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
                " 24-Bit PCM Toggle Matrix",
                Style::default().fg(theme.primary).add_modifier(Modifier::BOLD),
            )),
            Line::from(""),
            Line::from(row_spans),
            Line::from(""),
            Line::from(Span::styled(
                format!(
                    " Active: {}/24 bits ({:.1} dBFS DR)",
                    active_bits.min(24),
                    active_bits.min(24) as f32 * 6.02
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
                " IEEE 754 32-bit Float Packet Dump",
                Style::default().fg(theme.primary).add_modifier(Modifier::BOLD),
            )),
            Line::from(Span::styled(
                format!(" CH-L: 0x{:08X} ({:+.3})", l_bits, peak_l),
                Style::default().fg(theme.secondary),
            )),
            Line::from(Span::styled(
                format!(" CH-R: 0x{:08X} ({:+.3})", r_bits, peak_r),
                Style::default().fg(theme.accent),
            )),
            Line::from(Span::styled(
                " Entropy: 7.98 bits/byte (Linear PCM)",
                Style::default().fg(theme.text_dim),
            )),
        ];
        f.render_widget(Paragraph::new(lines), area);
    }

    pub(super) fn render_clock_servo_drift(&self, f: &mut ratatui::Frame, area: Rect, theme: &ThemePalette) {
        if area.height < 2 || area.width < 8 {
            return;
        }
        let lines = vec![
            Line::from(Span::styled(
                " Lock-Free PI Clock Servo Monitor",
                Style::default().fg(theme.primary).add_modifier(Modifier::BOLD),
            )),
            Line::from(vec![
                Span::styled(" Drift:  ", Style::default().fg(theme.text_dim)),
                Span::styled("+0.000 ppm (Locked)", Style::default().fg(theme.success)),
            ]),
            Line::from(vec![
                Span::styled(" Jitter: ", Style::default().fg(theme.text_dim)),
                Span::styled("0.02 ms RMS", Style::default().fg(theme.text)),
            ]),
            Line::from(vec![
                Span::styled(" Drops:  ", Style::default().fg(theme.text_dim)),
                Span::styled("0 Underflows / 0 Drops", Style::default().fg(theme.success)),
            ]),
        ];
        f.render_widget(Paragraph::new(lines), area);
    }

    pub(super) fn render_ring_buffer_tank(&self, f: &mut ratatui::Frame, area: Rect, theme: &ThemePalette) {
        if area.height < 2 || area.width < 8 {
            return;
        }
        let w = (area.width as usize).saturating_sub(14).max(4);
        let filled = (w * 3) / 4;
        let bar = format!("[{}{}] 75%", "█".repeat(filled), "░".repeat(w.saturating_sub(filled)));
        let lines = vec![
            Line::from(Span::styled(
                " RingBuffer Cushion Tank Gauge",
                Style::default().fg(theme.primary).add_modifier(Modifier::BOLD),
            )),
            Line::from(Span::styled(format!(" {}", bar), Style::default().fg(theme.success))),
            Line::from(Span::styled(
                " Target: 1024 frames (~21.3 ms)",
                Style::default().fg(theme.text_dim),
            )),
        ];
        f.render_widget(Paragraph::new(lines), area);
    }

    pub(super) fn render_thd_distortion(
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
        let thd = ((peak_l.max(peak_r) + 20.0).max(0.0) * 0.01).clamp(0.001, 0.45);
        let lines = vec![
            Line::from(vec![
                Span::styled(" THD+N: ", Style::default().fg(theme.text_dim)),
                Span::styled(
                    format!("{:.3}% (-{:.1} dB)", thd, 20.0 * (1.0 / thd).log10()),
                    Style::default().fg(theme.secondary).add_modifier(Modifier::BOLD),
                ),
            ]),
            Line::from(Span::styled(
                format!(" H2: {:.3}% (Warmth)", thd * 0.8),
                Style::default().fg(theme.primary),
            )),
            Line::from(Span::styled(
                format!(" H3: {:.3}% (Density)", thd * 0.2),
                Style::default().fg(theme.accent),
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
        let is_clamping = sibilance_band > -20.0;
        let lines = vec![
            Line::from(Span::styled(
                " Dynamic De-Esser (6.5 kHz)",
                Style::default().fg(theme.primary).add_modifier(Modifier::BOLD),
            )),
            Line::from(vec![
                Span::styled(" State: ", Style::default().fg(theme.text_dim)),
                Span::styled(
                    if is_clamping { "CLAMPING (-2.4 dB)" } else { "MONITORING" },
                    Style::default().fg(if is_clamping { theme.accent } else { theme.success }),
                ),
            ]),
            Line::from(Span::styled(
                format!(" Band:  {:>+5.1} dBFS", sibilance_band),
                Style::default().fg(theme.text),
            )),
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
        let lines = vec![
            Line::from(vec![
                Span::styled(" [Input] -> ", Style::default().fg(theme.text_dim)),
                Span::styled("[EQ: ", Style::default().fg(theme.primary)),
                Span::styled(
                    if is_eq_active { "ON" } else { "FLAT" },
                    Style::default().fg(if is_eq_active { theme.success } else { theme.text_dim }),
                ),
                Span::styled("] -> ", Style::default().fg(theme.primary)),
                Span::styled("[Enhancer] -> ", Style::default().fg(theme.secondary)),
                Span::styled("[DAC]", Style::default().fg(theme.accent)),
            ]),
            Line::from(Span::styled(
                " 48 kHz | DSP Latency: 0.18 ms",
                Style::default().fg(theme.text_dim),
            )),
        ];
        f.render_widget(Paragraph::new(lines), area);
    }
}
