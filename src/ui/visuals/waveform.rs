//! Family D: Time Domain & Waveforms renderers (5 modes).

use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;

use crate::ui::theme::ThemePalette;

use super::canvas::BrailleCanvas;
use super::VisualsDashboard;

impl VisualsDashboard {
    pub(super) fn render_zero_crossing_scope(
        &self,
        f: &mut ratatui::Frame,
        area: Rect,
        theme: &ThemePalette,
        peak_l: f32,
        peak_r: f32,
    ) {
        if area.height < 2 || area.width < 4 {
            return;
        }
        let mut canvas = BrailleCanvas::new(area.width as usize, area.height as usize);
        let pw = canvas.pixel_width() as f32;
        let ph = canvas.pixel_height() as f32;
        let mid_y = ph * 0.5;
        let amp = ((peak_l.max(peak_r) + 52.0) / 52.0).clamp(0.15, 0.95) * (mid_y * 0.92);
        let t = self.anim_phase as f32;

        let mut prev: Option<(f32, f32)> = None;
        for px in 0..canvas.pixel_width() {
            let theta = (px as f32 / pw.max(1.0)) * std::f32::consts::TAU * 2.5 + t * 2.4;
            let py = mid_y - theta.sin() * amp;
            if let Some((x0, y0)) = prev {
                canvas.draw_line(x0, y0, px as f32, py, theme.primary);
            }
            prev = Some((px as f32, py));
        }
        canvas.render(f, area);
    }

    pub(super) fn render_radial_audio_ring(
        &self,
        f: &mut ratatui::Frame,
        area: Rect,
        theme: &ThemePalette,
        peak_l: f32,
        peak_r: f32,
    ) {
        if area.height < 2 || area.width < 4 {
            return;
        }
        let mut canvas = BrailleCanvas::new(area.width as usize, area.height as usize);
        let cx = canvas.pixel_width() as f32 * 0.5;
        let cy = canvas.pixel_height() as f32 * 0.5;
        let base_r = cx.min(cy) * 0.62;
        let amp = ((peak_l.max(peak_r) + 52.0) / 52.0).clamp(0.12, 1.0) * (base_r * 0.42);
        let t = self.anim_phase as f32;

        let steps = 120usize;
        let mut prev: Option<(f32, f32)> = None;
        for i in 0..=steps {
            let theta = (i as f32 / steps as f32) * std::f32::consts::TAU;
            let r = base_r + (theta * 8.0 + t * 2.2).sin() * amp;
            let x = cx + theta.cos() * r;
            let y = cy + theta.sin() * r;
            if let Some((x0, y0)) = prev {
                canvas.draw_line(x0, y0, x, y, theme.secondary);
            }
            prev = Some((x, y));
        }
        canvas.render(f, area);
    }

    pub(super) fn render_envelope_ribbon(
        &self,
        f: &mut ratatui::Frame,
        area: Rect,
        theme: &ThemePalette,
        peak_l: f32,
        peak_r: f32,
    ) {
        if area.height < 2 || area.width < 4 {
            return;
        }
        let h = area.height as usize;
        let w = area.width as usize;
        let mid_y = h / 2;
        let mut grid = vec![vec![' '; w]; h];
        let amp = ((peak_l.max(peak_r) + 52.0) / 52.0).clamp(0.08, 1.0) * (mid_y as f32);
        let t = self.anim_phase as f32;
        for x in 0..w {
            let env = amp * (0.45 + 0.55 * (x as f32 * 0.22 + t * 1.8).sin().abs());
            let top_y = mid_y.saturating_sub(env as usize);
            let btm_y = (mid_y + env as usize).min(h.saturating_sub(1));
            for row in grid.iter_mut().take(btm_y + 1).skip(top_y) {
                row[x] = '█';
            }
        }
        let lines: Vec<Line> = grid
            .into_iter()
            .map(|row| {
                Line::from(Span::styled(
                    row.into_iter().collect::<String>(),
                    Style::default().fg(theme.accent),
                ))
            })
            .collect();
        f.render_widget(Paragraph::new(lines), area);
    }

    pub(super) fn render_pitch_tracker(
        &self,
        f: &mut ratatui::Frame,
        area: Rect,
        theme: &ThemePalette,
        spectrum: &[f32; 32],
    ) {
        if area.height < 2 || area.width < 8 {
            return;
        }
        let mut max_idx = 0;
        let mut max_val = -100.0f32;
        for (i, &v) in spectrum.iter().enumerate() {
            if v > max_val {
                max_val = v;
                max_idx = i;
            }
        }
        let band_hz = 20.0 * 1000.0_f32.powf(max_idx as f32 / 31.0);
        let lines = vec![
            Line::from(vec![
                Span::styled(" Dominant Band: ", Style::default().fg(theme.text_dim)),
                Span::styled(
                    if max_val > -55.0 {
                        format!("~{:.0} Hz (32-band peak)", band_hz)
                    } else {
                        "Quiet".to_string()
                    },
                    Style::default()
                        .fg(theme.primary)
                        .add_modifier(Modifier::BOLD),
                ),
            ]),
            Line::from(Span::styled(
                " Pitch Tracking: Illustrative (coarse FFT bin)",
                Style::default().fg(theme.text_dim),
            )),
        ];
        f.render_widget(Paragraph::new(lines), area);
    }

    pub(super) fn render_transient_attack(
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
        let peak = peak_l.max(peak_r);
        let activity = ((peak + 48.0) / 48.0).clamp(0.0, 1.0);
        let w = (area.width as usize).saturating_sub(4).max(6);
        let filled = (activity * w as f32).round() as usize;
        let bar = format!(
            "[{}{}]",
            "█".repeat(filled.min(w)),
            " ".repeat(w.saturating_sub(filled))
        );
        let lines = vec![
            Line::from(vec![
                Span::styled(
                    " Level Activity (Illustrative): ",
                    Style::default().fg(theme.text_dim),
                ),
                Span::styled(
                    format!("{:>+5.1} dBFS", peak),
                    Style::default()
                        .fg(theme.accent)
                        .add_modifier(Modifier::BOLD),
                ),
            ]),
            Line::from(Span::styled(bar, Style::default().fg(theme.primary))),
        ];
        f.render_widget(Paragraph::new(lines), area);
    }
}
