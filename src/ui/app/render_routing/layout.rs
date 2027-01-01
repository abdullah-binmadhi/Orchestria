//! Audio Output geometry in terminal cells, relative to the tab body.

use crate::ui::layout_settings::{LayoutPreference, Preset};
use ratatui::layout::{Constraint, Layout, Rect};

pub(in crate::ui::app) const FALLBACK_ASPECT: f32 = 2.0;
const PATH_ROWS: u16 = 4;
const CHART_OVERHEAD: u16 = 3; // Two borders and a footer.
const MIN_CHART_ROWS: u16 = CHART_OVERHEAD + 3;
// Borders, indent, longest button labels and spacing.
const DEVICE_MIN: u16 = 2 + 2 + 23 + 3 + 19;
const HEALTH_MIN: u16 = 2 + 2 + 9 + 6 + 10 + 8 + 3 + 1;
const MIN_WIDTH: u16 = DEVICE_MIN + HEALTH_MIN;
const MIN_HEIGHT: u16 = PATH_ROWS + 10 + MIN_CHART_ROWS;
const STACKED_HEIGHT: u16 = PATH_ROWS + 6 + 8 + 2 * MIN_CHART_ROWS;

pub(in crate::ui::app) fn cell_aspect() -> f32 {
    let Ok(size) = crossterm::terminal::window_size() else {
        return FALLBACK_ASPECT;
    };
    measured_aspect(size.columns, size.rows, size.width, size.height)
}

fn measured_aspect(cols: u16, rows: u16, px_w: u16, px_h: u16) -> f32 {
    if cols == 0 || rows == 0 {
        return FALLBACK_ASPECT;
    }
    let w = px_w as f32 / cols as f32;
    let h = px_h as f32 / rows as f32;
    let ratio = h / w;
    if (3.0..=100.0).contains(&w) && (5.0..=200.0).contains(&h) && (0.75..=4.0).contains(&ratio) {
        ratio
    } else {
        FALLBACK_ASPECT
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub(in crate::ui::app) enum Variant {
    Original,
    Paired,
    Stacked,
    Readings,
    Resize,
}

pub(in crate::ui::app) struct RoutingLayout {
    pub group: Rect,
    pub variant: Variant,
    pub path: Rect,
    pub devices: Rect,
    pub health: Rect,
    pub level: Rect,
    pub smoothness: Rect,
    pub level_cols: u16,
    pub smoothness_cols: u16,
    pub plot_rows: u16,
}

fn plot_columns(panel_width: u16, label_width: u16) -> u16 {
    // Borders, leading space, label, space, axis glyph and trailing space.
    panel_width.saturating_sub(label_width.max(5).saturating_add(6))
}

impl RoutingLayout {
    pub fn calculate(area: Rect, pref: LayoutPreference, aspect: f32, label_width: u16) -> Self {
        if pref.preset == Preset::Original {
            let controls = if area.height >= 26 { 12 } else { 10 };
            let rows = Layout::vertical([
                Constraint::Length(PATH_ROWS),
                Constraint::Length(controls),
                Constraint::Min(MIN_CHART_ROWS),
            ])
            .split(area);
            let middle =
                Layout::horizontal([Constraint::Percentage(52), Constraint::Percentage(48)])
                    .split(rows[1]);
            let charts =
                Layout::horizontal([Constraint::Percentage(50), Constraint::Percentage(50)])
                    .split(rows[2]);
            return Self {
                group: area,
                variant: Variant::Original,
                path: rows[0],
                devices: middle[0],
                health: middle[1],
                level: charts[0],
                smoothness: charts[1],
                level_cols: plot_columns(charts[0].width, 5).clamp(12, 64),
                smoothness_cols: plot_columns(charts[1].width, 5).clamp(12, 64),
                plot_rows: charts[0].height.saturating_sub(CHART_OVERHEAD).max(2),
            };
        }

        let minimum_height = if area.width < MIN_WIDTH {
            STACKED_HEIGHT
        } else {
            MIN_HEIGHT
        };
        let body = if pref.preset == Preset::Custom {
            let (width, height) = pref.requested_size(area.width, area.height);
            pref.aligned(area, width.max(MIN_WIDTH), height.max(minimum_height))
        } else {
            area
        };
        let stacked = body.width < MIN_WIDTH;
        if body.width < DEVICE_MIN || body.height < minimum_height {
            return Self {
                group: body,
                variant: if body.width >= 28 && body.height >= 8 {
                    Variant::Readings
                } else {
                    Variant::Resize
                },
                path: Rect::default(),
                devices: Rect::default(),
                health: Rect::default(),
                level: Rect::default(),
                smoothness: Rect::default(),
                level_cols: 0,
                smoothness_cols: 0,
                plot_rows: 0,
            };
        }

        let left = if stacked {
            body.width
        } else {
            (body.width / 2).clamp(DEVICE_MIN, body.width - HEALTH_MIN)
        };
        let right = if stacked {
            body.width
        } else {
            body.width - left
        };
        let level_cols = plot_columns(left, label_width);
        let smoothness_cols = plot_columns(right, 5);
        let controls = if stacked {
            14
        } else if body.height >= 26 {
            12
        } else {
            10
        };
        let chart_count = if stacked { 2 } else { 1 };
        let available = (body.height - PATH_ROWS - controls) / chart_count - CHART_OVERHEAD;
        let plot_rows = match pref.preset {
            Preset::Auto | Preset::Balanced | Preset::Compact => {
                let cell = if pref.preset == Preset::Auto && (0.75..=4.0).contains(&aspect) {
                    aspect
                } else {
                    FALLBACK_ASPECT
                };
                let ratio = if pref.preset == Preset::Compact {
                    3.0
                } else {
                    2.2
                };
                let columns = level_cols.min(smoothness_cols) as f32;
                let target = (columns / (cell * ratio)).round() as u16;
                target.clamp(3, available)
            }
            _ => available,
        };
        let chart_height = plot_rows + CHART_OVERHEAD;
        let group = pref.aligned(
            body,
            body.width,
            PATH_ROWS + controls + chart_count * chart_height,
        );
        let path = Rect::new(group.x, group.y, group.width, PATH_ROWS);
        let devices = Rect::new(
            group.x,
            path.bottom(),
            left,
            if stacked { 6 } else { controls },
        );
        let health = if stacked {
            Rect::new(group.x, devices.bottom(), right, 8)
        } else {
            Rect::new(devices.right(), devices.y, right, controls)
        };
        let level = Rect::new(group.x, health.bottom(), left, chart_height);
        let smoothness = if stacked {
            Rect::new(group.x, level.bottom(), right, chart_height)
        } else {
            Rect::new(level.right(), level.y, right, chart_height)
        };
        Self {
            group,
            variant: if stacked {
                Variant::Stacked
            } else {
                Variant::Paired
            },
            path,
            devices,
            health,
            level,
            smoothness,
            level_cols,
            smoothness_cols,
            plot_rows,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::layout_settings::Alignment;

    fn preference(preset: Preset) -> LayoutPreference {
        LayoutPreference {
            preset,
            ..Default::default()
        }
    }

    #[test]
    fn window_measurements_use_the_same_grid_and_reject_invalid_sizes() {
        assert_eq!(measured_aspect(240, 76, 2400, 1368), 1.8);
        for (cols, rows, w, h) in [
            (0, 76, 2400, 1368),
            (240, 0, 2400, 1368),
            (240, 76, 0, 1368),
            (240, 76, 2400, 0),
            (240, 76, 240, 76),
            (240, 76, 2400, 4560),
        ] {
            assert_eq!(measured_aspect(cols, rows, w, h), FALLBACK_ASPECT);
        }
    }

    #[test]
    fn responsive_layout_preserves_offsets_and_reserves_footer_rows() {
        let body = Rect::new(8, 6, 240, 69);
        let auto = RoutingLayout::calculate(body, preference(Preset::Auto), FALLBACK_ASPECT, 5);
        assert_eq!(auto.group, Rect::new(8, 18, 240, 44));
        assert_eq!(auto.level, Rect::new(8, 34, 120, 28));
        assert_eq!(auto.smoothness, Rect::new(128, 34, 120, 28));
        assert_eq!(
            (auto.level_cols, auto.smoothness_cols, auto.plot_rows),
            (109, 109, 25)
        );
        let full = RoutingLayout::calculate(body, preference(Preset::Full), 1.8, 5);
        assert_eq!(full.group, body);
        assert_eq!(full.plot_rows, 50);
        let custom = RoutingLayout::calculate(
            body,
            LayoutPreference {
                preset: Preset::Custom,
                width_percent: 100,
                height_percent: 65,
                alignment: Alignment::Center,
            },
            1.8,
            5,
        );
        assert_eq!(custom.group, Rect::new(8, 18, 240, 45));
        assert_eq!(custom.plot_rows, 26);
        let odd =
            RoutingLayout::calculate(Rect::new(0, 0, 241, 69), preference(Preset::Auto), 2.0, 6);
        assert_eq!((odd.level_cols, odd.smoothness_cols), (108, 110));
        assert_eq!(odd.plot_rows, 25);
    }

    #[test]
    fn layout_presets_and_top_alignment() {
        let body = Rect::new(8, 6, 240, 69);
        let mut pref = preference(Preset::Balanced);
        pref.alignment = Alignment::Top;
        let balanced = RoutingLayout::calculate(body, pref, 1.6, 5);
        assert_eq!(balanced.group, Rect::new(8, 6, 240, 44));
        assert_eq!(balanced.plot_rows, 25);
        pref.preset = Preset::Compact;
        assert_eq!(RoutingLayout::calculate(body, pref, 2.4, 5).plot_rows, 18);
        pref.preset = Preset::Auto;
        assert_eq!(RoutingLayout::calculate(body, pref, 1.6, 5).plot_rows, 31);
        pref.preset = Preset::Custom;
        pref.width_percent = 75;
        pref.height_percent = 65;
        assert_eq!(
            RoutingLayout::calculate(body, pref, 2.0, 5).group,
            Rect::new(38, 6, 180, 45)
        );
        let small = Rect::new(0, 6, 100, 24);
        assert_eq!(
            RoutingLayout::calculate(small, pref, 2.0, 5).group,
            Rect::new(5, 6, 90, 20)
        );
    }

    #[test]
    fn responsive_panels_fit_across_resizes() {
        for width in 0..=250 {
            for height in 0..=80 {
                let body = Rect::new(3, 6, width, height);
                let layout = RoutingLayout::calculate(body, preference(Preset::Auto), 2.0, 5);
                let group = layout.group;
                assert!(group.x >= body.x && group.y >= body.y);
                assert!(group.right() <= body.right() && group.bottom() <= body.bottom());
                if matches!(layout.variant, Variant::Paired | Variant::Stacked) {
                    assert!(layout.level_cols >= 8 && layout.smoothness_cols >= 8);
                    assert!(layout.plot_rows >= 3);
                    assert_eq!(layout.level.height, layout.plot_rows + 3);
                    assert_eq!(layout.smoothness.bottom(), group.bottom());
                    if layout.variant == Variant::Paired {
                        assert_eq!(layout.devices.right(), layout.level.right());
                        assert_eq!(layout.health.x, layout.smoothness.x);
                    } else {
                        assert_eq!(layout.devices.bottom(), layout.health.y);
                        assert_eq!(layout.level.bottom(), layout.smoothness.y);
                    }
                }
            }
        }
    }
}
