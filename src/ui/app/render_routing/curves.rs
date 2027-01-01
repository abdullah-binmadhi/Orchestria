//! Shared high-resolution Unicode Braille curve renderers for routing & sound panels.

use std::collections::VecDeque;

use ratatui::style::{Color, Style};
use ratatui::text::{Line, Span};

// A large plot can contain thousands of adjacent cells with identical styles.
// Keep the axis separate and allocate one string for each run of plot cells.
fn push_cell(spans: &mut Vec<Span<'static>>, glyph: char, style: Style) {
    if spans.len() > 1 {
        if let Some(last) = spans.last_mut().filter(|last| last.style == style) {
            last.content.to_mut().push(glyph);
            return;
        }
    }
    spans.push(Span::styled(glyph.to_string(), style));
}

/// Renders a smooth, high-resolution 2×4 Unicode Braille curve (line or filled area)
/// with zero colored backgrounds and clean plain-English Y-axis labels.
#[allow(clippy::too_many_arguments)]
pub(crate) fn render_braille_curve(
    samples: &VecDeque<f32>,
    min_val: f32,
    max_val: f32,
    width: usize,
    height: usize,
    y_labels: [&str; 3],
    line_color: Color,
    peak_color: Color,
    dim_color: Color,
    filled: bool,
    ref_val: Option<f32>,
) -> Vec<Line<'static>> {
    let rows = height.max(2);
    let cols = width.max(8);
    let px_w = cols * 2;
    let px_h = rows * 4;
    let span = (max_val - min_val).max(0.001);

    // Resample input into `px_w` smooth sub-column points
    let mut pts = vec![min_val; px_w];
    if !samples.is_empty() {
        let n = samples.len();
        for x in 0..px_w {
            let pos = if px_w > 1 {
                (x as f32 / (px_w - 1) as f32) * (n.saturating_sub(1)) as f32
            } else {
                0.0
            };
            let i0 = (pos.floor() as usize).min(n - 1);
            let i1 = (i0 + 1).min(n - 1);
            let frac = pos - i0 as f32;
            let v = samples[i0] * (1.0 - frac) + samples[i1] * frac;
            pts[x] = v.clamp(min_val, max_val);
        }
    }

    // Braille dot bitmask lookup [dy 0..4][dx 0..2]
    const DOT_BITS: [[u8; 2]; 4] = [[0x01, 0x08], [0x02, 0x10], [0x04, 0x20], [0x40, 0x80]];

    let mut mask_grid = vec![vec![0u8; cols]; rows];
    let mut ref_grid = vec![vec![0u8; cols]; rows];

    if let Some(rv) = ref_val {
        let rnorm = ((rv - min_val) / span).clamp(0.0, 1.0);
        let ry = ((1.0 - rnorm) * (px_h - 1) as f32).round() as usize;
        let row = (ry / 4).min(rows - 1);
        let dy = ry % 4;
        for c in 0..cols {
            ref_grid[row][c] |= DOT_BITS[dy][0];
        }
    }

    let mut prev_py: Option<usize> = None;
    for (x, &v) in pts.iter().enumerate() {
        let norm = ((v - min_val) / span).clamp(0.0, 1.0);
        let py = ((1.0 - norm) * (px_h - 1) as f32).round() as usize;
        let col = x / 2;
        let dx = x % 2;

        if filled {
            for y in py..px_h {
                mask_grid[y / 4][col] |= DOT_BITS[y % 4][dx];
            }
        } else {
            let y_start = prev_py.map(|p| p.min(py)).unwrap_or(py);
            let y_end = prev_py.map(|p| p.max(py)).unwrap_or(py);
            for y in y_start..=y_end {
                mask_grid[y / 4][col] |= DOT_BITS[y % 4][dx];
            }
        }
        prev_py = Some(py);
    }

    let mut lines = Vec::with_capacity(rows);
    let mid_row = rows / 2;
    for row in 0..rows {
        let lbl = if row == 0 {
            y_labels[0]
        } else if row == rows - 1 {
            y_labels[2]
        } else if rows >= 3 && row == mid_row {
            y_labels[1]
        } else {
            "     "
        };
        let axis_glyph = if row == rows - 1 { "└" } else { "┤" };
        let mut spans: Vec<Span<'static>> = vec![Span::styled(
            format!(" {:>5} {}", lbl, axis_glyph),
            Style::default().fg(dim_color),
        )];

        for col in 0..cols {
            let m = mask_grid[row][col];
            let r = ref_grid[row][col];
            if m != 0 {
                let ch = char::from_u32(0x2800 + (m | r) as u32).unwrap_or('⣿');
                let color = if row == 0 { peak_color } else { line_color };
                push_cell(&mut spans, ch, Style::default().fg(color));
            } else if r != 0 {
                let ch = char::from_u32(0x2800 + r as u32).unwrap_or('⠄');
                push_cell(&mut spans, ch, Style::default().fg(dim_color));
            } else if row == rows - 1 {
                push_cell(&mut spans, '─', Style::default().fg(dim_color));
            } else {
                push_cell(&mut spans, ' ', Style::default());
            }
        }
        lines.push(Line::from(spans));
    }
    lines
}

/// Renders a threshold-aware 2x4 Unicode Braille curve for Hearing Safety.
/// Cells above `limit_val` are highlighted in `over_color`, cells at/below stay in `safe_color`.
pub(crate) fn render_hearing_braille_curve(
    samples: &VecDeque<f32>,
    min_val: f32,
    max_val: f32,
    limit_val: f32,
    width: usize,
    height: usize,
    y_labels: [String; 3],
    safe_color: Color,
    over_color: Color,
    dim_color: Color,
) -> Vec<Line<'static>> {
    let rows = height.max(2);
    let cols = width.max(8);
    let px_w = cols * 2;
    let px_h = rows * 4;
    let span = (max_val - min_val).max(0.001);

    let mut pts = vec![min_val; px_w];
    if !samples.is_empty() {
        let n = samples.len();
        for (x, pt) in pts.iter_mut().enumerate() {
            let pos = if px_w > 1 {
                (x as f32 / (px_w - 1) as f32) * n.saturating_sub(1) as f32
            } else {
                0.0
            };
            let i0 = (pos.floor() as usize).min(n - 1);
            let i1 = (i0 + 1).min(n - 1);
            let frac = pos - i0 as f32;
            *pt = (samples[i0] * (1.0 - frac) + samples[i1] * frac).clamp(min_val, max_val);
        }
    }

    const DOT_BITS: [[u8; 2]; 4] = [[0x01, 0x08], [0x02, 0x10], [0x04, 0x20], [0x40, 0x80]];

    let lim_norm = ((limit_val - min_val) / span).clamp(0.0, 1.0);
    let lim_py = ((1.0 - lim_norm) * (px_h - 1) as f32).round() as usize;
    let lim_row = (lim_py / 4).min(rows - 1);
    let lim_dy = lim_py % 4;

    let mut safe_grid = vec![vec![0u8; cols]; rows];
    let mut over_grid = vec![vec![0u8; cols]; rows];
    let mut ref_grid = vec![vec![0u8; cols]; rows];

    for c in 0..cols {
        ref_grid[lim_row][c] |= DOT_BITS[lim_dy][0];
    }

    for (x, &v) in pts.iter().enumerate() {
        let norm = ((v - min_val) / span).clamp(0.0, 1.0);
        let py = ((1.0 - norm) * (px_h - 1) as f32).round() as usize;
        let col = x / 2;
        let dx = x % 2;
        for y in py..px_h {
            let r = y / 4;
            let dy = y % 4;
            if y < lim_py {
                over_grid[r][col] |= DOT_BITS[dy][dx];
            } else {
                safe_grid[r][col] |= DOT_BITS[dy][dx];
            }
        }
    }

    let mut lines = Vec::with_capacity(rows);
    for row in 0..rows {
        let lbl = if row == 0 {
            y_labels[0].as_str()
        } else if row == rows - 1 {
            y_labels[2].as_str()
        } else if row == lim_row {
            y_labels[1].as_str()
        } else {
            "     "
        };
        let axis_glyph = if row == rows - 1 {
            "└"
        } else if row == lim_row {
            "┼"
        } else {
            "┤"
        };
        let mut spans: Vec<Span<'static>> = vec![Span::styled(
            format!(" {:>5} {}", lbl, axis_glyph),
            Style::default().fg(if row == lim_row {
                over_color
            } else {
                dim_color
            }),
        )];
        for col in 0..cols {
            let om = over_grid[row][col];
            let sm = safe_grid[row][col];
            let rm = ref_grid[row][col];
            let combined = om | sm | rm;
            if om != 0 {
                let ch = char::from_u32(0x2800 + combined as u32).unwrap_or('⣿');
                push_cell(&mut spans, ch, Style::default().fg(over_color));
            } else if sm != 0 {
                let ch = char::from_u32(0x2800 + combined as u32).unwrap_or('⣿');
                push_cell(&mut spans, ch, Style::default().fg(safe_color));
            } else if rm != 0 {
                let ch = char::from_u32(0x2800 + rm as u32).unwrap_or('⠄');
                push_cell(&mut spans, ch, Style::default().fg(dim_color));
            } else if row == rows - 1 {
                push_cell(&mut spans, '─', Style::default().fg(dim_color));
            } else {
                push_cell(&mut spans, ' ', Style::default());
            }
        }
        lines.push(Line::from(spans));
    }
    lines
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn layout_braille_runs_preserve_glyphs_and_colors() {
        let samples = VecDeque::from([0.0, 0.0]);
        let lines = render_braille_curve(
            &samples,
            -6.0,
            6.0,
            149,
            74,
            [" +6 ", "  0 ", " -6 "],
            Color::Blue,
            Color::Red,
            Color::Gray,
            false,
            Some(0.0),
        );
        assert_eq!(lines.len(), 74);
        for line in &lines {
            assert_eq!(line.width(), 157);
            assert_eq!(line.spans.len(), 2);
        }
        assert_eq!(lines[0].spans[1].content.as_ref(), " ".repeat(149));
        assert_eq!(lines[37].spans[1].content.as_ref(), "⠉".repeat(149));
        assert_eq!(lines[37].spans[1].style.fg, Some(Color::Blue));
        assert_eq!(lines[73].spans[1].content.as_ref(), "─".repeat(149));
        let hearing = render_hearing_braille_curve(
            &VecDeque::from([95.0, 95.0]),
            45.0,
            95.0,
            75.0,
            149,
            74,
            [" 95dB".into(), " 75dB".into(), " 45dB".into()],
            Color::Green,
            Color::Red,
            Color::Gray,
        );
        for line in &hearing {
            assert_eq!(line.width(), 157);
            assert_eq!(line.spans.len(), 2);
            assert_eq!(line.spans[1].content.as_ref(), "⣿".repeat(149));
        }
        assert_eq!(hearing[0].spans[1].style.fg, Some(Color::Red));
        assert_eq!(hearing[73].spans[1].style.fg, Some(Color::Green));
    }
}
