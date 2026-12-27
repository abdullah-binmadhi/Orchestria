use ratatui::backend::TestBackend;
use ratatui::layout::Rect;
use ratatui::style::{Color, Modifier};
use ratatui::Terminal;

use crate::ui::theme::{ThemeKind, ThemePalette};

use super::canvas::BrailleCanvas;
use super::spectral::build_dynamic_x_axis;
use super::*;

#[test]
fn test_visual_graph_mode_cycle_all_44() {
    let mut mode = VisualGraphMode::MirrorHorizonSpectrum;
    for _ in 0..ALL_MODES.len() {
        mode = mode.next();
    }
    assert_eq!(mode, VisualGraphMode::MirrorHorizonSpectrum);
    assert_eq!(ALL_MODES.len(), 44);
    assert_eq!(modes::modes_in_family(VisualFamily::Art).len(), 12);
}

#[test]
fn test_all_44_modes_have_labels_and_metadata() {
    for mode in ALL_MODES {
        assert!(!mode.label().is_empty());
        assert!(!mode.short_label().is_empty());
        assert!(!mode.tile_fit().badge().is_empty());
        assert!(!mode.palette_summary().is_empty());
    }
}

#[test]
fn test_modular_dashboard_layout_cycling() {
    let mut dash = VisualsDashboard::new();
    assert_eq!(dash.layout, DashboardLayout::StudioStage);
    for expected in &ALL_LAYOUTS[1..] {
        dash.cycle_layout();
        assert_eq!(dash.layout, *expected);
    }
    dash.cycle_layout();
    assert_eq!(dash.layout, DashboardLayout::StudioStage);
}

#[test]
fn test_tile_selection_and_per_tile_change() {
    let mut dash = VisualsDashboard::new();
    let orig = dash.tiles[1].visual;
    dash.handle_key(KeyCode::Right);
    assert_eq!(dash.focused_tile, 1);
    dash.handle_key(KeyCode::Char('v'));
    assert_eq!(dash.tiles[1].visual, orig.next());
}

#[test]
fn test_zoom_toggle() {
    let mut dash = VisualsDashboard::new();
    assert!(!dash.is_zoomed);
    dash.toggle_zoom();
    assert!(dash.is_zoomed);
}

#[test]
fn test_dynamic_x_axis_distribution() {
    let axis_str = build_dynamic_x_axis(160, 32, 5.0);
    assert_eq!(axis_str.len(), 160);
    assert!(axis_str.contains("31"));
    assert!(axis_str.contains("1k"));
    assert!(axis_str.contains("16k"));
    let pos_1k = axis_str.find("1k").unwrap();
    assert!(pos_1k > 60 && pos_1k < 110);
    let pos_16k = axis_str.find("16k").unwrap();
    assert!(pos_16k > 120);
}

#[test]
fn test_braille_canvas_transparent_bg() {
    let mut canvas = BrailleCanvas::new(10, 5);
    canvas.draw_line(0.0, 0.0, 19.0, 19.0, Color::Rgb(0, 240, 255));
    canvas.draw_circle(10.0, 10.0, 5.0, Color::Rgb(255, 0, 127));
    let mut terminal = Terminal::new(TestBackend::new(10, 5)).unwrap();
    terminal
        .draw(|f| {
            let area = f.area();
            canvas.render(f, area);
        })
        .unwrap();
    let buf = terminal.backend().buffer();
    let mut any_braille = false;
    for y in 0..5 {
        for x in 0..10 {
            let cell = &buf[(x, y)];
            assert_eq!(cell.bg, Color::Reset);
            assert!(!cell.modifier.contains(Modifier::UNDERLINED));
            if cell
                .symbol()
                .chars()
                .any(|c| ('\u{2800}'..='\u{28FF}').contains(&c))
            {
                any_braille = true;
            }
        }
    }
    assert!(
        any_braille,
        "BrailleCanvas should emit Unicode Braille glyphs"
    );
}

#[test]
fn test_all_44_modes_render_cleanly_standard_and_compact() {
    let theme = ThemePalette::for_kind(ThemeKind::CyberpunkNeon);
    let spectrum = [-22.0f32; 32];
    let eq = [0.0f32; 10];
    let mut dash = VisualsDashboard::new();
    dash.is_zoomed = true;

    for (w, h) in [(120u16, 32u16), (24u16, 8u16)] {
        let mut terminal = Terminal::new(TestBackend::new(w, h)).unwrap();
        for mode in ALL_MODES {
            dash.set_tile_visual(0, mode);
            dash.focused_tile = 0;
            terminal
                .draw(|f| {
                    dash.render(f, f.area(), &theme, &spectrum, -12.3, -14.1, 0.72, &eq);
                })
                .unwrap();
            let buf = terminal.backend().buffer();
            for y in 0..h {
                for x in 0..w {
                    let cell = &buf[(x, y)];
                    assert_eq!(
                        cell.bg,
                        Color::Reset,
                        "Non-transparent bg in {:?} at {}x{}",
                        mode,
                        x,
                        y
                    );
                    assert!(
                        !cell.modifier.contains(Modifier::UNDERLINED),
                        "Forbidden underline in {:?}",
                        mode
                    );
                }
            }
        }
    }
}

#[test]
fn test_all_layouts_cover_full_height_and_tile_hit_testing() {
    let theme = ThemePalette::for_kind(ThemeKind::CyberpunkNeon);
    let spectrum = [-20.0f32; 32];
    let eq = [0.0f32; 10];
    let mut dash = VisualsDashboard::new();
    let mut terminal = Terminal::new(TestBackend::new(120, 30)).unwrap();

    for layout in ALL_LAYOUTS {
        dash.layout = layout;
        dash.focused_tile = 0;
        dash.is_zoomed = false;
        terminal
            .draw(|f| {
                dash.render(f, f.area(), &theme, &spectrum, -12.0, -13.0, 0.8, &eq);
            })
            .unwrap();
        assert_eq!(dash.last_tile_rects.len(), layout.tile_count());
        // Bottom row must belong to a tile (no bottom keybind strip)
        assert!(
            dash.tile_at(2, 29).is_some(),
            "Layout {:?} must cover full height down to row 29",
            layout
        );
        // No old bottom hotkey bar text
        let mut bottom_row = String::new();
        for x in 0..120 {
            bottom_row.push_str(terminal.backend().buffer()[(x, 29)].symbol());
        }
        assert!(!bottom_row.contains("Select Tile"));
    }
}

#[test]
fn test_analog_vu_narrow_never_clips_db_or_scale() {
    let theme = ThemePalette::for_kind(ThemeKind::CyberpunkNeon);
    let spectrum = [-24.0f32; 32];
    let eq = [0.0f32; 10];
    let dash = VisualsDashboard::new();
    let mut terminal = Terminal::new(TestBackend::new(30, 10)).unwrap();
    terminal
        .draw(|f| {
            dash.render_analog_vu(f, Rect::new(0, 0, 30, 10), &theme, -12.3, -14.1);
            let _ = (spectrum, eq);
        })
        .unwrap();
    let buf = terminal.backend().buffer();
    let row0: String = (0..30).map(|x| buf[(x, 0)].symbol()).collect();
    let row1: String = (0..30).map(|x| buf[(x, 1)].symbol()).collect();
    let row2: String = (0..30).map(|x| buf[(x, 2)].symbol()).collect();
    assert!(
        row0.contains("-12.3dB"),
        "Expected full -12.3dB, got {:?}",
        row0
    );
    assert!(
        row1.contains("-14.1dB"),
        "Expected full -14.1dB, got {:?}",
        row1
    );
    assert!(
        row2.contains("0dB"),
        "Scale should end with 0dB, got {:?}",
        row2
    );
    assert!(
        !row2.ends_with("-6d"),
        "Scale must not clip -6dB to -6d: {:?}",
        row2
    );
}

#[test]
fn test_picker_live_preview_cancel_restores_and_apply_keeps() {
    let mut dash = VisualsDashboard::new();
    let orig = dash.tiles[0].visual;
    dash.open_picker_visuals(0);
    assert!(dash.picker.is_open);

    // Move down to preview next visual live
    let act = dash.picker.handle_key(KeyCode::Down);
    dash.apply_picker_action(act);
    assert_ne!(dash.tiles[0].visual, orig);

    // Cancel restores original visual
    let cancel_act = dash.picker.handle_key(KeyCode::Esc);
    dash.apply_picker_action(cancel_act);
    assert!(!dash.picker.is_open);
    assert_eq!(dash.tiles[0].visual, orig);

    // Reopen, move down, apply keeps change
    dash.open_picker_visuals(0);
    let act = dash.picker.handle_key(KeyCode::Down);
    dash.apply_picker_action(act);
    let chosen = dash.tiles[0].visual;
    let apply_act = dash.picker.handle_key(KeyCode::Enter);
    dash.apply_picker_action(apply_act);
    assert!(!dash.picker.is_open);
    assert_eq!(dash.tiles[0].visual, chosen);
}

#[test]
fn test_all_showcases_render_transparent() {
    let theme = ThemePalette::for_kind(ThemeKind::CyberpunkNeon);
    let spectrum = [-18.0f32; 32];
    let eq = [0.0f32; 10];
    let mut dash = VisualsDashboard::new();
    let mut terminal = Terminal::new(TestBackend::new(140, 36)).unwrap();

    for sc in ALL_SHOWCASES {
        dash.apply_showcase(sc);
        terminal
            .draw(|f| {
                dash.render(f, f.area(), &theme, &spectrum, -10.5, -11.2, 0.85, &eq);
            })
            .unwrap();
        let buf = terminal.backend().buffer();
        for y in 0..36 {
            for x in 0..140 {
                assert_eq!(buf[(x, y)].bg, Color::Reset, "Showcase {:?} leaked bg", sc);
                assert!(!buf[(x, y)].modifier.contains(Modifier::UNDERLINED));
            }
        }
    }
}

#[test]
fn test_no_diagnostic_view_presents_fixed_unmeasured_values() {
    let theme = ThemePalette::for_kind(ThemeKind::CyberpunkNeon);
    let eq = [0.0f32; 10];
    let banned_claims = [
        "+0.000 ppm",
        "0.02 ms RMS",
        "0 Underflows / 0 Drops",
        "7.98 bits/byte",
        "-14.2 LUFS",
        "0.18 ms",
        "0.02% Jitter",
        "V/us",
        "CLAMPING (-2.4 dB)",
        "1024 frames (~21.3 ms)",
        "HRTF Active",
    ];

    let mut dash = VisualsDashboard::new();
    dash.is_zoomed = true;
    let mut terminal = Terminal::new(TestBackend::new(100, 24)).unwrap();

    for (spectrum, peak) in [([-60.0f32; 32], -60.0f32), ([-12.0f32; 32], -12.0f32)] {
        for mode in ALL_MODES {
            dash.set_tile_visual(0, mode);
            dash.focused_tile = 0;
            terminal
                .draw(|f| {
                    dash.render(f, f.area(), &theme, &spectrum, peak, peak, 0.75, &eq);
                })
                .unwrap();

            let buf = terminal.backend().buffer();
            let mut rendered = String::new();
            for y in 0..24 {
                for x in 0..100 {
                    rendered.push_str(buf[(x, y)].symbol());
                }
                rendered.push('\n');
            }
            for banned in banned_claims {
                assert!(
                    !rendered.contains(banned),
                    "Diagnostic mode {:?} rendered fixed/unmeasured claim {:?}:\n{}",
                    mode,
                    banned,
                    rendered
                );
            }
        }
    }
}
