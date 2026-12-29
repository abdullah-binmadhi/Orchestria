//! Timeline ruler, waveform styles and selection overlays.

use super::EditorPosition;
use crate::dsp::editor_dsp::WaveformBucket;
use crate::ui::downloader::editor::TimelineVisualStyle;
use crate::ui::downloader::state::DownloaderState;
use crate::ui::downloader::types::safe_truncate;
use crate::ui::theme::ThemePalette;
use crate::ui::visuals::canvas::{lerp_rgb, BrailleCanvas};
use ratatui::layout::Rect;
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, BorderType, Borders, Paragraph};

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
    pub(super) fn render_editor_timeline(
        &mut self,
        f: &mut ratatui::Frame,
        theme: &ThemePalette,
        area: Rect,
        position: &EditorPosition,
    ) {
        let style = self.editor.timeline_style;
        let style_pill = format!(" [ Style: {} (V) ] ", style.short_label());
        let pill_w = style_pill.chars().count() as u16;
        let wf_title = if area.width >= 76 {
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
        let wf_inner = wf_block.inner(area);
        f.render_widget(wf_block, area);

        // Render clickable Style Switcher pill on the right edge of the top border
        if area.width > pill_w + 6 {
            let pill_x = area.x + area.width.saturating_sub(pill_w + 2);
            let pill_rect = Rect::new(pill_x, area.y, pill_w, 1);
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
            let play_ratio = if position.player_total_frames > 0
                && position.player_total_frames == total_frames
            {
                (position.cur_frame as f64 / position.player_total_frames as f64).clamp(0.0, 1.0)
                    as f32
            } else if position.total_s > 0.0 {
                (position.cur_s / position.total_s).clamp(0.0, 1.0)
            } else if position.dur_s > 0.0 {
                (position.cur_s / position.dur_s).clamp(0.0, 1.0)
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

            let (ruler_chars, label_area) =
                build_ruler_row(width, r0, r1, position.dur_s, self.editor.zoom);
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
                position.sel_str,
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
    }
}
