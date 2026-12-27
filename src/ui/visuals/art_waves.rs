//! Visual Art showcase renderers (Wave & Field family):
//! 1. Mirror Horizon Spectrum
//! 2. Northern Lights Aurora
//! 3. Chromatic Plasma Waves
//! 4. Prism Mountain Horizon (3D Ridge Landscape)
//! 5. Liquid Silk Ribbons (orientation-adaptive twin helix)
//! 6. Prism Rain & Pulse Columns
//!
//! Strictly uses 24-bit foreground RGB on transparent (`Color::Reset`) backgrounds.

use ratatui::layout::Rect;
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;

use super::canvas::{
    aurora_color, brighten_rgb, gradient_rgb, hsv_to_rgb, ocean_neon_color, prism_color,
    BrailleCanvas,
};
use super::VisualsDashboard;

impl VisualsDashboard {
    /// 1. Symmetrical spectrum bars mirrored upward & downward around a glowing center horizon.
    pub(super) fn render_mirror_horizon_spectrum(
        &self,
        f: &mut ratatui::Frame,
        area: Rect,
        spectrum: &[f32; 32],
    ) {
        if area.height < 3 || area.width < 6 {
            return;
        }
        let w = area.width as usize;
        let h = area.height as usize;
        let mid_y = h / 2;
        let up_rows = mid_y;
        let dn_rows = h.saturating_sub(mid_y + 1);
        let max_half = up_rows.max(dn_rows).max(1);

        let agc = self.agc_norm_spectrum(spectrum);
        let num_bars = 32.min((w / 2).max(1));
        let bar_pitch = (w as f32 / num_bars as f32).max(1.0);
        let gap_mod = bar_pitch.round().max(1.0) as usize;

        let up_blocks = [" ", "▁", "▂", "▃", "▄", "▅", "▆", "▇", "█"];
        let dn_blocks = [" ", "▀", "▀", "▀", "█", "█", "█", "█", "█"];

        let mut lines = Vec::with_capacity(h);
        for row in 0..h {
            let mut spans: Vec<Span<'static>> = Vec::with_capacity(w);
            for col in 0..w {
                let bar_idx = ((col as f32 / bar_pitch) as usize).min(31);
                let is_gap = bar_pitch >= 2.0 && (col % gap_mod == gap_mod.saturating_sub(1));
                let x_t = col as f32 / (w.saturating_sub(1).max(1)) as f32;
                let base_col = prism_color((x_t + (self.anim_phase * 0.03) as f32).rem_euclid(1.0));

                if row == mid_y {
                    let glow = brighten_rgb(base_col, 0.35 + self.beat_pulse * 0.35);
                    let ch = if is_gap { "─" } else { "━" };
                    spans.push(Span::styled(
                        ch,
                        Style::default().fg(glow).add_modifier(Modifier::BOLD),
                    ));
                    continue;
                }

                if is_gap {
                    spans.push(Span::styled(" ", Style::default()));
                    continue;
                }

                let val = agc[bar_idx].clamp(0.0, 1.0);
                let peak = self.agc_norm_db(self.peak_hold_32[bar_idx]);
                // Subtle breathing floor motion during quiet passages so tile stays alive
                let idle_breath = 0.05
                    + 0.04
                        * ((self.anim_phase * 1.8) as f32 + bar_idx as f32 * 0.45)
                            .sin()
                            .abs();
                let eff = val.max(idle_breath);

                if row < mid_y {
                    let dist = mid_y - 1 - row;
                    let eighths = (eff * max_half as f32 * 8.0) as usize;
                    let step = eighths.saturating_sub(dist * 8).min(8);
                    let peak_row = ((peak * max_half as f32) as usize).saturating_sub(1);
                    let height_t = dist as f32 / max_half as f32;
                    let col_c = brighten_rgb(base_col, height_t * 0.55 + self.beat_pulse * 0.15);

                    if step > 0 {
                        spans.push(Span::styled(up_blocks[step], Style::default().fg(col_c)));
                    } else if peak > 0.12 && dist == peak_row && dist < up_rows {
                        spans.push(Span::styled(
                            "·",
                            Style::default()
                                .fg(brighten_rgb(base_col, 0.78))
                                .add_modifier(Modifier::BOLD),
                        ));
                    } else {
                        spans.push(Span::styled(" ", Style::default()));
                    }
                } else {
                    let dist = row - mid_y - 1;
                    let mirror_eff = eff * 0.92;
                    let eighths = (mirror_eff * max_half as f32 * 8.0) as usize;
                    let step = eighths.saturating_sub(dist * 8).min(8);
                    let peak_row = ((peak * 0.92 * max_half as f32) as usize).saturating_sub(1);
                    let height_t = dist as f32 / max_half as f32;
                    let col_c = brighten_rgb(base_col, height_t * 0.30);

                    if step > 0 {
                        let ch = if dist == 0 && step < 4 {
                            "▀"
                        } else {
                            dn_blocks[step]
                        };
                        spans.push(Span::styled(ch, Style::default().fg(col_c)));
                    } else if peak > 0.14 && dist == peak_row && dist < dn_rows {
                        spans.push(Span::styled("·", Style::default().fg(base_col)));
                    } else {
                        spans.push(Span::styled(" ", Style::default()));
                    }
                }
            }
            lines.push(Line::from(spans));
        }

        f.render_widget(Paragraph::new(lines), area);
    }

    /// 2. Five layered flowing northern-lights curtains with twinkling starlight.
    pub(super) fn render_aurora_wave_ribbon(
        &self,
        f: &mut ratatui::Frame,
        area: Rect,
        spectrum: &[f32; 32],
    ) {
        if area.height < 2 || area.width < 4 {
            return;
        }
        let w = area.width as usize;
        let h = area.height as usize;
        let agc = self.agc_norm_spectrum(spectrum);
        let bass = self.band_energy(&agc, 0, 6);
        let mid = self.band_energy(&agc, 6, 18);
        let high = self.band_energy(&agc, 18, 32);
        let t = self.anim_phase as f32;

        let mut canvas = BrailleCanvas::new(w, h);
        let pw = canvas.pixel_width() as f32;
        let ph = canvas.pixel_height() as f32;

        // Soft background grid of shade ribbons
        let mut grid_chars = vec![vec![(' ', None::<Color>); w]; h];
        let mut grid_prio = vec![vec![0u8; w]; h];

        // Subtle starfield behind the curtains
        let star_count = ((w * h) / 22).clamp(6, 55);
        for i in 0..star_count {
            let hash = (i as u32).wrapping_mul(2654435761);
            let sx = (hash as usize) % w;
            let sy = ((hash >> 12) as usize) % h;
            let twinkle = ((t * 2.2 + i as f32 * 1.7).sin() * 0.5 + 0.5).clamp(0.0, 1.0);
            if twinkle > 0.25 {
                let ch = if twinkle > 0.85 && high > 0.25 {
                    '✧'
                } else {
                    '·'
                };
                let c = if twinkle > 0.78 {
                    Color::Rgb(224, 242, 254)
                } else {
                    Color::Rgb(125, 165, 220)
                };
                grid_chars[sy][sx] = (ch, Some(c));
                grid_prio[sy][sx] = 1;
            }
        }

        // 5 layered aurora curtains
        let layers = 5usize;
        for layer in 0..layers {
            let lf = layer as f32 / (layers - 1) as f32;
            let speed = 0.6 + lf * 0.45;
            let freq = 0.045 + lf * 0.018;
            let base_y = h as f32 * (0.24 + lf * 0.52);
            let amp = (h as f32 * (0.14 + bass * 0.16 + mid * 0.08)).max(1.2);
            let thick = (h as f32 * (0.16 + bass * 0.12)).max(1.5);

            for x in 0..w {
                let xf = x as f32;
                let norm_x = xf / w.max(1) as f32;
                let bin = ((norm_x * 31.0) as usize).min(31);
                let wave = (xf * freq * 1.8 + t * speed + lf * 1.9).sin()
                    + 0.45 * (xf * freq * 3.1 - t * speed * 0.7 + lf * 3.2).cos();
                let center_y = base_y + wave * amp * 0.55 - agc[bin] * (h as f32 * 0.16);
                let color = aurora_color((lf * 0.7 + norm_x * 0.35 + t * 0.04).rem_euclid(1.0));

                for y in 0..h {
                    let dy = (y as f32 - center_y).abs();
                    if dy <= thick {
                        let falloff = 1.0 - (dy / thick);
                        let density = (falloff * (0.72 + agc[bin] * 0.45)).clamp(0.0, 1.0);
                        let ch = if density > 0.80 {
                            '▓'
                        } else if density > 0.52 {
                            '▒'
                        } else if density > 0.24 {
                            '░'
                        } else {
                            '·'
                        };
                        let p = 2 + layer as u8 + if density > 0.7 { 1 } else { 0 };
                        if p >= grid_prio[y][x] {
                            let c = if density > 0.82 {
                                brighten_rgb(color, 0.25 + high * 0.25)
                            } else {
                                color
                            };
                            grid_chars[y][x] = (ch, Some(c));
                            grid_prio[y][x] = p;
                        }
                    }
                }

                // Crisp glowing Braille crest along the top edge of each curtain
                let py = ((center_y - thick * 0.15) * 4.0).clamp(0.0, ph - 1.0) as isize;
                let px0 = ((x as f32 / w.max(1) as f32) * pw) as isize;
                let crest_c = brighten_rgb(color, 0.48 + self.beat_pulse * 0.2);
                canvas.set_prio(px0, py, crest_c, 2 + layer as u8);
                canvas.set_prio(px0 + 1, py, crest_c, 2 + layer as u8);
            }
        }

        let mut lines = Vec::with_capacity(h);
        for y in 0..h {
            let mut spans: Vec<Span<'static>> = Vec::with_capacity(w);
            for x in 0..w {
                if let Some((bch, bc)) = canvas.cell_char(x, y) {
                    if grid_prio[y][x] >= 5 {
                        let (gch, gc) = grid_chars[y][x];
                        if gch == '▓' {
                            spans.push(Span::styled(
                                gch.to_string(),
                                Style::default().fg(gc.unwrap_or(bc)),
                            ));
                            continue;
                        }
                    }
                    spans.push(Span::styled(bch.to_string(), Style::default().fg(bc)));
                } else {
                    let (gch, gc) = grid_chars[y][x];
                    let style = match gc {
                        Some(c) => Style::default().fg(c),
                        None => Style::default(),
                    };
                    spans.push(Span::styled(gch.to_string(), style));
                }
            }
            lines.push(Line::from(spans));
        }
        f.render_widget(Paragraph::new(lines), area);
    }

    /// 3. Real-time 2D liquid-light interference plasma filling 100% of tile edge-to-edge.
    pub(super) fn render_chromatic_plasma_field(
        &self,
        f: &mut ratatui::Frame,
        area: Rect,
        spectrum: &[f32; 32],
    ) {
        if area.height < 2 || area.width < 4 {
            return;
        }
        let w = area.width as usize;
        let h = area.height as usize;
        let agc = self.agc_norm_spectrum(spectrum);
        let bass = self.band_energy(&agc, 0, 6);
        let mid = self.band_energy(&agc, 6, 18);
        let high = self.band_energy(&agc, 18, 32);
        let t = self.anim_phase as f32;

        let cx = w as f32 * 0.5;
        let cy = h as f32 * 0.5;
        let mut lines = Vec::with_capacity(h);

        for y in 0..h {
            let yf = (y as f32 - cy) * 0.34;
            let mut spans: Vec<Span<'static>> = Vec::with_capacity(w);
            for x in 0..w {
                let xf = (x as f32 - cx) * 0.17;
                let dist = (xf * xf + yf * yf).sqrt();
                let v1 = (xf * (1.2 + bass * 0.8) + t * 1.1).sin();
                let v2 = (yf * (1.3 + mid * 0.9) - t * 0.85).cos();
                let v3 = ((xf + yf) * 0.85 + t * 0.7).sin();
                let v4 = (dist * (1.4 + high * 0.7) - t * 1.65).sin();
                let norm = ((v1 + v2 + v3 + v4) * 0.25 + 1.0) * 0.5;

                let hue = (norm * 290.0 + t * 38.0 + dist * 16.0).rem_euclid(360.0);
                let sat = (0.78 + bass * 0.2).clamp(0.0, 1.0);
                let val = (0.68 + norm * 0.32).clamp(0.0, 1.0);
                let color = hsv_to_rgb(hue, sat, val);

                let ch = if norm > 0.84 {
                    "▓"
                } else if norm > 0.66 {
                    "▒"
                } else if norm > 0.42 {
                    "░"
                } else if norm > 0.22 {
                    "·"
                } else {
                    " "
                };
                spans.push(Span::styled(ch, Style::default().fg(color)));
            }
            lines.push(Line::from(spans));
        }

        f.render_widget(Paragraph::new(lines), area);
    }

    /// 4. Depth-layered 3D frequency ridgelines scrolling backward with hidden-line occlusion.
    pub(super) fn render_prism_ridge_3d(
        &self,
        f: &mut ratatui::Frame,
        area: Rect,
        spectrum: &[f32; 32],
    ) {
        if area.height < 3 || area.width < 6 {
            return;
        }
        let w = area.width as usize;
        let h = area.height as usize;
        let num_ridges = h.clamp(6, 14);
        let agc = self.agc_norm_spectrum(spectrum);
        let t = self.anim_phase as f32;

        let mut canvas = BrailleCanvas::new(w, h);
        let pw = canvas.pixel_width();
        let ph = canvas.pixel_height();
        // Track highest filled ridge pixel per column to create clean hidden-line occlusion
        let mut horizon_px = vec![ph as isize; pw];

        const RIDGE_STOPS: &[(u8, u8, u8)] = &[
            (255, 0, 127),  // Hot pink (front)
            (0, 240, 255),  // Neon cyan
            (168, 85, 247), // Ultraviolet
            (99, 102, 241), // Indigo
            (56, 189, 248), // Soft aqua (back)
        ];

        for r in 0..num_ridges {
            let depth = r as f32 / (num_ridges - 1).max(1) as f32; // 0 = front, 1 = back
            let baseline = (ph as f32) * (0.94 - depth * 0.68);
            let perspective = 1.0 - depth * 0.34;
            let amp = (ph as f32) * 0.28 * perspective;
            let ridge_color = gradient_rgb(RIDGE_STOPS, depth);
            let bright_color = if r == 0 {
                brighten_rgb(ridge_color, 0.35 + self.beat_pulse * 0.35)
            } else {
                ridge_color
            };

            let hist = self.waterfall_history.get(r * 2);
            let mut prev_y: Option<isize> = None;

            for px in 0..pw {
                let x_norm = (px as f32 / pw.max(1) as f32) - 0.5;
                let persp_x = (x_norm / perspective.max(0.35)) + 0.5;
                if !(0.0..=1.0).contains(&persp_x) {
                    prev_y = None;
                    continue;
                }
                let bin_f = persp_x * 31.0;
                let b0 = (bin_f.floor() as usize).min(31);
                let b1 = (b0 + 1).min(31);
                let frac = bin_f - b0 as f32;

                let sample = if let Some(row_data) = hist {
                    let s0 = self.agc_norm_db(*row_data.get(b0).unwrap_or(&-60.0));
                    let s1 = self.agc_norm_db(*row_data.get(b1).unwrap_or(&-60.0));
                    s0 + (s1 - s0) * frac
                } else {
                    agc[b0] + (agc[b1] - agc[b0]) * frac
                };

                // Center mountain boost + soft rolling silhouette
                let hill = (1.0 - (x_norm * 2.1).abs().min(1.0)).powf(1.2);
                let ripple = 0.08 * (persp_x * 11.0 + t * 0.9 + r as f32 * 0.7).sin().abs();
                let elev = (sample * 0.78 + ripple + hill * 0.16) * amp;
                let py = (baseline - elev).round().clamp(0.0, (ph - 1) as f32) as isize;

                if py < horizon_px[px] {
                    canvas.set_prio(px as isize, py, bright_color, (num_ridges - r) as u8);
                    if let Some(prev) = prev_y {
                        let lo = prev.min(py);
                        let hi = prev.max(py);
                        for yy in lo..=hi {
                            if yy < horizon_px[px] {
                                canvas.set_prio(
                                    px as isize,
                                    yy,
                                    bright_color,
                                    (num_ridges - r) as u8,
                                );
                            }
                        }
                    }
                    horizon_px[px] = py;
                }
                prev_y = Some(py);
            }
        }

        canvas.render(f, area);
    }

    /// 5. Flowing twin-helix silk ribbons (vertical inside tall tiles, horizontal inside wide tiles).
    pub(super) fn render_bioluminescent_jelly_waves(
        &self,
        f: &mut ratatui::Frame,
        area: Rect,
        spectrum: &[f32; 32],
        peak_l: f32,
        peak_r: f32,
    ) {
        if area.height < 2 || area.width < 4 {
            return;
        }
        let w = area.width as usize;
        let h = area.height as usize;
        let agc = self.agc_norm_spectrum(spectrum);
        let bass = self.band_energy(&agc, 0, 8);
        let bal = ((peak_r - peak_l) / 24.0).clamp(-0.35, 0.35);
        let t = self.anim_phase as f32;

        // Vertical helix when tile is tall/square-narrow, horizontal when wide
        let is_vertical = (h as f32 * 1.9) >= w as f32;
        let mut grid = vec![vec![(' ', None::<Color>); w]; h];

        if is_vertical {
            let cx = w as f32 * (0.5 + bal * 0.25);
            let max_amp = (w as f32 * 0.36).max(2.0);
            for y in 0..h {
                let yf = y as f32 / h.max(1) as f32;
                let bin = ((yf * 31.0) as usize).min(31);
                let amp = max_amp * (0.52 + agc[bin] * 0.42 + bass * 0.14);
                let theta = yf * std::f32::consts::TAU * 1.65 - t * 1.9;

                for strand in 0..3 {
                    let phase = strand as f32 * (std::f32::consts::TAU / 3.0);
                    let sx = cx + (theta + phase).sin() * amp;
                    let col_t = (yf * 0.65 + strand as f32 * 0.22 + t * 0.08).rem_euclid(1.0);
                    let color = ocean_neon_color(col_t);

                    let ix = sx.round().clamp(0.0, (w - 1) as f32) as usize;
                    let bead = (y + strand * 2 + (t * 4.0) as usize) % 6 == 0;
                    let ch = if bead {
                        '◉'
                    } else if strand == 0 {
                        '▓'
                    } else {
                        '▒'
                    };
                    let c = if bead {
                        brighten_rgb(color, 0.65)
                    } else {
                        color
                    };
                    grid[y][ix] = (ch, Some(c));
                    if ix > 0 && grid[y][ix - 1].1.is_none() {
                        grid[y][ix - 1] = ('░', Some(color));
                    }
                    if ix + 1 < w && grid[y][ix + 1].1.is_none() {
                        grid[y][ix + 1] = ('░', Some(color));
                    }
                }
            }
        } else {
            let cy = h as f32 * 0.5;
            let max_amp = (h as f32 * 0.38).max(1.5);
            for x in 0..w {
                let xf = x as f32 / w.max(1) as f32;
                let bin = ((xf * 31.0) as usize).min(31);
                let amp = max_amp * (0.48 + agc[bin] * 0.45 + bass * 0.14);
                let theta = xf * std::f32::consts::TAU * 2.1 - t * 1.9 + bal * 2.0;

                for strand in 0..3 {
                    let phase = strand as f32 * (std::f32::consts::TAU / 3.0);
                    let sy = cy + (theta + phase).sin() * amp;
                    let col_t = (xf * 0.65 + strand as f32 * 0.22 + t * 0.08).rem_euclid(1.0);
                    let color = ocean_neon_color(col_t);
                    let iy = sy.round().clamp(0.0, (h - 1) as f32) as usize;
                    let bead = (x + strand * 3 + (t * 5.0) as usize) % 9 == 0;
                    let ch = if bead { '◉' } else { '▓' };
                    let c = if bead {
                        brighten_rgb(color, 0.65)
                    } else {
                        color
                    };
                    grid[iy][x] = (ch, Some(c));
                    if iy > 0 && grid[iy - 1][x].1.is_none() {
                        grid[iy - 1][x] = ('░', Some(color));
                    }
                    if iy + 1 < h && grid[iy + 1][x].1.is_none() {
                        grid[iy + 1][x] = ('░', Some(color));
                    }
                }
            }
        }

        let lines: Vec<Line<'static>> = grid
            .into_iter()
            .map(|row| {
                Line::from(
                    row.into_iter()
                        .map(|(ch, c)| {
                            Span::styled(
                                ch.to_string(),
                                match c {
                                    Some(rgb) => Style::default().fg(rgb),
                                    None => Style::default(),
                                },
                            )
                        })
                        .collect::<Vec<_>>(),
                )
            })
            .collect();
        f.render_widget(Paragraph::new(lines), area);
    }

    /// 6. Multi-hue cascading digital rain rising out of glowing bottom-up pulse columns.
    pub(super) fn render_cyber_matrix_equalizer(
        &self,
        f: &mut ratatui::Frame,
        area: Rect,
        spectrum: &[f32; 32],
    ) {
        if area.height < 2 || area.width < 4 {
            return;
        }
        let w = area.width as usize;
        let h = area.height as usize;
        let agc = self.agc_norm_spectrum(spectrum);
        let t = self.anim_phase as f32;
        let rain_glyphs = ['│', '┆', '╎', '·', '░', '▒', '▓'];

        let mut lines = Vec::with_capacity(h);
        for row in 0..h {
            let from_bottom = h - 1 - row;
            let mut spans: Vec<Span<'static>> = Vec::with_capacity(w);
            for col in 0..w {
                if col % 2 == 1 {
                    spans.push(Span::styled(" ", Style::default()));
                    continue;
                }
                let bin = ((col * 32) / w.max(1)).min(31);
                let energy = agc[bin];
                let col_t = col as f32 / w.max(1) as f32;
                let base_color = prism_color((col_t + t * 0.05).rem_euclid(1.0));

                // Bottom-up spectrum pulse column
                let bar_h = ((energy * h as f32 * 0.68).round() as usize).max(1);
                if from_bottom < bar_h {
                    let lift = from_bottom as f32 / h.max(1) as f32;
                    let ch = if from_bottom + 1 == bar_h {
                        "▀"
                    } else if lift > 0.45 {
                        "▓"
                    } else {
                        "█"
                    };
                    let col_c = brighten_rgb(base_color, lift * 0.45 + self.beat_pulse * 0.15);
                    spans.push(Span::styled(ch, Style::default().fg(col_c)));
                    continue;
                }

                // Multi-hue cascading rain stream above the pulse column
                let seed = (col as u32).wrapping_mul(1664525).wrapping_add(1013904223);
                let speed = 3.2 + (seed % 5) as f32 * 0.9 + energy * 4.5;
                let trail_len = (4 + (seed % 5) as usize).min(h);
                let head = ((t * speed + (seed % 37) as f32) as usize) % (h + trail_len);
                if row <= head && head.saturating_sub(row) < trail_len {
                    let age = head - row;
                    if age == 0 {
                        spans.push(Span::styled(
                            "✧",
                            Style::default()
                                .fg(Color::Rgb(254, 249, 195))
                                .add_modifier(Modifier::BOLD),
                        ));
                    } else {
                        let g_idx = (age + (seed as usize)) % rain_glyphs.len();
                        let fade = 1.0 - age as f32 / trail_len as f32;
                        let drop_c = brighten_rgb(base_color, fade * 0.25);
                        spans.push(Span::styled(
                            rain_glyphs[g_idx].to_string(),
                            Style::default().fg(drop_c),
                        ));
                    }
                } else {
                    spans.push(Span::styled(" ", Style::default()));
                }
            }
            lines.push(Line::from(spans));
        }

        f.render_widget(Paragraph::new(lines), area);
    }
}
