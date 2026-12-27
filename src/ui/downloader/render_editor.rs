//! Rendering for `[4] Editor` (Waveform Cut/Trim/Loop/Merge Studio) and the
//! shared Export Processed Audio modal overlay.

use ratatui::layout::{Alignment, Constraint, Direction, Layout, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, BorderType, Borders, Clear, Paragraph};

use crate::dsp::editor_dsp::WaveformBucket;
use crate::ui::theme::ThemePalette;
use crate::ui::visuals::canvas::{lerp_rgb, BrailleCanvas};

use super::editor::{ExportSource, TimelineVisualStyle};
use super::state::DownloaderState;
use super::types::safe_truncate;

fn format_timecode(secs: f32) -> String {
    let clamped = secs.max(0.0);
    let mins = (clamped / 60.0).floor() as u64;
    let rem = clamped - (mins as f32 * 60.0);
    format!("{:02}:{:05.2}", mins, rem)
}

fn format_ruler_time(secs: f32, show_tenths: bool) -> String {
    let clamped = secs.max(0.0);
    let mins = (clamped / 60.0).floor() as u64;
    let rem = clamped - (mins as f32 * 60.0);
    if show_tenths {
        format!("{:02}:{:04.1}", mins, rem)
    } else {
        format!("{:02}:{:02}", mins, rem.floor() as u64)
    }
}

fn format_sample_rate(hz: f32) -> String {
    let rounded = hz.round() as u32;
    if rounded % 1000 == 0 {
        format!("{}kHz", rounded / 1000)
    } else {
        format!("{:.1}kHz", rounded as f32 / 1000.0)
    }
}

#[inline]
fn dim_color(color: Color, factor: f32) -> Color {
    let f = factor.clamp(0.0, 1.0);
    match color {
        Color::Rgb(r, g, b) => Color::Rgb(
            (r as f32 * f).round().clamp(0.0, 255.0) as u8,
            (g as f32 * f).round().clamp(0.0, 255.0) as u8,
            (b as f32 * f).round().clamp(0.0, 255.0) as u8,
        ),
        other => other,
    }
}

#[inline]
fn spectral_color(brightness: f32) -> Color {
    let b = brightness.clamp(0.0, 1.0);
    let (r, g, bl) = if b < 0.35 {
        lerp_rgb((255, 62, 118), (255, 190, 58), b / 0.35)
    } else if b < 0.68 {
        lerp_rgb((255, 190, 58), (72, 232, 185), (b - 0.35) / 0.33)
    } else {
        lerp_rgb((72, 232, 185), (72, 196, 255), (b - 0.68) / 0.32)
    };
    Color::Rgb(r, g, bl)
}

#[inline]
fn write_cell(buf: &mut ratatui::buffer::Buffer, x: u16, y: u16, ch: char, style: Style) {
    if let Some(cell) = buf.cell_mut((x, y)) {
        cell.set_char(ch);
        cell.set_style(style.bg(Color::Reset));
    }
}

fn build_ruler_row(width: usize, r0: f32, r1: f32, dur_s: f32, zoom: f32) -> (Vec<char>, usize) {
    let span_secs = ((r1 - r0) * dur_s).max(0.0);
    let show_tenths = span_secs < 30.0;
    let vp_badge = if zoom > 1.01 && width >= 50 {
        let slots = 7usize;
        let start_s = (r0 * slots as f32).floor() as usize;
        let end_s = ((r1 * slots as f32).ceil() as usize)
            .max(start_s + 1)
            .min(slots);
        let mut bar = String::with_capacity(slots + 3);
        bar.push('[');
        for i in 0..slots {
            bar.push(if i >= start_s && i < end_s {
                '▓'
            } else {
                '━'
            });
        }
        bar.push(']');
        bar
    } else {
        String::new()
    };

    let vp_len = vp_badge.chars().count();
    let label_area = width.saturating_sub(if vp_len > 0 { vp_len + 1 } else { 0 });
    let mut row = vec![' '; width];

    let num_ticks = if width >= 110 {
        7
    } else if width >= 76 {
        5
    } else if width >= 48 {
        4
    } else if width >= 24 {
        3
    } else {
        2
    };

    // Place every timestamp tick at its EXACT waveform column (`0..width-1`)
    // even when zoomed, skipping only cells occupied by the right-side viewport badge.
    if width >= 6 {
        for i in 0..num_ticks {
            let t = i as f32 / (num_ticks - 1).max(1) as f32;
            let col = (t * width.saturating_sub(1) as f32).round() as usize;
            if col >= label_area {
                continue;
            }
            let lbl = format_ruler_time((r0 + t * (r1 - r0)) * dur_s, show_tenths);
            let chars: Vec<char> = lbl.chars().collect();
            let start = if i == 0 {
                0
            } else if i + 1 == num_ticks {
                label_area.saturating_sub(chars.len())
            } else {
                col.saturating_sub(chars.len() / 2)
                    .min(label_area.saturating_sub(chars.len()))
            };
            if start + chars.len() <= label_area {
                let free = (start..start + chars.len()).all(|c| row[c] == ' ');
                if free {
                    for (j, ch) in chars.into_iter().enumerate() {
                        row[start + j] = ch;
                    }
                }
            }
            if row[col] == ' ' {
                row[col] = '╷';
            }
        }
    }

    if vp_len > 0 && vp_len <= width {
        let start = width - vp_len;
        for (i, ch) in vp_badge.chars().enumerate() {
            row[start + i] = ch;
        }
    }

    (row, label_area)
}

#[derive(Clone, Copy)]
struct OverlayParams {
    play_col: Option<usize>,
    sel_cols: Option<(isize, isize)>,
    marker_a: Option<usize>,
    marker_b: Option<usize>,
}

fn render_waveform_canvas(
    buf: &mut ratatui::buffer::Buffer,
    draw_area: Rect,
    wf_rows: usize,
    style: TimelineVisualStyle,
    buckets: &[WaveformBucket],
    ov: OverlayParams,
    theme: &ThemePalette,
) {
    let width = draw_area.width as usize;
    if width == 0 || wf_rows == 0 || buckets.is_empty() {
        return;
    }

    let up_blocks = ['▁', '▂', '▃', '▄', '▅', '▆', '▇', '█'];
    let play_col = ov.play_col;

    match style {
        TimelineVisualStyle::MirrorStudio => {
            let mid_f = wf_rows as f32 * 0.5;
            let mid_row = wf_rows / 2;
            for c in 0..width {
                let b = buckets[c.min(buckets.len() - 1)];
                let peak = b.peak_l.max(b.peak_r);
                let rms = b.rms_l.max(b.rms_r);
                let played = play_col.map(|pc| c <= pc).unwrap_or(false);
                let in_sel = ov
                    .sel_cols
                    .map(|(a, b_end)| (c as isize) >= a && (c as isize) < b_end)
                    .unwrap_or(false);
                let peak_col = if in_sel {
                    theme.accent
                } else if played {
                    theme.primary
                } else {
                    dim_color(theme.primary, 0.55)
                };
                let rms_col = if in_sel {
                    theme.warning
                } else if played {
                    theme.secondary
                } else {
                    dim_color(theme.secondary, 0.6)
                };

                let half_h = mid_f.max(0.5);
                let peak_h = (peak * half_h).clamp(0.0, half_h);
                let rms_h = (rms * half_h).clamp(0.0, peak_h);

                for r in 0..wf_rows {
                    let x = draw_area.x + c as u16;
                    let y = draw_area.y + r as u16;
                    let dist = (r as f32 + 0.5) - mid_f;
                    let abs_dist = dist.abs();

                    let (ch, fg, bold) = if dist < 0.0 {
                        // Upper half grows upward from center axis
                        let cell_bot = (mid_f - (r as f32 + 1.0)).max(0.0);
                        let cell_top = (mid_f - r as f32).max(0.0);
                        let span = (cell_top - cell_bot).max(1e-4);
                        if peak_h >= cell_top {
                            let col = if rms_h >= cell_top - 0.15 {
                                rms_col
                            } else {
                                peak_col
                            };
                            ('█', col, in_sel)
                        } else if peak_h > cell_bot {
                            let frac = ((peak_h - cell_bot) / span).clamp(0.0, 1.0);
                            (up_blocks[(frac * 7.0).round() as usize], peak_col, in_sel)
                        } else if r == mid_row && wf_rows % 2 == 1 {
                            ('─', dim_color(theme.border, 0.7), false)
                        } else {
                            (' ', theme.text_dim, false)
                        }
                    } else {
                        // Lower half grows downward from center axis
                        let cell_top = (r as f32 - mid_f).max(0.0);
                        let cell_bot = ((r as f32 + 1.0) - mid_f).max(0.0);
                        if peak_h >= cell_bot {
                            let col = if rms_h >= cell_bot - 0.15 {
                                rms_col
                            } else {
                                peak_col
                            };
                            ('█', col, in_sel)
                        } else if peak_h > cell_top {
                            let frac = (peak_h - cell_top) / (cell_bot - cell_top).max(1e-4);
                            let ch = if frac >= 0.7 { '█' } else { '▀' };
                            (ch, peak_col, in_sel)
                        } else if r == mid_row && abs_dist < 0.6 {
                            ('─', dim_color(theme.border, 0.7), false)
                        } else {
                            (' ', theme.text_dim, false)
                        }
                    };

                    if ch != ' ' {
                        let st = if bold {
                            Style::default().fg(fg).add_modifier(Modifier::BOLD)
                        } else {
                            Style::default().fg(fg)
                        };
                        write_cell(buf, x, y, ch, st);
                    }
                }
            }
        }
        TimelineVisualStyle::StereoSplit => {
            let has_div = wf_rows >= 3;
            let top_rows = if has_div { wf_rows / 2 } else { wf_rows.max(1) };
            let div_row = if has_div { Some(top_rows) } else { None };
            let bot_start = if has_div { top_rows + 1 } else { wf_rows };
            let bot_rows = wf_rows.saturating_sub(bot_start);

            for c in 0..width {
                let b = buckets[c.min(buckets.len() - 1)];
                let played = play_col.map(|pc| c <= pc).unwrap_or(false);
                let in_sel = ov
                    .sel_cols
                    .map(|(a, b_end)| (c as isize) >= a && (c as isize) < b_end)
                    .unwrap_or(false);

                let l_peak_col = if in_sel {
                    theme.accent
                } else if played {
                    theme.secondary
                } else {
                    dim_color(theme.secondary, 0.55)
                };
                let l_rms_col = if in_sel {
                    theme.warning
                } else if played {
                    Color::Rgb(110, 245, 255)
                } else {
                    dim_color(theme.secondary, 0.72)
                };
                let r_peak_col = if in_sel {
                    theme.accent
                } else if played {
                    theme.primary
                } else {
                    dim_color(theme.primary, 0.55)
                };
                let r_rms_col = if in_sel {
                    theme.warning
                } else if played {
                    Color::Rgb(255, 130, 210)
                } else {
                    dim_color(theme.primary, 0.72)
                };

                // Left channel (top) grows upward
                for i in 0..top_rows {
                    let y = draw_area.y + (top_rows - 1 - i) as u16;
                    let x = draw_area.x + c as u16;
                    let lo = i as f32 / top_rows.max(1) as f32;
                    let hi = (i + 1) as f32 / top_rows.max(1) as f32;
                    let (ch, col) = if b.peak_l >= hi {
                        (
                            '█',
                            if b.rms_l >= hi - 0.05 {
                                l_rms_col
                            } else {
                                l_peak_col
                            },
                        )
                    } else if b.peak_l > lo {
                        let frac = ((b.peak_l - lo) / (hi - lo)).clamp(0.0, 1.0);
                        (up_blocks[(frac * 7.0).round() as usize], l_peak_col)
                    } else if i == 0 {
                        ('▁', dim_color(l_peak_col, 0.45))
                    } else {
                        (' ', theme.text_dim)
                    };
                    if ch != ' ' {
                        write_cell(buf, x, y, ch, Style::default().fg(col));
                    }
                }

                // Divider
                if let Some(dr) = div_row {
                    write_cell(
                        buf,
                        draw_area.x + c as u16,
                        draw_area.y + dr as u16,
                        '┄',
                        Style::default().fg(dim_color(theme.border, 0.65)),
                    );
                }

                // Right channel (bottom) grows downward
                for i in 0..bot_rows {
                    let y = draw_area.y + (bot_start + i) as u16;
                    let x = draw_area.x + c as u16;
                    let lo = i as f32 / bot_rows.max(1) as f32;
                    let hi = (i + 1) as f32 / bot_rows.max(1) as f32;
                    let (ch, col) = if b.peak_r >= hi {
                        (
                            '█',
                            if b.rms_r >= hi - 0.05 {
                                r_rms_col
                            } else {
                                r_peak_col
                            },
                        )
                    } else if b.peak_r > lo {
                        let frac = ((b.peak_r - lo) / (hi - lo)).clamp(0.0, 1.0);
                        (if frac >= 0.7 { '█' } else { '▀' }, r_peak_col)
                    } else if i == 0 {
                        ('▀', dim_color(r_peak_col, 0.35))
                    } else {
                        (' ', theme.text_dim)
                    };
                    if ch != ' ' {
                        write_cell(buf, x, y, ch, Style::default().fg(col));
                    }
                }
            }
        }
        TimelineVisualStyle::SilkBraille => {
            let mut canvas = BrailleCanvas::new(width, wf_rows);
            let pw = canvas.pixel_width();
            let ph = canvas.pixel_height().max(1);
            let mid_py = (ph as f32 - 1.0) * 0.5;
            let max_amp = mid_py.max(1.0);

            for px in 0..pw {
                let b_idx = ((px as f32 / pw.max(1) as f32) * buckets.len() as f32)
                    .floor()
                    .clamp(0.0, (buckets.len() - 1) as f32) as usize;
                let c = px / 2;
                let b = buckets[b_idx];
                let peak = b.peak_l.max(b.peak_r);
                let rms = b.rms_l.max(b.rms_r);
                let played = play_col.map(|pc| c <= pc).unwrap_or(false);
                let in_sel = ov
                    .sel_cols
                    .map(|(a, b_end)| (c as isize) >= a && (c as isize) < b_end)
                    .unwrap_or(false);
                let outer_col = if in_sel {
                    theme.accent
                } else if played {
                    Color::Rgb(110, 232, 255)
                } else {
                    dim_color(theme.secondary, 0.58)
                };
                let inner_col = if in_sel {
                    theme.warning
                } else if played {
                    Color::Rgb(255, 118, 200)
                } else {
                    dim_color(theme.primary, 0.65)
                };

                let p_off = (peak * max_amp).round() as isize;
                let r_off = (rms * max_amp).round() as isize;
                let cy = mid_py.round() as isize;
                for dy in -p_off..=p_off {
                    let prio = if dy.abs() <= r_off { 2 } else { 1 };
                    let col = if dy.abs() <= r_off {
                        inner_col
                    } else {
                        outer_col
                    };
                    canvas.set_prio(px as isize, cy + dy, col, prio);
                }
                if p_off == 0 {
                    canvas.set_prio(px as isize, cy, dim_color(theme.border, 0.6), 1);
                }
            }

            for ry in 0..wf_rows {
                for cx in 0..width {
                    if let Some((ch, col)) = canvas.cell_char(cx, ry) {
                        write_cell(
                            buf,
                            draw_area.x + cx as u16,
                            draw_area.y + ry as u16,
                            ch,
                            Style::default().fg(col),
                        );
                    }
                }
            }
        }
        TimelineVisualStyle::DjSpectral => {
            let mid_f = wf_rows as f32 * 0.5;
            for c in 0..width {
                let b = buckets[c.min(buckets.len() - 1)];
                let peak = b.peak_l.max(b.peak_r);
                let rms = b.rms_l.max(b.rms_r);
                let played = play_col.map(|pc| c <= pc).unwrap_or(false);
                let in_sel = ov
                    .sel_cols
                    .map(|(a, b_end)| (c as isize) >= a && (c as isize) < b_end)
                    .unwrap_or(false);
                let base_col = spectral_color(b.brightness);
                let peak_col = if in_sel {
                    theme.accent
                } else if played {
                    base_col
                } else {
                    dim_color(base_col, 0.56)
                };
                let rms_col = if in_sel {
                    theme.warning
                } else if played {
                    Color::Rgb(255, 245, 220)
                } else {
                    dim_color(base_col, 0.85)
                };

                let half_h = mid_f.max(0.5);
                let peak_h = (peak * half_h).clamp(0.0, half_h);
                let rms_h = (rms * half_h).clamp(0.0, peak_h);

                for r in 0..wf_rows {
                    let x = draw_area.x + c as u16;
                    let y = draw_area.y + r as u16;
                    let dist = (r as f32 + 0.5) - mid_f;
                    let (ch, col) = if dist < 0.0 {
                        let cell_bot = (mid_f - (r as f32 + 1.0)).max(0.0);
                        let cell_top = (mid_f - r as f32).max(0.0);
                        if peak_h >= cell_top {
                            (
                                '█',
                                if rms_h >= cell_top - 0.12 {
                                    rms_col
                                } else {
                                    peak_col
                                },
                            )
                        } else if peak_h > cell_bot {
                            let frac = ((peak_h - cell_bot) / (cell_top - cell_bot).max(1e-4))
                                .clamp(0.0, 1.0);
                            (up_blocks[(frac * 7.0).round() as usize], peak_col)
                        } else {
                            (' ', theme.text_dim)
                        }
                    } else {
                        let cell_top = (r as f32 - mid_f).max(0.0);
                        let cell_bot = ((r as f32 + 1.0) - mid_f).max(0.0);
                        if peak_h >= cell_bot {
                            (
                                '█',
                                if rms_h >= cell_bot - 0.12 {
                                    rms_col
                                } else {
                                    peak_col
                                },
                            )
                        } else if peak_h > cell_top {
                            let frac = (peak_h - cell_top) / (cell_bot - cell_top).max(1e-4);
                            (if frac >= 0.7 { '█' } else { '▀' }, peak_col)
                        } else {
                            (' ', theme.text_dim)
                        }
                    };
                    if ch != ' ' {
                        write_cell(buf, x, y, ch, Style::default().fg(col));
                    }
                }
            }
        }
        TimelineVisualStyle::SoundCloudBars => {
            let (bar_w, stride) = if width >= 42 {
                (2usize, 3usize)
            } else if width >= 20 {
                (1usize, 2usize)
            } else {
                (1usize, 1usize)
            };
            let refl_rows = if wf_rows >= 4 {
                (wf_rows / 4).max(1)
            } else {
                0
            };
            let main_rows = wf_rows.saturating_sub(refl_rows).max(1);

            for c in (0..width).step_by(stride) {
                let end_c = (c + bar_w).min(width);
                let mut peak = 0.0f32;
                let mut rms = 0.0f32;
                let mut count = 0usize;
                for sc in c..end_c {
                    let b = buckets[sc.min(buckets.len() - 1)];
                    peak = peak.max(b.peak_l.max(b.peak_r));
                    rms += b.rms_l.max(b.rms_r);
                    count += 1;
                }
                let avg_rms = rms / count.max(1) as f32;
                let played = play_col.map(|pc| c <= pc).unwrap_or(false);
                let in_sel = ov
                    .sel_cols
                    .map(|(a, b_end)| (c as isize) >= a && (c as isize) < b_end)
                    .unwrap_or(false);
                let main_col = if in_sel {
                    theme.accent
                } else if played {
                    Color::Rgb(255, 118, 48)
                } else {
                    dim_color(Color::Rgb(165, 175, 195), 0.72)
                };
                let rms_col = if in_sel {
                    theme.warning
                } else if played {
                    Color::Rgb(255, 178, 92)
                } else {
                    dim_color(Color::Rgb(200, 208, 224), 0.85)
                };
                let refl_col = dim_color(main_col, 0.42);

                let bar_h = peak * main_rows as f32;
                let rms_h = avg_rms * main_rows as f32;
                for i in 0..main_rows {
                    let y = draw_area.y + (main_rows - 1 - i) as u16;
                    let lo = i as f32;
                    let hi = (i + 1) as f32;
                    let (ch, col) = if bar_h >= hi {
                        (
                            '█',
                            if rms_h >= hi - 0.15 {
                                rms_col
                            } else {
                                main_col
                            },
                        )
                    } else if bar_h > lo {
                        (
                            up_blocks[((bar_h - lo) * 7.0).round().clamp(0.0, 7.0) as usize],
                            main_col,
                        )
                    } else if i == 0 {
                        ('▁', main_col)
                    } else {
                        (' ', main_col)
                    };
                    if ch != ' ' {
                        for bc in c..end_c {
                            write_cell(
                                buf,
                                draw_area.x + bc as u16,
                                y,
                                ch,
                                Style::default().fg(col),
                            );
                        }
                    }
                }

                // Subtle reflection underneath
                if refl_rows > 0 {
                    let refl_h = (peak * refl_rows as f32).max(0.15);
                    for i in 0..refl_rows {
                        let y = draw_area.y + (main_rows + i) as u16;
                        let lo = i as f32;
                        let hi = (i + 1) as f32;
                        let ch = if refl_h >= hi {
                            '█'
                        } else if refl_h > lo {
                            '▀'
                        } else {
                            ' '
                        };
                        if ch != ' ' {
                            for bc in c..end_c {
                                write_cell(
                                    buf,
                                    draw_area.x + bc as u16,
                                    y,
                                    ch,
                                    Style::default().fg(refl_col),
                                );
                            }
                        }
                    }
                }
            }
        }
        TimelineVisualStyle::ClassicScope => {
            let mut canvas = BrailleCanvas::new(width, wf_rows);
            let pw = canvas.pixel_width();
            let ph = canvas.pixel_height().max(1);
            let mid_py = (ph as f32 - 1.0) * 0.5;
            let max_amp = (mid_py * 0.92).max(1.0);

            // Subtle phosphor center graticule & quarter ticks
            let cy_line = mid_py.round() as isize;
            for px in (0..pw).step_by(6) {
                canvas.set_prio(px as isize, cy_line, dim_color(theme.border, 0.45), 1);
            }
            for q in 1..4 {
                let qx = (pw * q / 4) as isize;
                for py in (0..ph).step_by(4) {
                    canvas.set_prio(qx, py as isize, dim_color(theme.border, 0.35), 1);
                }
            }

            let mut prev_pt: Option<(f32, f32)> = None;
            for px in 0..pw {
                let b_idx = ((px as f32 / pw.max(1) as f32) * buckets.len() as f32)
                    .floor()
                    .clamp(0.0, (buckets.len() - 1) as f32) as usize;
                let c = px / 2;
                let b = buckets[b_idx];
                let env = b.peak_l.max(b.peak_r);
                let body = b.rms_l.max(b.rms_r);
                let wave_sign = if px % 2 == 0 { 1.0 } else { -1.0 };
                let amp = (env * 0.7 + body * 0.3) * wave_sign;
                let py = (mid_py - amp * max_amp).clamp(0.0, (ph - 1) as f32);

                let played = play_col.map(|pc| c <= pc).unwrap_or(false);
                let in_sel = ov
                    .sel_cols
                    .map(|(a, b_end)| (c as isize) >= a && (c as isize) < b_end)
                    .unwrap_or(false);
                let col = if in_sel {
                    theme.accent
                } else if played {
                    Color::Rgb(88, 255, 160)
                } else {
                    dim_color(Color::Rgb(88, 220, 145), 0.55)
                };

                if let Some((x0, y0)) = prev_pt {
                    canvas.draw_line_prio(x0, y0, px as f32, py, col, 3);
                } else {
                    canvas.set_prio(px as isize, py.round() as isize, col, 3);
                }
                prev_pt = Some((px as f32, py));
            }

            for ry in 0..wf_rows {
                for cx in 0..width {
                    if let Some((ch, col)) = canvas.cell_char(cx, ry) {
                        write_cell(
                            buf,
                            draw_area.x + cx as u16,
                            draw_area.y + ry as u16,
                            ch,
                            Style::default().fg(col),
                        );
                    }
                }
            }
        }
    }

    // Selection vertical gate lines [A] / [B]
    let gate_style = Style::default()
        .fg(theme.accent)
        .add_modifier(Modifier::BOLD);
    if let Some(a_col) = ov.marker_a {
        if a_col < width {
            for r in 0..wf_rows {
                write_cell(
                    buf,
                    draw_area.x + a_col as u16,
                    draw_area.y + r as u16,
                    '┃',
                    gate_style,
                );
            }
        }
    }
    if let Some(b_col) = ov.marker_b {
        if b_col < width {
            for r in 0..wf_rows {
                write_cell(
                    buf,
                    draw_area.x + b_col as u16,
                    draw_area.y + r as u16,
                    '┃',
                    gate_style,
                );
            }
        }
    }

    // Full-height playhead column
    if let Some(pc) = ov.play_col {
        if pc < width {
            let ph_style = Style::default()
                .fg(theme.warning)
                .add_modifier(Modifier::BOLD);
            for r in 0..wf_rows {
                write_cell(
                    buf,
                    draw_area.x + pc as u16,
                    draw_area.y + r as u16,
                    '│',
                    ph_style,
                );
            }
        }
    }
}

impl DownloaderState {
    pub(super) fn render_editor_tab(
        &mut self,
        f: &mut ratatui::Frame,
        area: Rect,
        theme: &ThemePalette,
    ) {
        let chunks = Layout::default()
            .direction(Direction::Vertical)
            .constraints([
                Constraint::Length(3), // Header / markers / undo-redo
                Constraint::Min(8),    // Full-height Waveform timeline
                Constraint::Length(8), // Operations + Merge queue
            ])
            .split(area);

        // 1. Header Bar
        let mod_badge = if self.editor.is_modified {
            " (Modified*)"
        } else {
            ""
        };
        let header_title = format!(
            " AUDIO EDITOR: {}{} · {} Stereo · Edits: {} ",
            safe_truncate(&self.editor.track_title, 34),
            mod_badge,
            format_sample_rate(self.editor.sample_rate),
            self.editor.edit_count
        );
        let h_block = Block::default()
            .title(Span::styled(
                header_title,
                Style::default()
                    .fg(theme.secondary)
                    .add_modifier(Modifier::BOLD),
            ))
            .borders(Borders::ALL)
            .border_type(BorderType::Rounded)
            .border_style(Style::default().fg(theme.primary));
        let h_inner = h_block.inner(chunks[0]);
        f.render_widget(h_block, chunks[0]);

        let (cur_s, total_s) = self.player.position();
        let (cur_frame, player_total_frames) = self.player.position_frame();
        let dur_s = self.editor.duration_secs();
        let shown_total = if dur_s > 0.0 { dur_s } else { total_s };
        let play_state = if self.player.is_playing() {
            "[▶ PLAYING]"
        } else {
            "[❚❚ PAUSED]"
        };
        let play_color = if self.player.is_playing() {
            theme.success
        } else {
            theme.warning
        };
        let in_str = self
            .editor
            .in_point
            .map(|fr| format_timecode(self.editor.frame_to_secs(fr)))
            .unwrap_or_else(|| "--:--.--".to_string());
        let out_str = self
            .editor
            .out_point
            .map(|fr| format_timecode(self.editor.frame_to_secs(fr)))
            .unwrap_or_else(|| "--:--.--".to_string());
        let sel_str = self
            .editor
            .selected_range()
            .map(|(s, e)| format_timecode(self.editor.frame_to_secs(e - s)))
            .unwrap_or_else(|| "Full".to_string());
        let loop_str = if self.editor.loop_preview {
            "ON"
        } else {
            "OFF"
        };

        let undo_lbl = format!("[Undo:{}]", self.editor.undo_stack.len());
        let redo_lbl = format!("[Redo:{}]", self.editor.redo_stack.len());
        let h_line = Line::from(vec![
            Span::styled(
                format!(" {} ", play_state),
                Style::default().fg(play_color).add_modifier(Modifier::BOLD),
            ),
            Span::styled(
                format!(
                    " {} / {}  ",
                    format_timecode(cur_s),
                    format_timecode(shown_total)
                ),
                Style::default()
                    .fg(theme.accent)
                    .add_modifier(Modifier::BOLD),
            ),
            Span::styled("│ A:", Style::default().fg(theme.text_dim)),
            Span::styled(format!("{} ", in_str), Style::default().fg(theme.primary)),
            Span::styled("B:", Style::default().fg(theme.text_dim)),
            Span::styled(format!("{} ", out_str), Style::default().fg(theme.primary)),
            Span::styled("Sel:", Style::default().fg(theme.text_dim)),
            Span::styled(format!("{} ", sel_str), Style::default().fg(theme.text)),
            Span::styled("Loop:", Style::default().fg(theme.text_dim)),
            Span::styled(
                format!("[{}]  ", loop_str),
                Style::default()
                    .fg(if self.editor.loop_preview {
                        theme.success
                    } else {
                        theme.text_dim
                    })
                    .add_modifier(Modifier::BOLD),
            ),
            Span::styled(
                format!("{} ", undo_lbl),
                Style::default().fg(if self.editor.undo_stack.is_empty() {
                    theme.text_dim
                } else {
                    theme.secondary
                }),
            ),
            Span::styled(
                redo_lbl.clone(),
                Style::default().fg(if self.editor.redo_stack.is_empty() {
                    theme.text_dim
                } else {
                    theme.secondary
                }),
            ),
        ]);
        f.render_widget(Paragraph::new(h_line), h_inner);

        // Undo/Redo exact hitboxes matching cumulative span widths
        let prefix_chars = format!(" {} ", play_state).chars().count()
            + format!(
                " {} / {}  ",
                format_timecode(cur_s),
                format_timecode(shown_total)
            )
            .chars()
            .count()
            + "│ A:".chars().count()
            + format!("{} ", in_str).chars().count()
            + "B:".chars().count()
            + format!("{} ", out_str).chars().count()
            + "Sel:".chars().count()
            + format!("{} ", sel_str).chars().count()
            + "Loop:".chars().count()
            + format!("[{}]  ", loop_str).chars().count();
        let undo_w = undo_lbl.chars().count() as u16;
        let redo_w = redo_lbl.chars().count() as u16;
        let undo_x = h_inner.x.saturating_add(prefix_chars as u16);
        let redo_x = undo_x.saturating_add(undo_w + 1);
        self.hitboxes.editor_btn_undo = Rect::new(undo_x, h_inner.y, undo_w, 1);
        self.hitboxes.editor_btn_redo = Rect::new(redo_x, h_inner.y, redo_w, 1);

        // 2. Full-Height Multi-Style Waveform Timeline
        let style = self.editor.timeline_style;
        let style_pill = format!(" [ Style: {} (V) ] ", style.short_label());
        let pill_w = style_pill.chars().count() as u16;
        let wf_title = if chunks[1].width >= 76 {
            format!(
                " WAVEFORM TIMELINE · Zoom: {:.1}x · [+/-] Zoom · [</>] Pan ",
                self.editor.zoom
            )
        } else {
            format!(" WAVEFORM ({:.1}x) ", self.editor.zoom)
        };
        let wf_block = Block::default()
            .title(Span::styled(
                wf_title,
                Style::default()
                    .fg(theme.secondary)
                    .add_modifier(Modifier::BOLD),
            ))
            .borders(Borders::ALL)
            .border_type(BorderType::Rounded)
            .border_style(Style::default().fg(theme.border));
        let wf_inner = wf_block.inner(chunks[1]);
        f.render_widget(wf_block, chunks[1]);

        // Render clickable Style Switcher pill on the right edge of the top border
        if chunks[1].width > pill_w + 6 {
            let pill_x = chunks[1].x + chunks[1].width.saturating_sub(pill_w + 2);
            let pill_rect = Rect::new(pill_x, chunks[1].y, pill_w, 1);
            let pill_span = Span::styled(
                style_pill,
                Style::default()
                    .fg(theme.accent)
                    .add_modifier(Modifier::BOLD),
            );
            f.render_widget(Paragraph::new(Line::from(pill_span)), pill_rect);
            self.hitboxes.editor_style_btn = pill_rect;
        } else {
            self.hitboxes.editor_style_btn = Rect::default();
        }

        let gutter_w: u16 = if wf_inner.width >= 24 { 4 } else { 0 };
        let draw_x = wf_inner.x.saturating_add(gutter_w);
        let draw_w = wf_inner.width.saturating_sub(gutter_w);
        let draw_area = Rect::new(draw_x, wf_inner.y, draw_w, wf_inner.height);
        self.hitboxes.editor_waveform_area = draw_area;

        if wf_inner.width == 0 || wf_inner.height == 0 {
            // Skip waveform rendering when box is collapsed; still render controls below.
        } else if !self.editor.has_buffer() {
            let empty = vec![
                Line::from(""),
                Line::from(Span::styled(
                    "   No audio track loaded into the Editor yet.",
                    Style::default().fg(theme.text).add_modifier(Modifier::BOLD),
                )),
                Line::from(vec![
                    Span::styled("   Go to ", Style::default().fg(theme.text_dim)),
                    Span::styled(
                        "[2] Library",
                        Style::default()
                            .fg(theme.accent)
                            .add_modifier(Modifier::BOLD),
                    ),
                    Span::styled(
                        ", select a song, and press ",
                        Style::default().fg(theme.text_dim),
                    ),
                    Span::styled(
                        "[C]",
                        Style::default()
                            .fg(theme.secondary)
                            .add_modifier(Modifier::BOLD),
                    ),
                    Span::styled(
                        " (or right-click → Send to Audio Editor).",
                        Style::default().fg(theme.text_dim),
                    ),
                ]),
            ];
            f.render_widget(Paragraph::new(empty), wf_inner);
        } else {
            let width = draw_w as usize;
            let total_frames = self.editor.samples.len().max(1);
            let play_ratio = if player_total_frames > 0 && player_total_frames == total_frames {
                (cur_frame as f64 / player_total_frames as f64).clamp(0.0, 1.0) as f32
            } else if total_s > 0.0 {
                (cur_s / total_s).clamp(0.0, 1.0)
            } else if dur_s > 0.0 {
                (cur_s / dur_s).clamp(0.0, 1.0)
            } else {
                0.0
            };

            // Auto-pan zoomed viewport during playback so the playhead stays in sight.
            if self.player.is_playing() && self.editor.zoom > 1.01 {
                let (vr0, vr1) = self.editor.visible_ratio_range();
                let span = (vr1 - vr0).max(1e-6);
                if play_ratio < vr0 || play_ratio > vr1 - span * 0.06 {
                    let max_start = (1.0 - span).max(0.0);
                    self.editor.view_start = (play_ratio - span * 0.25).clamp(0.0, max_start);
                }
            }

            let (r0, r1) = self.editor.visible_ratio_range();
            let span_ratio = (r1 - r0).max(1e-6);

            let play_col = if play_ratio >= r0 && play_ratio <= r1 {
                Some(
                    (((play_ratio - r0) / span_ratio) * width.saturating_sub(1) as f32)
                        .round()
                        .clamp(0.0, width.saturating_sub(1) as f32) as usize,
                )
            } else {
                None
            };

            let col_for_frame = |fr: usize| -> Option<usize> {
                let ratio = fr as f32 / total_frames as f32;
                if ratio >= r0 && ratio <= r1 {
                    Some(
                        (((ratio - r0) / span_ratio) * width.saturating_sub(1) as f32)
                            .round()
                            .clamp(0.0, width.saturating_sub(1) as f32)
                            as usize,
                    )
                } else {
                    None
                }
            };

            let marker_a = self.editor.in_point.and_then(col_for_frame);
            let marker_b = self.editor.out_point.and_then(col_for_frame);
            let sel_cols = if self.editor.has_explicit_selection() {
                self.editor.selected_range().map(|(s, e)| {
                    let sr0 = s as f32 / total_frames as f32;
                    let er0 = e as f32 / total_frames as f32;
                    let c0 = (((sr0 - r0) / span_ratio) * width.saturating_sub(1) as f32).floor()
                        as isize;
                    let c1 = (((er0 - r0) / span_ratio) * width.saturating_sub(1) as f32).ceil()
                        as isize
                        + 1;
                    (c0, c1)
                })
            } else {
                None
            };

            let wf_rows = wf_inner.height.saturating_sub(3).max(1) as usize;
            let buckets = self.editor.waveform_buckets(width).to_vec();

            let (ruler_chars, label_area) = build_ruler_row(width, r0, r1, dur_s, self.editor.zoom);
            let buf = f.buffer_mut();

            // Row 0: Ruler + viewport badge + playhead ▼
            for (c, ch) in ruler_chars.into_iter().enumerate() {
                let is_vp = c >= label_area;
                let st = if is_vp {
                    Style::default().fg(theme.secondary)
                } else {
                    Style::default().fg(theme.text_dim)
                };
                if ch != ' ' {
                    write_cell(buf, draw_x + c as u16, wf_inner.y, ch, st);
                }
            }
            if let Some(pc) = play_col {
                if pc < width {
                    write_cell(
                        buf,
                        draw_x + pc as u16,
                        wf_inner.y,
                        '▼',
                        Style::default()
                            .fg(theme.warning)
                            .add_modifier(Modifier::BOLD),
                    );
                }
            }

            // Left dB / Channel gutter
            let wf_y0 = wf_inner.y.saturating_add(1);
            if gutter_w == 4 {
                let div_row = if style == TimelineVisualStyle::StereoSplit && wf_rows >= 3 {
                    Some(wf_rows / 2)
                } else {
                    None
                };
                let mid_row = wf_rows / 2;
                let top_ch_row = div_row.map(|d| d / 2).unwrap_or(0);
                let bot_ch_row = div_row
                    .map(|d| d + 1 + (wf_rows.saturating_sub(d + 1)) / 2)
                    .unwrap_or(wf_rows.saturating_sub(1));

                for r in 0..wf_rows {
                    let lbl: &str = match style {
                        TimelineVisualStyle::StereoSplit => {
                            if r == top_ch_row {
                                " L "
                            } else if r == bot_ch_row {
                                " R "
                            } else if Some(r) == div_row {
                                "───"
                            } else {
                                "   "
                            }
                        }
                        TimelineVisualStyle::SoundCloudBars => {
                            if r == 0 {
                                "+0 "
                            } else if r == wf_rows.saturating_sub(1) {
                                " . "
                            } else {
                                "   "
                            }
                        }
                        _ => {
                            if r == 0 {
                                "+0 "
                            } else if r == mid_row {
                                " 0 "
                            } else if r == wf_rows.saturating_sub(1) {
                                "-0 "
                            } else {
                                "   "
                            }
                        }
                    };
                    for (ci, ch) in lbl.chars().enumerate() {
                        if ch != ' ' {
                            write_cell(
                                buf,
                                wf_inner.x + ci as u16,
                                wf_y0 + r as u16,
                                ch,
                                Style::default().fg(theme.text_dim),
                            );
                        }
                    }
                    write_cell(
                        buf,
                        wf_inner.x + 3,
                        wf_y0 + r as u16,
                        '│',
                        Style::default().fg(dim_color(theme.border, 0.7)),
                    );
                }
            }

            // Full-height Waveform Canvas
            let wave_area = Rect::new(draw_x, wf_y0, draw_w, wf_rows as u16);
            render_waveform_canvas(
                buf,
                wave_area,
                wf_rows,
                style,
                &buckets,
                OverlayParams {
                    play_col,
                    sel_cols,
                    marker_a,
                    marker_b,
                },
                theme,
            );

            // Selection marker ribbon below waveform
            let ribbon_y = wf_y0.saturating_add(wf_rows as u16);
            if ribbon_y < wf_inner.y + wf_inner.height {
                let mut marker_chars = vec![' '; width];
                if let Some((a, b)) = sel_cols {
                    let start = a.clamp(0, width.saturating_sub(1) as isize) as usize;
                    let end = b.clamp(0, width as isize) as usize;
                    for c in start..end.min(width) {
                        marker_chars[c] = '═';
                    }
                }
                if let Some(a_col) = marker_a {
                    if a_col < width {
                        marker_chars[a_col] = 'A';
                    }
                }
                if let Some(b_col) = marker_b {
                    if b_col < width {
                        marker_chars[b_col] = 'B';
                    }
                }
                for (c, ch) in marker_chars.into_iter().enumerate() {
                    if ch != ' ' {
                        let st = if ch == 'A' || ch == 'B' {
                            Style::default()
                                .fg(theme.accent)
                                .add_modifier(Modifier::BOLD)
                        } else {
                            Style::default().fg(theme.accent)
                        };
                        write_cell(buf, draw_x + c as u16, ribbon_y, ch, st);
                    }
                }
            }

            // Hint bar at bottom of waveform box
            let hint_y = ribbon_y.saturating_add(1);
            if hint_y < wf_inner.y + wf_inner.height {
                let hint = if self.editor.has_explicit_selection() {
                    format!(
                        " SELECTED [A..B]: {} — [T] Trim  [D] Cut Out  [L] Loop  [O] Bake {}x  ·  [V] Style: {} ({}/{})",
                        sel_str,
                        self.editor.loop_repeat_count,
                        style.label(),
                        style.index() + 1,
                        TimelineVisualStyle::count()
                    )
                } else {
                    format!(
                        " [A] In  [B] Out  [Space] Play/Pause  [←/→] Seek ±5s  ·  [V/Shift+V] Style: {} ({}/{})",
                        style.label(),
                        style.index() + 1,
                        TimelineVisualStyle::count()
                    )
                };
                f.render_widget(
                    Paragraph::new(Line::from(Span::styled(
                        safe_truncate(&hint, wf_inner.width as usize),
                        Style::default().fg(theme.text_dim),
                    ))),
                    Rect::new(wf_inner.x, hint_y, wf_inner.width, 1),
                );
            }
        }

        // 3. Bottom Dual Panel: Edit Operations | Merge Sequence
        let bottom = Layout::default()
            .direction(Direction::Horizontal)
            .constraints([Constraint::Percentage(46), Constraint::Percentage(54)])
            .split(chunks[2]);

        let ops_block = Block::default()
            .title(Span::styled(
                " Edit Operations ",
                Style::default()
                    .fg(theme.primary)
                    .add_modifier(Modifier::BOLD),
            ))
            .borders(Borders::ALL)
            .border_type(BorderType::Rounded)
            .border_style(Style::default().fg(theme.border));
        let ops_inner = ops_block.inner(bottom[0]);
        f.render_widget(ops_block, bottom[0]);

        let loop_bake_lbl = format!("[O] Loop {}x", self.editor.loop_repeat_count);
        let ops_lines = vec![
            Line::from(vec![
                Span::styled(
                    " [A] Set In-Point    ",
                    Style::default()
                        .fg(theme.secondary)
                        .add_modifier(Modifier::BOLD),
                ),
                Span::styled(
                    "[B] Set Out-Point",
                    Style::default()
                        .fg(theme.secondary)
                        .add_modifier(Modifier::BOLD),
                ),
            ]),
            Line::from(vec![
                Span::styled(
                    " [T] Trim (Keep)     ",
                    Style::default()
                        .fg(theme.accent)
                        .add_modifier(Modifier::BOLD),
                ),
                Span::styled(
                    "[D] Cut Out (Del)",
                    Style::default()
                        .fg(theme.error)
                        .add_modifier(Modifier::BOLD),
                ),
            ]),
            Line::from(vec![
                Span::styled(
                    " [L] Loop A-B        ",
                    Style::default()
                        .fg(theme.primary)
                        .add_modifier(Modifier::BOLD),
                ),
                Span::styled(
                    format!("{}  ([P] xN)", loop_bake_lbl),
                    Style::default()
                        .fg(theme.primary)
                        .add_modifier(Modifier::BOLD),
                ),
            ]),
            Line::from(vec![
                Span::styled(
                    format!(" [F] Fade {:.1}s      ", self.editor.fade_secs),
                    Style::default().fg(theme.text),
                ),
                Span::styled("[N] Normalize -1dB", Style::default().fg(theme.text)),
            ]),
            Line::from(vec![Span::styled(
                " [X] Export Edited Track (+ Optional EQ)",
                Style::default()
                    .fg(theme.success)
                    .add_modifier(Modifier::BOLD),
            )]),
        ];
        f.render_widget(Paragraph::new(ops_lines), ops_inner);

        // Assign compact clickable hitboxes for the edit operation rows
        let half_w = ops_inner.width / 2;
        if ops_inner.height >= 5 {
            self.hitboxes.editor_btn_in = Rect::new(ops_inner.x, ops_inner.y, half_w, 1);
            self.hitboxes.editor_btn_out = Rect::new(ops_inner.x + half_w, ops_inner.y, half_w, 1);
            self.hitboxes.editor_btn_trim = Rect::new(ops_inner.x, ops_inner.y + 1, half_w, 1);
            self.hitboxes.editor_btn_cut =
                Rect::new(ops_inner.x + half_w, ops_inner.y + 1, half_w, 1);
            self.hitboxes.editor_btn_loop_preview =
                Rect::new(ops_inner.x, ops_inner.y + 2, half_w, 1);
            self.hitboxes.editor_btn_loop_bake =
                Rect::new(ops_inner.x + half_w, ops_inner.y + 2, half_w, 1);
            self.hitboxes.editor_btn_fade = Rect::new(ops_inner.x, ops_inner.y + 3, half_w, 1);
            self.hitboxes.editor_btn_norm =
                Rect::new(ops_inner.x + half_w, ops_inner.y + 3, half_w, 1);
            self.hitboxes.editor_btn_export =
                Rect::new(ops_inner.x, ops_inner.y + 4, ops_inner.width, 1);
        }

        // Merge Sequence Panel
        let trans_label = self.editor.merge_transition.label();
        let merge_title = format!(
            " Merge Queue ({}) · [G] {} ",
            self.editor.merge_queue.len(),
            trans_label
        );
        let merge_block = Block::default()
            .title(Span::styled(
                merge_title,
                Style::default()
                    .fg(theme.secondary)
                    .add_modifier(Modifier::BOLD),
            ))
            .borders(Borders::ALL)
            .border_type(BorderType::Rounded)
            .border_style(Style::default().fg(theme.border));
        let merge_inner = merge_block.inner(bottom[1]);
        f.render_widget(merge_block, bottom[1]);
        self.hitboxes.editor_transition_btn = Rect::new(
            bottom[1].x + bottom[1].width.saturating_sub(20),
            bottom[1].y,
            19,
            1,
        );
        self.hitboxes.editor_merge_rows.clear();

        let mut merge_lines: Vec<Line> = Vec::new();
        if self.editor.merge_queue.is_empty() {
            merge_lines.push(Line::from(Span::styled(
                " No tracks queued for merge.",
                Style::default().fg(theme.text_dim),
            )));
            merge_lines.push(Line::from(Span::styled(
                " Press [+] in [2] Library to add tracks to merge.",
                Style::default().fg(theme.text_dim),
            )));
        } else {
            let max_rows = merge_inner.height.saturating_sub(2) as usize;
            let row_w = merge_inner.width as usize;
            for (i, entry) in self.editor.merge_queue.iter().take(max_rows).enumerate() {
                let is_sel = i == self.editor.merge_selected_idx;
                let pfx = if is_sel { "▸ " } else { "  " };
                let dur = format!(
                    "{:02}:{:02}",
                    (entry.duration_secs as u64) / 60,
                    (entry.duration_secs as u64) % 60
                );
                let title_w = row_w.saturating_sub(14).max(8);
                let text = format!(
                    "{}{}. {:<w$} {}",
                    pfx,
                    i + 1,
                    safe_truncate(&entry.title, title_w),
                    dur,
                    w = title_w
                );
                let style = if is_sel {
                    Style::default()
                        .fg(theme.accent)
                        .add_modifier(Modifier::BOLD)
                } else {
                    Style::default().fg(theme.text)
                };
                merge_lines.push(Line::from(Span::styled(text, style)));
                let ry = merge_inner.y + i as u16;
                self.hitboxes
                    .editor_merge_rows
                    .push((Rect::new(merge_inner.x, ry, merge_inner.width, 1), i));
            }
            let est = self.editor.estimated_merge_duration();
            let est_str = format!("{:02}:{:02}", (est as u64) / 60, (est as u64) % 60);
            merge_lines.push(Line::from(Span::styled(
                format!(" Est. Combined: {} ({})", est_str, trans_label),
                Style::default().fg(theme.primary),
            )));
            merge_lines.push(Line::from(Span::styled(
                " [M] Bake Merge · [G] Transition · [Del] Remove",
                Style::default()
                    .fg(theme.success)
                    .add_modifier(Modifier::BOLD),
            )));
            if merge_inner.height >= 2 {
                self.hitboxes.editor_btn_merge = Rect::new(
                    merge_inner.x,
                    merge_inner.y + merge_inner.height - 1,
                    merge_inner.width,
                    1,
                );
            }
        }
        f.render_widget(Paragraph::new(merge_lines), merge_inner);
    }

    pub(super) fn render_export_modal(
        &mut self,
        f: &mut ratatui::Frame,
        area: Rect,
        theme: &ThemePalette,
    ) {
        let mw = 68u16.min(area.width.saturating_sub(4));
        let mh = 17u16.min(area.height.saturating_sub(2));
        let mx = area.x + (area.width.saturating_sub(mw)) / 2;
        let my = area.y + (area.height.saturating_sub(mh)) / 2;
        let rect = Rect::new(mx, my, mw, mh);
        self.hitboxes.export_modal_rect = rect;

        f.render_widget(Clear, rect);
        let block = Block::default()
            .title(Span::styled(
                " Export Processed Audio ",
                Style::default()
                    .fg(theme.accent)
                    .add_modifier(Modifier::BOLD),
            ))
            .borders(Borders::ALL)
            .border_type(BorderType::Rounded)
            .border_style(Style::default().fg(theme.secondary));
        let inner = block.inner(rect);
        f.render_widget(block, rect);

        let is_batch = matches!(self.export_modal.source, Some(ExportSource::AlbumBatch(_)));
        let focus = self.export_modal.focused_field;
        let hl = |idx: usize| -> Style {
            if focus == idx {
                Style::default()
                    .fg(theme.accent)
                    .add_modifier(Modifier::BOLD)
            } else {
                Style::default().fg(theme.text)
            }
        };
        let chk = |b: bool| if b { "[x]" } else { "[ ]" };
        let folder_lbl = if self.export_modal.save_to_exports_dir {
            "~/Music/Orchestria Exports/  (◀/▶)"
        } else {
            "Same Folder as Source        (◀/▶)"
        };

        let mut lines = vec![
            Line::from(vec![
                Span::styled(" Source:   ", Style::default().fg(theme.text_dim)),
                Span::styled(
                    safe_truncate(
                        &self.export_modal.source_label,
                        mw.saturating_sub(16) as usize,
                    ),
                    Style::default()
                        .fg(theme.primary)
                        .add_modifier(Modifier::BOLD),
                ),
            ]),
            Line::from(""),
            Line::from(vec![
                Span::styled(" Filename: ", hl(0)),
                Span::styled(
                    if is_batch {
                        "(batch keeps track names)".to_string()
                    } else {
                        format!(
                            "[ {}{} ]",
                            safe_truncate(
                                &self.export_modal.filename,
                                mw.saturating_sub(24) as usize
                            ),
                            if focus == 0 { "_" } else { "" }
                        )
                    },
                    hl(0),
                ),
            ]),
            Line::from(vec![
                Span::styled(" Save To:  ", hl(1)),
                Span::styled(format!("[ {} ]", folder_lbl), hl(1)),
            ]),
            Line::from(vec![
                Span::styled(" Format:   ", hl(2)),
                Span::styled(
                    format!("[ {}   ◀/▶ ]", self.export_modal.format.label()),
                    hl(2),
                ),
            ]),
            Line::from(""),
            Line::from(Span::styled(
                " Processing Pipeline:",
                Style::default()
                    .fg(theme.secondary)
                    .add_modifier(Modifier::BOLD),
            )),
            Line::from(Span::styled(
                format!(
                    "  {} Bake Active 10-Band EQ Lab Curve (+ HPF / Air Boost)",
                    chk(self.export_modal.apply_eq)
                ),
                hl(3),
            )),
            Line::from(Span::styled(
                format!(
                    "  {} Lossless Spectral Restoration (for lossy MP3 sources)",
                    chk(self.export_modal.apply_restoration)
                ),
                hl(4),
            )),
            Line::from(Span::styled(
                format!(
                    "  {} Sample-Peak Brickwall Limiter (-1.0 dBFS anti-clipping)",
                    chk(self.export_modal.apply_limiter)
                ),
                hl(5),
            )),
            Line::from(Span::styled(
                format!(
                    "  {} Preserve Metadata Tags & Cover Art",
                    chk(self.export_modal.preserve_tags)
                ),
                hl(6),
            )),
            Line::from(""),
        ];

        if self.export_modal.is_exporting {
            lines.push(Line::from(Span::styled(
                format!(
                    " ⏳ {}",
                    if self.export_modal.progress_msg.is_empty() {
                        "Exporting audio..."
                    } else {
                        &self.export_modal.progress_msg
                    }
                ),
                Style::default()
                    .fg(theme.warning)
                    .add_modifier(Modifier::BOLD),
            )));
        } else {
            let btn_row = Line::from(vec![
                Span::styled(
                    " [ Export Now (Enter) ] ",
                    if focus == 7 {
                        Style::default()
                            .fg(theme.success)
                            .add_modifier(Modifier::BOLD)
                    } else {
                        Style::default()
                            .fg(theme.primary)
                            .add_modifier(Modifier::BOLD)
                    },
                ),
                Span::raw("      "),
                Span::styled(" [ Cancel (Esc) ] ", Style::default().fg(theme.text_dim)),
            ]);
            lines.push(btn_row);
            let btn_y = inner.y
                + (lines.len().saturating_sub(1) as u16).min(inner.height.saturating_sub(1));
            let cx = inner.x + inner.width / 2;
            self.hitboxes.export_confirm_btn =
                Rect::new(inner.x, btn_y, cx.saturating_sub(inner.x), 1);
            self.hitboxes.export_cancel_btn = Rect::new(cx, btn_y, inner.x + inner.width - cx, 1);
        }

        f.render_widget(Paragraph::new(lines).alignment(Alignment::Left), inner);
    }
}
