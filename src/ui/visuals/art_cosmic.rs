//! Visual Art showcase renderers (Cosmic, Geometric & Perspective family):
//! 7. Neon Mandala Bloom
//! 8. Cosmic Warp Starfield
//! 9. Synthwave Sunset & Grid
//! 10. Solar Eclipse Corona
//! 11. Bass Ripple & Fireflies
//! 12. Infinite Prism Tunnel
//!
//! Strictly uses 24-bit foreground RGB on transparent (`Color::Reset`) backgrounds.

use ratatui::layout::Rect;
use ratatui::style::{Color, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;

use super::canvas::{brighten_rgb, gradient_rgb, hsv_to_rgb, sunset_color, BrailleCanvas};
use super::VisualsDashboard;

impl VisualsDashboard {
    /// 7. Rotating 6/8/12-fold kaleidoscope flower blooming with bass kicks.
    pub(super) fn render_neon_mandala_bloom(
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
        let agc = self.agc_norm_spectrum(spectrum);
        let bass = self.band_energy(&agc, 0, 6);
        let mid = self.band_energy(&agc, 6, 18);
        let high = self.band_energy(&agc, 18, 32);
        let t = self.anim_phase as f32;

        let mut canvas = BrailleCanvas::new(w, h);
        let cx = canvas.pixel_width() as f32 * 0.5;
        let cy = canvas.pixel_height() as f32 * 0.5;
        let max_r = cx.min(cy) * 0.90;

        // Layer 1: Outer cyan lacework (12 petals)
        let steps = 220usize;
        let r_outer = max_r * (0.68 + bass * 0.24 + self.beat_pulse * 0.08);
        let rot1 = t * (0.35 + high * 0.45);
        for i in 0..steps {
            let theta = (i as f32 / steps as f32) * std::f32::consts::TAU;
            let k = 6.0;
            let r = r_outer * (0.62 + 0.38 * (k * theta + rot1).cos());
            let px = (cx + theta.cos() * r).round() as isize;
            let py = (cy + theta.sin() * r).round() as isize;
            let c = gradient_rgb(
                &[(157, 78, 221), (0, 240, 255)],
                (theta / std::f32::consts::TAU).sin().abs(),
            );
            canvas.set_prio(px, py, c, 2);
        }

        // Layer 2: Mid electric violet & hot pink bloom (8 petals)
        let r_mid = max_r * (0.48 + mid * 0.26 + bass * 0.10);
        let rot2 = -t * 0.55;
        for i in 0..180 {
            let theta = (i as f32 / 180.0) * std::f32::consts::TAU;
            let r = r_mid * (0.55 + 0.45 * (4.0 * theta + rot2).cos());
            let px = (cx + theta.cos() * r).round() as isize;
            let py = (cy + theta.sin() * r).round() as isize;
            let c = gradient_rgb(
                &[(255, 42, 133), (157, 78, 221)],
                (i as f32 / 180.0 * 4.0).sin().abs(),
            );
            canvas.set_prio(px, py, c, 3);
        }

        // Layer 3: Inner golden core ring (6 petals)
        let r_core = max_r * (0.24 + self.beat_pulse * 0.16);
        for i in 0..96 {
            let theta = (i as f32 / 96.0) * std::f32::consts::TAU;
            let r = r_core * (0.65 + 0.35 * (3.0 * theta + t * 0.9).cos());
            let px = (cx + theta.cos() * r).round() as isize;
            let py = (cy + theta.sin() * r).round() as isize;
            canvas.set_prio(px, py, Color::Rgb(255, 230, 0), 4);
        }

        // Radial spokes & orbiting spark dots
        for s in 0..8 {
            let a = (s as f32 / 8.0) * std::f32::consts::TAU + rot1 * 0.5;
            let spark_r = max_r * (0.86 + 0.10 * (t * 2.4 + s as f32).sin());
            let sx = (cx + a.cos() * spark_r).round() as isize;
            let sy = (cy + a.sin() * spark_r).round() as isize;
            canvas.set_prio(sx, sy, Color::Rgb(254, 249, 195), 5);
        }

        canvas.render(f, area);
    }

    /// 8. Radial 3D starfield stretching into colored warp streaks on bass surges.
    pub(super) fn render_cosmic_warp_starfield(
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
        let high = self.band_energy(&agc, 18, 32);
        let speed = 0.55 + bass * 1.45 + self.beat_pulse * 0.85;
        let t = self.anim_phase as f32;

        let mut canvas = BrailleCanvas::new(w, h);
        let cx = canvas.pixel_width() as f32 * 0.5;
        let cy = canvas.pixel_height() as f32 * 0.5;
        let max_r = (cx * cx + cy * cy).sqrt().max(4.0);

        const STAR_COLORS: &[(u8, u8, u8)] = &[
            (224, 242, 254), // Ice white
            (0, 229, 255),   // Neon cyan
            (255, 42, 133),  // Magenta streak
            (250, 204, 21),  // Golden supernova
        ];

        // Pulsing nebula vanishing-point halo
        let core_r = 2.0 + bass * 3.5 + self.beat_pulse * 2.5;
        canvas.draw_ellipse(cx, cy, core_r * 1.4, core_r, Color::Rgb(168, 85, 247), 2);
        canvas.draw_ellipse(
            cx,
            cy,
            core_r * 0.6,
            core_r * 0.45,
            Color::Rgb(254, 240, 138),
            3,
        );

        let star_count = (w * h / 7).clamp(28, 120);
        for i in 0..star_count {
            let hash = (i as u32).wrapping_mul(2654435761);
            let angle = ((hash & 0xFFFF) as f32 / 65535.0) * std::f32::consts::TAU;
            let phase_off = ((hash >> 16) as f32 / 65535.0) * 1.0;
            let z = (phase_off + t * speed * 0.42).fract(); // 0 = far, 1 = close
            let dist = z * z * max_r;
            let streak = (0.04 + bass * 0.14 + high * 0.06) * max_r * z;
            let x1 = cx + angle.cos() * dist;
            let y1 = cy + angle.sin() * dist;
            let x0 = cx + angle.cos() * (dist - streak).max(1.0);
            let y0 = cy + angle.sin() * (dist - streak).max(1.0);
            let c_idx = (i + (z * 3.0) as usize) % STAR_COLORS.len();
            let (r, g, b) = STAR_COLORS[c_idx];
            let color = brighten_rgb(Color::Rgb(r, g, b), z * 0.45);
            canvas.draw_line_prio(x0, y0, x1, y1, color, 1 + (z * 3.0) as u8);
        }

        canvas.render(f, area);
    }

    /// 9. Horizontally-sliced sunset disc behind audio mountain peaks over a scrolling 3D grid.
    pub(super) fn render_synthwave_sunset_grid(
        &self,
        f: &mut ratatui::Frame,
        area: Rect,
        spectrum: &[f32; 32],
    ) {
        if area.height < 4 || area.width < 8 {
            return;
        }
        let w = area.width as usize;
        let h = area.height as usize;
        let horizon_y = ((h as f32 * 0.56).round() as usize).clamp(2, h - 2);
        let agc = self.agc_norm_spectrum(spectrum);
        let bass = self.band_energy(&agc, 0, 6);
        let t = self.anim_phase as f32;

        let mut grid = vec![vec![(' ', None::<Color>); w]; h];

        // 1. Twinkling retro sky stars
        for i in 0..(w / 3).clamp(4, 30) {
            let hash = (i as u32).wrapping_mul(2246822519);
            let sx = (hash as usize) % w;
            let sy = ((hash >> 11) as usize) % horizon_y;
            let glow = (t * 2.0 + i as f32).sin() * 0.5 + 0.5;
            if glow > 0.35 {
                grid[sy][sx] = (
                    if glow > 0.85 { '✧' } else { '·' },
                    Some(Color::Rgb(224, 242, 254)),
                );
            }
        }

        // 2. Sliced golden -> tangerine -> hot pink sunset disc
        let sun_cx = w as f32 * 0.5;
        let sun_cy = horizon_y as f32 * 0.72;
        let sun_ry = (horizon_y as f32 * 0.68).max(2.0);
        let sun_rx = sun_ry * 2.15;
        for y in 0..horizon_y {
            let dy = (y as f32 - sun_cy) / sun_ry;
            if dy.abs() > 1.0 {
                continue;
            }
            // Classic horizontal synthwave slices in the lower half of the sun
            if dy > 0.15 && (y % 2 == 1) && dy < 0.9 {
                continue;
            }
            let half_w = ((1.0 - dy * dy).sqrt() * sun_rx).round() as isize;
            let t_sun = ((dy + 1.0) * 0.5).clamp(0.0, 1.0);
            let sun_col = sunset_color(t_sun * 0.75);
            for dx in -half_w..=half_w {
                let x = (sun_cx as isize + dx) as usize;
                if x < w {
                    grid[y][x] = ('█', Some(sun_col));
                }
            }
        }

        // 3. Audio-reactive mountain skyline on the horizon
        for x in 0..w {
            let norm_x = x as f32 / w.max(1) as f32;
            let edge = ((norm_x - 0.5).abs() * 2.0).clamp(0.0, 1.0);
            let bin = ((norm_x * 31.0) as usize).min(31);
            let peak_h = (edge * horizon_y as f32 * 0.52 + agc[bin] * horizon_y as f32 * 0.34)
                .min((horizon_y - 1) as f32);
            let top_y = horizon_y.saturating_sub(peak_h.round() as usize);
            if top_y < horizon_y {
                grid[top_y][x] = ('▄', Some(Color::Rgb(0, 240, 255)));
                for y in (top_y + 1)..horizon_y {
                    grid[y][x] = (' ', None);
                }
            }
        }

        // 4. Glowing horizon line
        let horiz_c = brighten_rgb(Color::Rgb(255, 0, 127), self.beat_pulse * 0.45);
        for x in 0..w {
            grid[horizon_y][x] = ('━', Some(horiz_c));
        }

        // 5. Scrolling 3D perspective wireframe floor
        let floor_h = h.saturating_sub(horizon_y + 1).max(1);
        let scroll = (t * (1.2 + bass * 2.1)).fract();
        for fy in 0..floor_h {
            let y = horizon_y + 1 + fy;
            let z = (fy as f32 + 0.5) / floor_h as f32;
            let grid_t = (z * 4.5 - scroll).fract();
            let is_horiz = grid_t < 0.22;
            let row_col = gradient_rgb(&[(255, 0, 127), (0, 240, 255)], z);

            for x in 0..w {
                let norm = (x as f32 / w.max(1) as f32) - 0.5;
                let persp = norm / (0.28 + z * 0.95);
                let is_vert = ((persp * 7.5).abs().fract()) < 0.08;
                if is_horiz && is_vert {
                    grid[y][x] = ('┼', Some(Color::Rgb(254, 240, 138)));
                } else if is_horiz {
                    grid[y][x] = ('─', Some(row_col));
                } else if is_vert {
                    let ch = if norm < -0.05 {
                        '╱'
                    } else if norm > 0.05 {
                        '╲'
                    } else {
                        '│'
                    };
                    grid[y][x] = (ch, Some(Color::Rgb(0, 240, 255)));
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

    /// 10. Dark lunar disc ringed by 360-degree Braille flame flares driven by all 32 spectrum bands.
    pub(super) fn render_solar_eclipse_ring(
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
        let agc = self.agc_norm_spectrum(spectrum);
        let t = self.anim_phase as f32;

        let mut canvas = BrailleCanvas::new(w, h);
        let cx = canvas.pixel_width() as f32 * 0.5;
        let cy = canvas.pixel_height() as f32 * 0.5;
        let base_r = cx.min(cy) * 0.42;
        let max_flare = cx.min(cy) * 0.54;

        const CORONA: &[(u8, u8, u8)] = &[
            (254, 240, 138), // White-gold inner ring
            (249, 115, 22),  // Fiery amber
            (236, 72, 153),  // Crimson-magenta
            (124, 58, 237),  // Ultraviolet outer glow
        ];

        // 360-degree spectrum flame rays
        let rays = 64usize;
        for i in 0..rays {
            let bin = (i / 2).min(31);
            let next_bin = (bin + 1).min(31);
            let energy = (agc[bin] + agc[next_bin]) * 0.5;
            let angle = (i as f32 / rays as f32) * std::f32::consts::TAU + t * 0.12;
            let shimmer = 0.08 * (t * 3.1 + i as f32 * 0.9).sin().abs();
            let ray_len = max_flare * (0.18 + energy * 0.85 + shimmer + self.beat_pulse * 0.12);

            let x0 = cx + angle.cos() * base_r;
            let y0 = cy + angle.sin() * base_r;
            let x1 = cx + angle.cos() * (base_r + ray_len);
            let y1 = cy + angle.sin() * (base_r + ray_len);

            let steps = (ray_len.ceil() as usize).max(2);
            for s in 0..=steps {
                let frac = s as f32 / steps as f32;
                let px = (x0 + (x1 - x0) * frac).round() as isize;
                let py = (y0 + (y1 - y0) * frac).round() as isize;
                let c = gradient_rgb(CORONA, frac);
                canvas.set_prio(px, py, c, 2 + (1.0 - frac) as u8);
            }
        }

        // Blazing white-gold inner eclipse edge
        canvas.draw_ellipse(
            cx,
            cy,
            base_r,
            base_r,
            brighten_rgb(Color::Rgb(254, 240, 138), 0.35 + self.beat_pulse * 0.45),
            5,
        );

        // Orbiting ember sparks
        for s in 0..10 {
            let a = (s as f32 / 10.0) * std::f32::consts::TAU - t * 0.85;
            let r = base_r + max_flare * (0.48 + 0.32 * (t * 1.8 + s as f32).sin());
            let sx = (cx + a.cos() * r).round() as isize;
            let sy = (cy + a.sin() * r).round() as isize;
            canvas.set_prio(sx, sy, Color::Rgb(250, 204, 21), 5);
        }

        canvas.render(f, area);
    }

    /// 11. Expanding concentric beat shockwave rings surrounded by jewel-toned fireflies.
    pub(super) fn render_firefly_galaxy_pulse(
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
        let high = self.band_energy(&agc, 18, 32);
        let t = self.anim_phase as f32;

        let mut canvas = BrailleCanvas::new(w, h);
        let cx = canvas.pixel_width() as f32 * 0.5;
        let cy = canvas.pixel_height() as f32 * 0.5;
        let max_r = cx.min(cy) * 0.96;

        const JEWEL: &[(u8, u8, u8)] = &[
            (251, 191, 36),  // Amber-gold
            (251, 113, 133), // Coral-pink
            (52, 211, 153),  // Mint-emerald
            (56, 189, 248),  // Sky-cyan
        ];

        // Beat-spawned shockwave ripples
        for (i, &(age, strength)) in self.ripples.iter().enumerate() {
            let r = (age * max_r * 1.05).max(1.5);
            if r <= max_r * 1.15 {
                let (cr, cg, cb) = JEWEL[i % JEWEL.len()];
                let color = brighten_rgb(
                    Color::Rgb(cr, cg, cb),
                    (1.0 - age).clamp(0.0, 0.55) * strength,
                );
                canvas.draw_ellipse(cx, cy, r, r, color, 2);
            }
        }

        // Always keep 2 gentle breathing rings visible even during quiet intros
        for k in 0..2 {
            let phase = (t * 0.45 + k as f32 * 0.5).fract();
            let r = phase * max_r;
            let (cr, cg, cb) = JEWEL[k % JEWEL.len()];
            canvas.draw_ellipse(cx, cy, r, r, Color::Rgb(cr, cg, cb), 1);
        }

        // Swirling fireflies flaring on treble/snare peaks
        let count = (w * h / 14).clamp(16, 60);
        for i in 0..count {
            let fi = i as f32;
            let orbit = max_r * (0.20 + ((i * 37) % 100) as f32 * 0.0078);
            let ang = fi * 0.72 + t * (0.35 + (i % 5) as f32 * 0.14);
            let wobble = (t * 2.1 + fi * 1.3).sin() * max_r * 0.06;
            let px = (cx + ang.cos() * (orbit + wobble)).round() as isize;
            let py = (cy + ang.sin() * (orbit - wobble)).round() as isize;
            let (cr, cg, cb) = JEWEL[i % JEWEL.len()];
            let flare = if ((t * 3.0 + fi).sin() > 0.55) || high > 0.42 {
                0.55
            } else {
                0.0
            };
            let color = brighten_rgb(Color::Rgb(cr, cg, cb), flare);
            canvas.set_prio(px, py, color, 4);
            if flare > 0.2 {
                canvas.set_prio(px + 1, py, color, 4);
            }
        }

        canvas.render(f, area);
    }

    /// 12. Nested rotating polygons rushing outward in 3D perspective.
    pub(super) fn render_kaleidoscope_prism_tunnel(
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
        let t = self.anim_phase as f32;

        let mut canvas = BrailleCanvas::new(w, h);
        let cx = canvas.pixel_width() as f32 * 0.5;
        let cy = canvas.pixel_height() as f32 * 0.5;
        let max_rx = cx * 0.96;
        let max_ry = cy * 0.96;

        let rings = 8usize;
        let sides = 6usize;
        for r_idx in 0..rings {
            let depth = ((r_idx as f32 / rings as f32) + t * (0.28 + bass * 0.35)).fract();
            let scale = depth * depth;
            let rx = (max_rx * scale * (1.0 + self.beat_pulse * 0.08)).max(1.5);
            let ry = (max_ry * scale * (1.0 + self.beat_pulse * 0.08)).max(1.5);
            let rot = t * 0.45 + r_idx as f32 * 0.28 + depth * 0.9;
            let hue = (depth * 300.0 + t * 52.0 + r_idx as f32 * 24.0).rem_euclid(360.0);
            let color = brighten_rgb(hsv_to_rgb(hue, 0.92, 0.72 + depth * 0.28), depth * 0.25);

            // Flex polygon vertices gently with the live spectrum
            let mut pts = [(0.0f32, 0.0f32); 6];
            for s in 0..sides {
                let a = rot + (s as f32 / sides as f32) * std::f32::consts::TAU;
                let flex = 1.0 + agc[(s * 5 + r_idx) % 32] * 0.14;
                pts[s] = (cx + a.cos() * rx * flex, cy + a.sin() * ry * flex);
            }
            for s in 0..sides {
                let (x0, y0) = pts[s];
                let (x1, y1) = pts[(s + 1) % sides];
                canvas.draw_line_prio(x0, y0, x1, y1, color, 1 + (depth * 4.0) as u8);
            }
        }

        // Bright center diamond anchor
        let core_col = Color::Rgb(254, 240, 138);
        canvas.draw_polygon(
            cx,
            cy,
            3.0 + self.beat_pulse * 3.0,
            3.0 + self.beat_pulse * 3.0,
            4,
            t * 1.4,
            core_col,
        );
        canvas.render(f, area);
    }
}
