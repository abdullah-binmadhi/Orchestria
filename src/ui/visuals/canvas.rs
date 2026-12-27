//! High-resolution 2x4 Unicode Braille canvas and truecolor RGB gradient helpers.
//!
//! Strictly preserves Orchestria's transparent terminal aesthetic:
//! every cell uses `Color::Reset` background and never sets `Modifier::UNDERLINED`.

use ratatui::layout::Rect;
use ratatui::style::{Color, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;

/// Unicode Braille dot bitmasks for a 2-column x 4-row sub-pixel cell.
const BRAILLE_BITS: [[u8; 2]; 4] = [[0x01, 0x08], [0x02, 0x10], [0x04, 0x20], [0x40, 0x80]];

/// Sub-pixel drawing canvas using Unicode Braille characters (2x4 dots per cell)
/// with per-cell foreground RGB color and strictly transparent (`Color::Reset`) background.
pub struct BrailleCanvas {
    pub width: usize,
    pub height: usize,
    masks: Vec<u8>,
    colors: Vec<Option<Color>>,
    /// Higher priority wins when multiple strokes share a cell.
    priorities: Vec<u8>,
}

impl BrailleCanvas {
    pub fn new(width: usize, height: usize) -> Self {
        let len = width.saturating_mul(height);
        Self {
            width,
            height,
            masks: vec![0; len],
            colors: vec![None; len],
            priorities: vec![0; len],
        }
    }

    pub fn pixel_width(&self) -> usize {
        self.width.saturating_mul(2)
    }

    pub fn pixel_height(&self) -> usize {
        self.height.saturating_mul(4)
    }

    #[inline]
    pub fn set(&mut self, px: isize, py: isize, color: Color) {
        self.set_prio(px, py, color, 1);
    }

    #[inline]
    pub fn set_prio(&mut self, px: isize, py: isize, color: Color, prio: u8) {
        if px < 0 || py < 0 {
            return;
        }
        let ux = px as usize;
        let uy = py as usize;
        let cx = ux / 2;
        let cy = uy / 4;
        if cx >= self.width || cy >= self.height {
            return;
        }
        let idx = cy * self.width + cx;
        self.masks[idx] |= BRAILLE_BITS[uy % 4][ux % 2];
        if prio >= self.priorities[idx] {
            self.priorities[idx] = prio;
            self.colors[idx] = Some(color);
        }
    }

    pub fn draw_line(&mut self, x0: f32, y0: f32, x1: f32, y1: f32, color: Color) {
        self.draw_line_prio(x0, y0, x1, y1, color, 1);
    }

    pub fn draw_line_prio(&mut self, x0: f32, y0: f32, x1: f32, y1: f32, color: Color, prio: u8) {
        let dx = x1 - x0;
        let dy = y1 - y0;
        let steps = dx.abs().max(dy.abs()).ceil() as usize;
        if steps == 0 {
            self.set_prio(x0.round() as isize, y0.round() as isize, color, prio);
            return;
        }
        let inv = 1.0 / steps as f32;
        for i in 0..=steps {
            let t = i as f32 * inv;
            let px = (x0 + dx * t).round() as isize;
            let py = (y0 + dy * t).round() as isize;
            self.set_prio(px, py, color, prio);
        }
    }

    pub fn draw_circle(&mut self, cx: f32, cy: f32, r: f32, color: Color) {
        self.draw_ellipse(cx, cy, r, r, color, 1);
    }

    pub fn draw_ellipse(&mut self, cx: f32, cy: f32, rx: f32, ry: f32, color: Color, prio: u8) {
        let max_r = rx.max(ry).max(1.0);
        let steps = (max_r * std::f32::consts::TAU * 1.15).clamp(24.0, 360.0) as usize;
        for i in 0..steps {
            let theta = (i as f32 / steps as f32) * std::f32::consts::TAU;
            let px = (cx + theta.cos() * rx).round() as isize;
            let py = (cy + theta.sin() * ry).round() as isize;
            self.set_prio(px, py, color, prio);
        }
    }

    pub fn draw_polygon(
        &mut self,
        cx: f32,
        cy: f32,
        rx: f32,
        ry: f32,
        sides: usize,
        rotation: f32,
        color: Color,
    ) {
        if sides < 3 {
            return;
        }
        for i in 0..sides {
            let a0 = rotation + (i as f32 / sides as f32) * std::f32::consts::TAU;
            let a1 = rotation + ((i + 1) as f32 / sides as f32) * std::f32::consts::TAU;
            let x0 = cx + a0.cos() * rx;
            let y0 = cy + a0.sin() * ry;
            let x1 = cx + a1.cos() * rx;
            let y1 = cy + a1.sin() * ry;
            self.draw_line(x0, y0, x1, y1, color);
        }
    }

    pub fn cell_char(&self, cx: usize, cy: usize) -> Option<(char, Color)> {
        if cx >= self.width || cy >= self.height {
            return None;
        }
        let idx = cy * self.width + cx;
        let mask = self.masks[idx];
        if mask == 0 {
            return None;
        }
        let ch = char::from_u32(0x2800 + mask as u32).unwrap_or(' ');
        let col = self.colors[idx].unwrap_or(Color::White);
        Some((ch, col))
    }

    pub fn into_lines(self) -> Vec<Line<'static>> {
        let mut lines = Vec::with_capacity(self.height);
        for cy in 0..self.height {
            let mut spans: Vec<Span<'static>> = Vec::with_capacity(self.width);
            let mut run_text = String::new();
            let mut run_color: Option<Color> = None;

            for cx in 0..self.width {
                let idx = cy * self.width + cx;
                let mask = self.masks[idx];
                let (ch, col) = if mask == 0 {
                    (' ', None)
                } else {
                    (
                        char::from_u32(0x2800 + mask as u32).unwrap_or(' '),
                        self.colors[idx],
                    )
                };
                if col == run_color {
                    run_text.push(ch);
                } else {
                    if !run_text.is_empty() {
                        let style = match run_color {
                            Some(c) => Style::default().fg(c),
                            None => Style::default(),
                        };
                        spans.push(Span::styled(std::mem::take(&mut run_text), style));
                    }
                    run_color = col;
                    run_text.push(ch);
                }
            }
            if !run_text.is_empty() {
                let style = match run_color {
                    Some(c) => Style::default().fg(c),
                    None => Style::default(),
                };
                spans.push(Span::styled(run_text, style));
            }
            lines.push(Line::from(spans));
        }
        lines
    }

    pub fn render(self, f: &mut ratatui::Frame, area: Rect) {
        f.render_widget(Paragraph::new(self.into_lines()), area);
    }
}

/// Linearly interpolates between two RGB triplets, clamping `t` to `[0.0, 1.0]`.
#[inline]
pub fn lerp_rgb(a: (u8, u8, u8), b: (u8, u8, u8), t: f32) -> (u8, u8, u8) {
    let t = t.clamp(0.0, 1.0);
    let r = (a.0 as f32 + (b.0 as f32 - a.0 as f32) * t)
        .round()
        .clamp(0.0, 255.0) as u8;
    let g = (a.1 as f32 + (b.1 as f32 - a.1 as f32) * t)
        .round()
        .clamp(0.0, 255.0) as u8;
    let bl = (a.2 as f32 + (b.2 as f32 - a.2 as f32) * t)
        .round()
        .clamp(0.0, 255.0) as u8;
    (r, g, bl)
}

/// Samples a multi-stop RGB gradient smoothly across `t` in `[0.0, 1.0]`.
pub fn gradient_rgb(stops: &[(u8, u8, u8)], t: f32) -> Color {
    if stops.is_empty() {
        return Color::White;
    }
    if stops.len() == 1 {
        let (r, g, b) = stops[0];
        return Color::Rgb(r, g, b);
    }
    let t = t.clamp(0.0, 1.0);
    let scaled = t * (stops.len() - 1) as f32;
    let idx = (scaled.floor() as usize).min(stops.len() - 2);
    let local_t = scaled - idx as f32;
    let (r, g, b) = lerp_rgb(stops[idx], stops[idx + 1], local_t);
    Color::Rgb(r, g, b)
}

/// Brightens an RGB color toward white-gold by `amount` in `[0.0, 1.0]`.
#[inline]
pub fn brighten_rgb(color: Color, amount: f32) -> Color {
    let t = amount.clamp(0.0, 1.0);
    match color {
        Color::Rgb(r, g, b) => {
            let (nr, ng, nb) = lerp_rgb((r, g, b), (255, 250, 224), t);
            Color::Rgb(nr, ng, nb)
        }
        other => other,
    }
}

/// Converts HSV (`h` in degrees wrapped `[0, 360)`, `s`/`v` in `[0, 1]`) to `Color::Rgb`.
pub fn hsv_to_rgb(h: f32, s: f32, v: f32) -> Color {
    let h = h.rem_euclid(360.0);
    let s = s.clamp(0.0, 1.0);
    let v = v.clamp(0.0, 1.0);
    let c = v * s;
    let x = c * (1.0 - ((h / 60.0) % 2.0 - 1.0).abs());
    let m = v - c;
    let (r1, g1, b1) = match (h / 60.0) as u8 {
        0 => (c, x, 0.0),
        1 => (x, c, 0.0),
        2 => (0.0, c, x),
        3 => (0.0, x, c),
        4 => (x, 0.0, c),
        _ => (c, 0.0, x),
    };
    Color::Rgb(
        ((r1 + m) * 255.0).round().clamp(0.0, 255.0) as u8,
        ((g1 + m) * 255.0).round().clamp(0.0, 255.0) as u8,
        ((b1 + m) * 255.0).round().clamp(0.0, 255.0) as u8,
    )
}

/// Violet -> Hot Pink -> Amber Gold -> Emerald -> Neon Cyan -> Ice Blue.
pub fn prism_color(t: f32) -> Color {
    const STOPS: &[(u8, u8, u8)] = &[
        (139, 92, 246),
        (255, 0, 127),
        (255, 176, 0),
        (0, 255, 159),
        (0, 240, 255),
        (165, 243, 252),
    ];
    gradient_rgb(STOPS, t)
}

/// Emerald -> Electric Mint -> Aurora Cyan -> Ultraviolet -> Soft Rose.
pub fn aurora_color(t: f32) -> Color {
    const STOPS: &[(u8, u8, u8)] = &[
        (16, 185, 129),
        (52, 245, 197),
        (34, 211, 238),
        (168, 85, 247),
        (251, 113, 133),
    ];
    gradient_rgb(STOPS, t)
}

/// Blazing Yellow-Gold -> Tangerine -> Hot Pink -> Deep Magenta -> Ultraviolet.
pub fn sunset_color(t: f32) -> Color {
    const STOPS: &[(u8, u8, u8)] = &[
        (254, 240, 138),
        (255, 153, 0),
        (255, 42, 133),
        (192, 38, 211),
        (109, 40, 217),
    ];
    gradient_rgb(STOPS, t)
}

/// High-visibility spectrogram thermal ramp: Deep Cobalt -> Cyan -> Emerald -> Gold -> Hot Pink.
pub fn thermal_color(t: f32) -> Color {
    const STOPS: &[(u8, u8, u8)] = &[
        (56, 102, 224),
        (0, 210, 255),
        (16, 245, 160),
        (255, 210, 48),
        (255, 46, 118),
    ];
    gradient_rgb(STOPS, t)
}

/// Deep Cobalt -> Electric Aqua -> Turquoise -> Bioluminescent Magenta -> Pearl.
pub fn ocean_neon_color(t: f32) -> Color {
    const STOPS: &[(u8, u8, u8)] = &[
        (59, 130, 246),
        (6, 182, 212),
        (45, 212, 191),
        (244, 114, 182),
        (240, 249, 255),
    ];
    gradient_rgb(STOPS, t)
}
