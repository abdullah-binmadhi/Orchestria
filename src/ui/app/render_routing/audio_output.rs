//! Panel renderer for Tab [3] Audio Output (path, devices, adaptive buffering,
//! recovery controls, and live smoothness / hearing telemetry).
//!
//! Reads exclusively from immutable `EngineSnapshot` and `DiagnosticSnapshot` —
//! zero synchronous OS/CPAL enumeration occurs on the UI thread.

use std::collections::VecDeque;

use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, BorderType, Borders, Paragraph};

use crate::dsp::hearing_safety::HearingLevelZone;
use crate::dsp::streamer::{BufferingMode, EnginePhase, EngineSnapshot};
use crate::ui::audio_settings_modal::format_frames;
use crate::ui::layout_settings::LayoutPreference;

use super::super::render_header::{friendly_device_name, truncate_text};
use super::super::App;
use super::curves::{render_braille_curve, render_hearing_braille_curve};
use super::layout::{RoutingLayout, Variant};

impl App {
    /// Samples instantaneous stereo peak, buffer cushion %, and PLL drift into 60-point rolling history rings.
    pub fn record_routing_telemetry_sample(&mut self) {
        let snap = self.streamer.telemetry_snapshot();
        let engine = self.streamer.engine_snapshot();
        let peak_db = snap.peak_left_db.max(snap.peak_right_db).clamp(-60.0, 0.0);
        let (_, pll_opt) = self.streamer.telemetry();
        let (avail, target, drift) = pll_opt.unwrap_or((0, engine.effective_frames, 0.0));
        let cushion_pct = if target > 0 {
            ((avail as f32 / target as f32) * 100.0).clamp(0.0, 100.0)
        } else {
            0.0
        };

        if self.routing_peak_history.len() >= 60 {
            self.routing_peak_history.pop_front();
        }
        self.routing_peak_history.push_back(peak_db);

        if self.routing_cushion_history.len() >= 60 {
            self.routing_cushion_history.pop_front();
        }
        self.routing_cushion_history.push_back(cushion_pct);

        if self.routing_drift_history.len() >= 60 {
            self.routing_drift_history.pop_front();
        }
        self.routing_drift_history.push_back(drift);

        let lufs_input = if snap.lufs_short_term > -65.0 {
            snap.lufs_short_term
        } else if peak_db > -55.0 {
            (peak_db - 10.0).clamp(-65.0, 0.0)
        } else {
            -96.0
        };
        let os_vol = self.current_os_output_volume_scalar();
        let dev_name = engine.active_output_name;
        let gear = self.gear_profile.clone();
        let allow_cross_tab = !(self.active_mode
            == crate::ui::mode_modal::WorkstationMode::SystemEq
            && self.active_tab == 2);
        let notice =
            self.hearing_safety
                .update(lufs_input, os_vol, &dev_name, &gear, allow_cross_tab);
        if self.routing_spl_history.len() >= 60 {
            self.routing_spl_history.pop_front();
        }
        self.routing_spl_history
            .push_back(self.hearing_safety.smoothed_spl_db.unwrap_or(35.0));
        if let Some(msg) = notice {
            self.set_status(&msg);
        }
    }

    pub(in crate::ui::app) fn routing_layout(
        &self,
        area: Rect,
        pref: LayoutPreference,
    ) -> RoutingLayout {
        let limit = self.hearing_safety.config.safe_limit_db;
        let max_y = (limit as f32 + 15.0).max(95.0);
        let top_lbl = format!("{:>3.0}dB", max_y);
        RoutingLayout::calculate(area, pref, self.routing_cell_aspect, top_lbl.len() as u16)
    }

    fn clear_routing_hitboxes(&mut self) {
        let hb = &mut self.system_eq_hitboxes;
        hb.routing_mode_sys = Rect::default();
        hb.routing_mode_app = Rect::default();
        hb.routing_status_btn = Rect::default();
        hb.routing_device_rows.clear();
        hb.routing_auto_btn = Rect::default();
        hb.routing_refresh_btn = Rect::default();
        hb.routing_advanced_btn = Rect::default();
        hb.routing_details_btn = Rect::default();
        hb.routing_recover_btn = Rect::default();
        hb.routing_choose_output_btn = Rect::default();
        hb.routing_retry_capture_btn = Rect::default();
        hb.routing_use_auto_btn = Rect::default();
        hb.routing_resync_btn = Rect::default();
        hb.routing_pause_btn = Rect::default();
        hb.routing_actions_btn = Rect::default();
        hb.routing_hearing_limit_btn = Rect::default();
        hb.routing_hearing_adjust_btn = Rect::default();
        hb.routing_hearing_lower_btn = Rect::default();
        hb.routing_hearing_card = Rect::default();
    }

    pub(in crate::ui::app) fn render_routing(
        &mut self,
        f: &mut ratatui::Frame,
        layout: RoutingLayout,
    ) {
        // Rebuild every hitbox from scratch so hidden controls never receive clicks.
        self.clear_routing_hitboxes();
        self.system_eq_hitboxes.routing_group = layout.group;

        if layout.variant == Variant::Resize {
            f.render_widget(Paragraph::new("Resize terminal"), layout.group);
            return;
        }

        let limit = self.hearing_safety.config.safe_limit_db;
        let max_y = (limit as f32 + 15.0).max(95.0);
        let top_lbl = format!("{:>3.0}dB", max_y);

        // Read unified immutable snapshots (zero blocking CPAL calls on UI thread).
        let diag = self.streamer.diagnostic_snapshot();
        let snap = self.streamer.engine_snapshot();

        let avail_frames = diag.servo_available_frames;
        let system_wide_active = snap.system_capture_enabled;
        let is_running = snap.is_running;
        let is_paused = snap.is_paused;
        let dsp_load_pct = snap.dsp_load_percent;
        let (peak_l, peak_r, phase_corr) = (
            diag.audio.peak_left_db,
            diag.audio.peak_right_db,
            diag.audio.phase_correlation,
        );

        #[cfg(test)]
        let (out_name, avail_outputs) = if let Some((_, ref o, _, ref a)) = self.routing_device_cache
        {
            (o.clone(), a.clone())
        } else {
            (
                snap.active_output_name.clone(),
                snap.available_outputs.clone(),
            )
        };
        #[cfg(not(test))]
        let (out_name, avail_outputs) = (
            snap.active_output_name.clone(),
            snap.available_outputs.clone(),
        );

        // Determine smooth stability history curve
        let mut smooth_samples: VecDeque<f32> = VecDeque::with_capacity(60);
        let raw_has_audio = self.routing_cushion_history.iter().any(|&v| v > 1.0);
        let mut ema = if is_running && !is_paused {
            98.0f32
        } else {
            0.0f32
        };
        for &c in &self.routing_cushion_history {
            let instant_score = if !is_running || is_paused {
                0.0
            } else if !raw_has_audio {
                100.0
            } else {
                (65.0 + c.clamp(0.0, 100.0) * 0.35).clamp(0.0, 100.0)
            };
            ema = ema * 0.72 + instant_score * 0.28;
            smooth_samples.push_back(ema);
        }
        let avg_smooth = if smooth_samples.is_empty() {
            if is_running && !is_paused {
                100.0
            } else {
                0.0
            }
        } else {
            smooth_samples.iter().sum::<f32>() / smooth_samples.len() as f32
        };

        if layout.variant == Variant::Readings {
            self.render_routing_readings(f, layout.group, &snap);
            return;
        }

        let chip_prof = crate::dsp::hardware_detect::HardwareChipProfile::detect(Some(&out_name));

        // =========================================================================
        // 1. TOP CARD: Audio Path (Clickable Mode Pills + Visual Flow + Status)
        // =========================================================================
        let path_block = Block::default()
            .title(" Audio Path ")
            .borders(Borders::ALL)
            .border_type(BorderType::Rounded)
            .border_style(Style::default().fg(self.theme.border));
        let path_inner = path_block.inner(layout.path);
        f.render_widget(path_block, layout.path);

        let sys_pill = if system_wide_active {
            "▸ [● All System Audio]"
        } else {
            "  [○ All System Audio]"
        };
        let app_pill = if !system_wide_active {
            "▸ [● App Only]"
        } else {
            "  [○ App Only]"
        };
        let (status_pill, status_col) = match snap.phase {
            EnginePhase::Unavailable => ("[ ✕ Unavailable ]", self.theme.error),
            EnginePhase::Recovering { .. } => ("[ ◌ Recovering ]", self.theme.warning),
            EnginePhase::Opening { .. } if !is_running => ("[ ◌ Connecting ]", self.theme.accent),
            EnginePhase::Stopped if !is_running => ("[ ○ Stopped ]", self.theme.text_dim),
            _ if is_paused => ("[ ○ Paused ]", self.theme.warning),
            _ if !is_running => ("[ ◌ Connecting ]", self.theme.warning),
            _ if avail_frames > 64 || snap.direct_player_bypass => {
                ("[ ● Playing ]", self.theme.success)
            }
            _ => ("[ ● Ready ]", self.theme.success),
        };

        let row0_y = path_inner.y;
        let max_x = path_inner.x.saturating_add(path_inner.width);
        let mut rx = path_inner.x;
        let mut row0_spans: Vec<Span> = Vec::new();

        let mode_lbl = if layout.variant == Variant::Stacked {
            ""
        } else {
            "  Mode:  "
        };
        row0_spans.push(Span::styled(
            mode_lbl,
            Style::default().fg(self.theme.text_dim),
        ));
        rx = rx.saturating_add(mode_lbl.chars().count() as u16);

        let sys_w = sys_pill.chars().count() as u16;
        if rx + sys_w <= max_x {
            self.system_eq_hitboxes.routing_mode_sys = Rect::new(rx, row0_y, sys_w, 1);
        }
        row0_spans.push(Span::styled(
            sys_pill,
            if system_wide_active {
                Style::default()
                    .fg(self.theme.success)
                    .add_modifier(Modifier::BOLD)
            } else {
                Style::default().fg(self.theme.text_dim)
            },
        ));
        rx = rx.saturating_add(sys_w);

        row0_spans.push(Span::raw("   "));
        rx = rx.saturating_add(3);

        let app_w = app_pill.chars().count() as u16;
        if rx + app_w <= max_x {
            self.system_eq_hitboxes.routing_mode_app = Rect::new(rx, row0_y, app_w, 1);
        }
        row0_spans.push(Span::styled(
            app_pill,
            if !system_wide_active {
                Style::default()
                    .fg(self.theme.accent)
                    .add_modifier(Modifier::BOLD)
            } else {
                Style::default().fg(self.theme.text_dim)
            },
        ));
        rx = rx.saturating_add(app_w);

        let st_w = status_pill.chars().count() as u16;
        if rx.saturating_add(st_w + 2) <= max_x {
            let gap = max_x.saturating_sub(rx + st_w + 1);
            row0_spans.push(Span::raw(" ".repeat(gap as usize)));
            rx = rx.saturating_add(gap);
            self.system_eq_hitboxes.routing_status_btn = Rect::new(rx, row0_y, st_w, 1);
            row0_spans.push(Span::styled(
                status_pill,
                Style::default().fg(status_col).add_modifier(Modifier::BOLD),
            ));
        }

        let source_label = if system_wide_active {
            "All Apps & Browser"
        } else {
            "Orchestria Player"
        };
        let friendly_out = friendly_device_name(&out_name);
        let row1_spans = if layout.variant == Variant::Stacked {
            vec![Span::styled(
                truncate_text(&friendly_out, path_inner.width as usize),
                Style::default().fg(self.theme.accent),
            )]
        } else {
            vec![
                Span::styled("  Flow:  ", Style::default().fg(self.theme.text_dim)),
                Span::styled(
                    source_label,
                    Style::default()
                        .fg(self.theme.primary)
                        .add_modifier(Modifier::BOLD),
                ),
                Span::styled("  ──►  ", Style::default().fg(self.theme.border)),
                Span::styled(
                    "Orchestria EQ & Sound",
                    Style::default()
                        .fg(self.theme.secondary)
                        .add_modifier(Modifier::BOLD),
                ),
                Span::styled("  ──►  ", Style::default().fg(self.theme.border)),
                Span::styled(
                    truncate_text(
                        &friendly_out,
                        path_inner.width.saturating_sub(54).max(12) as usize,
                    ),
                    Style::default()
                        .fg(self.theme.accent)
                        .add_modifier(Modifier::BOLD),
                ),
            ]
        };

        f.render_widget(
            Paragraph::new(vec![Line::from(row0_spans), Line::from(row1_spans)]),
            path_inner,
        );

        // =========================================================================
        // 2. Speakers & Headphones | Responsiveness & Health
        // =========================================================================
        // --- LEFT CARD: Speakers & Headphones (Individually Clickable Rows) ---
        let dev_block = Block::default()
            .title(" Speakers & Headphones ")
            .borders(Borders::ALL)
            .border_type(BorderType::Rounded)
            .border_style(Style::default().fg(self.theme.border));
        let dev_inner = dev_block.inner(layout.devices);
        f.render_widget(dev_block, layout.devices);

        let mut dev_lines: Vec<Line> = Vec::new();
        dev_lines.push(Line::from(Span::styled(
            "  Click any device to switch sound output:",
            Style::default().fg(self.theme.text_dim),
        )));

        let max_dev_rows = dev_inner.height.saturating_sub(4).clamp(1, 5) as usize;
        let mut devices_to_show: Vec<String> = if avail_outputs.is_empty() {
            vec![out_name.clone()]
        } else {
            avail_outputs.iter().take(max_dev_rows).cloned().collect()
        };
        if layout.variant != Variant::Original && !devices_to_show.contains(&out_name) {
            devices_to_show.pop();
            devices_to_show.insert(0, out_name.clone());
        }

        let dev_name_w = dev_inner.width.saturating_sub(26).clamp(14, 30) as usize;
        for (idx, raw_dev) in devices_to_show.iter().enumerate() {
            let is_active = raw_dev == &out_name || (avail_outputs.is_empty() && idx == 0);
            let y = dev_inner.y.saturating_add(1 + idx as u16);
            if y < dev_inner
                .y
                .saturating_add(dev_inner.height.saturating_sub(2))
            {
                self.system_eq_hitboxes.routing_device_rows.push((
                    raw_dev.clone(),
                    Rect::new(dev_inner.x, y, dev_inner.width, 1),
                ));
            }
            let dev_type = crate::dsp::hardware_detect::HardwareChipProfile::classify_transducer(
                Some(raw_dev),
            );
            let nice_name = friendly_device_name(raw_dev);
            let marker = if is_active { "  ▸ ● " } else { "    ○ " };
            let row_style = if is_active {
                Style::default()
                    .fg(self.theme.accent)
                    .add_modifier(Modifier::BOLD)
            } else {
                Style::default().fg(self.theme.text)
            };
            dev_lines.push(Line::from(vec![
                Span::styled(marker, row_style),
                Span::styled(
                    format!(
                        "{:<width$}",
                        truncate_text(&nice_name, dev_name_w),
                        width = dev_name_w
                    ),
                    row_style,
                ),
                Span::styled(
                    format!("  {}", dev_type.label()),
                    Style::default().fg(self.theme.text_dim),
                ),
            ]));
        }

        let target_before_footer = dev_inner.height.saturating_sub(2) as usize;
        while dev_lines.len() < target_before_footer {
            dev_lines.push(Line::from(""));
        }

        let hw_line = format!(
            "  Active: {} · {}k {}b",
            truncate_text(&chip_prof.vendor, 22),
            chip_prof.max_sample_rate_khz,
            chip_prof.bit_depth
        );
        dev_lines.push(Line::from(Span::styled(
            truncate_text(&hw_line, dev_inner.width as usize),
            Style::default().fg(self.theme.text_dim),
        )));

        let btn_y = dev_inner.y.saturating_add(dev_lines.len() as u16);
        let auto_on = !snap.user_pinned_output;
        let auto_lbl = if auto_on {
            "[ Auto-Pick: ON ]"
        } else {
            "[ Auto-Pick: OFF ]"
        };
        let refresh_lbl = "[ Refresh ]";
        let mut bx = dev_inner.x.saturating_add(2);
        let b_max_x = dev_inner.x.saturating_add(dev_inner.width);
        let auto_w = auto_lbl.chars().count() as u16;
        if btn_y < dev_inner.y.saturating_add(dev_inner.height) && bx + auto_w <= b_max_x {
            self.system_eq_hitboxes.routing_auto_btn = Rect::new(bx, btn_y, auto_w, 1);
        }
        bx = bx.saturating_add(auto_w + 2);
        let ref_w = refresh_lbl.chars().count() as u16;
        if btn_y < dev_inner.y.saturating_add(dev_inner.height) && bx + ref_w <= b_max_x {
            self.system_eq_hitboxes.routing_refresh_btn = Rect::new(bx, btn_y, ref_w, 1);
        }
        dev_lines.push(Line::from(vec![
            Span::raw("  "),
            Span::styled(
                auto_lbl,
                Style::default()
                    .fg(if auto_on {
                        self.theme.success
                    } else {
                        self.theme.text_dim
                    })
                    .add_modifier(Modifier::BOLD),
            ),
            Span::raw("  "),
            Span::styled(
                refresh_lbl,
                Style::default()
                    .fg(self.theme.secondary)
                    .add_modifier(Modifier::BOLD),
            ),
        ]));
        f.render_widget(Paragraph::new(dev_lines), dev_inner);

        // --- RIGHT CARD: Responsiveness & Health (Automatic Buffering + Recovery States) ---
        self.render_health_card(f, layout.health, layout.variant == Variant::Stacked, &snap, &diag);

        // =========================================================================
        // 3. BOTTOM ROW: Dual Smooth Braille Charts
        // =========================================================================
        self.system_eq_hitboxes.routing_hearing_card = layout.level;
        let lvl_w = layout.level_cols as usize;
        let lvl_h = layout.plot_rows as usize;

        if !self.hearing_safety.config.show_digital_view {
            let zone = self.hearing_safety.zone;
            let border_color = match zone {
                HearingLevelZone::TooLoud => self.theme.error,
                HearingLevelZone::GettingLoud => self.theme.warning,
                _ => self.theme.border,
            };
            let limit_pill = format!(" [ ~{} dB Est. ] ", limit);
            let pill_w = limit_pill.chars().count() as u16;
            if layout.level.width > pill_w + 18 {
                let px = layout.level.right().saturating_sub(pill_w + 1);
                self.system_eq_hitboxes.routing_hearing_limit_btn =
                    Rect::new(px, layout.level.y, pill_w, 1);
            }

            let lvl_block = Block::default()
                .title(
                    if layout.variant != Variant::Original && layout.level.width < pill_w + 42 {
                        " Live Sound Level "
                    } else {
                        " Live Sound Level · Listening Estimate "
                    },
                )
                .title_top(
                    Line::from(Span::styled(
                        limit_pill,
                        Style::default()
                            .fg(match zone {
                                HearingLevelZone::TooLoud => self.theme.error,
                                HearingLevelZone::GettingLoud => self.theme.warning,
                                _ => self.theme.accent,
                            })
                            .add_modifier(Modifier::BOLD),
                    ))
                    .right_aligned(),
                )
                .borders(Borders::ALL)
                .border_type(BorderType::Rounded)
                .border_style(Style::default().fg(border_color));
            let lvl_inner = lvl_block.inner(layout.level);
            f.render_widget(lvl_block, layout.level);
            let mid_lbl = format!("{:>3}dB", limit);
            let over_color = if zone == HearingLevelZone::TooLoud {
                self.theme.error
            } else {
                self.theme.warning
            };
            let mut lvl_lines = render_hearing_braille_curve(
                &self.routing_spl_history,
                45.0,
                max_y,
                limit as f32,
                lvl_w,
                lvl_h,
                [top_lbl, mid_lbl, " 45dB".to_string()],
                self.theme.success,
                over_color,
                self.theme.text_dim,
            );

            let dev_key = out_name.clone();
            let cal = self
                .hearing_safety
                .active_calibration(&dev_key, &self.gear_profile);
            let footer_y = lvl_inner.y + lvl_inner.height.saturating_sub(1);
            let adjust_lbl = "[ Adjust Estimate ]";
            let short_adj_lbl = "[ Adjust ]";
            let lower_lbl = "[ Lower volume ]";
            let excess = self.hearing_safety.excess_db();

            let (status_txt, status_col, show_lower) =
                match (zone, self.hearing_safety.smoothed_spl_db) {
                    (HearingLevelZone::TooLoud, Some(spl)) => (
                        format!(
                            "! Loud (~{:.0} dB est.) · -{:.0} dB",
                            spl.round(),
                            excess.ceil().max(1.0)
                        ),
                        self.theme.error,
                        true,
                    ),
                    (HearingLevelZone::GettingLoud, Some(spl)) => (
                        format!("^ Getting Loud (~{:.0} dB est.)", spl.round()),
                        self.theme.warning,
                        excess > 0.5,
                    ),
                    (HearingLevelZone::Safe, Some(spl)) => (
                        if cal.is_calibrated() {
                            format!(
                                "* Advisory ~{:.0} dB est. ({:+.0} dB · {})",
                                spl.round(),
                                cal.personal_offset_db,
                                cal.drive_profile.short_label(),
                            )
                        } else {
                            format!(
                                "* Advisory ~{:.0} dB est. (Uncalibrated · press H)",
                                spl.round(),
                            )
                        },
                        self.theme.success,
                        false,
                    ),
                    _ => (
                        if cal.is_calibrated() {
                            format!(
                                "* Advisory Quiet · cal ({:+.0} dB · {})",
                                cal.personal_offset_db,
                                cal.drive_profile.short_label(),
                            )
                        } else {
                            format!(
                                "* Advisory Quiet · uncal ({} · press H)",
                                cal.drive_profile.short_label(),
                            )
                        },
                        self.theme.text_dim,
                        false,
                    ),
                };

            let inner_w = lvl_inner.width as usize;
            let adj_choice = if show_lower
                && inner_w < status_txt.len() + lower_lbl.len() + adjust_lbl.len() + 6
            {
                short_adj_lbl
            } else {
                adjust_lbl
            };
            let right_w = if show_lower && inner_w > lower_lbl.len() + adj_choice.len() + 18 {
                lower_lbl.len() + 1 + adj_choice.len()
            } else {
                adj_choice.len()
            };
            let left_budget = inner_w.saturating_sub(right_w + 4).max(8);
            let status_txt = if layout.variant != Variant::Original
                && show_lower
                && status_txt.chars().count() > left_budget
            {
                format!(
                    "{} · {:.0} dB",
                    zone.label(),
                    self.hearing_safety.smoothed_spl_db.unwrap_or_default()
                )
            } else {
                status_txt
            };
            let left_str = format!("  {}", truncate_text(&status_txt, left_budget));
            let left_w = left_str.chars().count();
            let gap = inner_w.saturating_sub(left_w + right_w + 1);

            let mut fspans = vec![
                Span::styled(
                    left_str,
                    Style::default().fg(status_col).add_modifier(if show_lower {
                        Modifier::BOLD
                    } else {
                        Modifier::empty()
                    }),
                ),
                Span::raw(" ".repeat(gap)),
            ];
            let mut cur_x = lvl_inner.x + (left_w + gap) as u16;
            if show_lower && inner_w > lower_lbl.len() + adj_choice.len() + 18 {
                self.system_eq_hitboxes.routing_hearing_lower_btn =
                    Rect::new(cur_x, footer_y, lower_lbl.len() as u16, 1);
                fspans.push(Span::styled(
                    lower_lbl,
                    Style::default()
                        .fg(self.theme.accent)
                        .add_modifier(Modifier::BOLD),
                ));
                fspans.push(Span::raw(" "));
                cur_x = cur_x.saturating_add(lower_lbl.len() as u16 + 1);
            }
            self.system_eq_hitboxes.routing_hearing_adjust_btn =
                Rect::new(cur_x, footer_y, adj_choice.len() as u16, 1);
            fspans.push(Span::styled(
                adj_choice,
                Style::default()
                    .fg(self.theme.primary)
                    .add_modifier(Modifier::BOLD),
            ));

            lvl_lines.push(Line::from(fspans));
            f.render_widget(Paragraph::new(lvl_lines), lvl_inner);
        } else {
            let ear_pill = " [ Level Estimate ] ";
            let pill_w = ear_pill.chars().count() as u16;
            if layout.level.width > pill_w + 18 {
                let px = layout.level.right().saturating_sub(pill_w + 1);
                self.system_eq_hitboxes.routing_hearing_limit_btn =
                    Rect::new(px, layout.level.y, pill_w, 1);
            }
            let lvl_block = Block::default()
                .title(
                    if layout.variant != Variant::Original && layout.level.width < pill_w + 30 {
                        " Digital Level "
                    } else {
                        " Live Sound Level · Digital "
                    },
                )
                .title_top(
                    Line::from(Span::styled(
                        ear_pill,
                        Style::default()
                            .fg(self.theme.accent)
                            .add_modifier(Modifier::BOLD),
                    ))
                    .right_aligned(),
                )
                .borders(Borders::ALL)
                .border_type(BorderType::Rounded)
                .border_style(Style::default().fg(self.theme.border));
            let lvl_inner = lvl_block.inner(layout.level);
            f.render_widget(lvl_block, layout.level);
            let mut lvl_lines = render_braille_curve(
                &self.routing_peak_history,
                -48.0,
                0.0,
                lvl_w,
                lvl_h,
                ["Loud ", "Mid  ", "Quiet"],
                self.theme.success,
                self.theme.primary,
                self.theme.text_dim,
                true,
                None,
            );

            let stereo_summary = if peak_l <= -54.0 && peak_r <= -54.0 {
                "Silent · Play music or video to see live sound".to_string()
            } else {
                let bal = if phase_corr >= 0.65 {
                    "Centered"
                } else if phase_corr >= 0.2 {
                    "Wide Stereo"
                } else {
                    "Spacious"
                };
                format!(
                    "Left / Right: {:>4.1} / {:>4.1} dB · {}",
                    peak_l, peak_r, bal
                )
            };
            let zone = self.hearing_safety.zone;
            let (summary, color) = match zone {
                HearingLevelZone::TooLoud | HearingLevelZone::GettingLoud => {
                    let color = if zone == HearingLevelZone::TooLoud {
                        self.theme.error
                    } else {
                        self.theme.warning
                    };
                    (
                        format!("{} (estimate) · {stereo_summary}", zone.label()),
                        color,
                    )
                }
                _ => (stereo_summary, self.theme.text_dim),
            };
            let adj_lbl = "[ Adjust ]";
            let footer_y = lvl_inner.y + lvl_inner.height.saturating_sub(1);
            let inner_w = lvl_inner.width as usize;
            let left_str = format!(
                "  {}",
                truncate_text(&summary, inner_w.saturating_sub(adj_lbl.len() + 4).max(8))
            );
            let gap = inner_w.saturating_sub(left_str.chars().count() + adj_lbl.len() + 1);
            self.system_eq_hitboxes.routing_hearing_adjust_btn = Rect::new(
                lvl_inner.x + (left_str.chars().count() + gap) as u16,
                footer_y,
                adj_lbl.len() as u16,
                1,
            );
            lvl_lines.push(Line::from(vec![
                Span::styled(left_str, Style::default().fg(color)),
                Span::raw(" ".repeat(gap)),
                Span::styled(
                    adj_lbl,
                    Style::default()
                        .fg(self.theme.primary)
                        .add_modifier(Modifier::BOLD),
                ),
            ]));
            f.render_widget(Paragraph::new(lvl_lines), lvl_inner);
        }

        // Right Chart: Playback Smoothness
        let smooth_block = Block::default()
            .title(" Playback Smoothness ")
            .borders(Borders::ALL)
            .border_type(BorderType::Rounded)
            .border_style(Style::default().fg(self.theme.border));
        let smooth_inner = smooth_block.inner(layout.smoothness);
        f.render_widget(smooth_block, layout.smoothness);
        let mut smooth_lines = render_braille_curve(
            &smooth_samples,
            0.0,
            100.0,
            layout.smoothness_cols as usize,
            layout.plot_rows as usize,
            ["100% ", " 50% ", "  0% "],
            self.theme.secondary,
            self.theme.success,
            self.theme.text_dim,
            false,
            Some(50.0),
        );

        let smooth_note = if snap.direct_player_bypass {
            format!(
                "Direct local player · CPU {:.1}% (phys. unmeasured)",
                dsp_load_pct
            )
        } else if !is_running || is_paused {
            format!(
                "{} · SW target {:.1} ms ({}f)",
                if is_paused { "Paused" } else { snap.phase.label() },
                snap.effective_ms,
                format_frames(snap.effective_frames)
            )
        } else {
            format!(
                "Stability: {:.0}% · SW {:.1} ms ({}f) · HW {}",
                avg_smooth.clamp(0.0, 100.0),
                snap.effective_ms,
                format_frames(snap.effective_frames),
                snap.observed_hw_ms
                    .map(|ms| format!("{:.1} ms", ms))
                    .unwrap_or_else(|| "OS".to_string())
            )
        };
        smooth_lines.push(Line::from(vec![
            Span::raw("  "),
            Span::styled(
                truncate_text(&smooth_note, smooth_inner.width.saturating_sub(3) as usize),
                Style::default().fg(self.theme.text_dim),
            ),
        ]));
        f.render_widget(Paragraph::new(smooth_lines), smooth_inner);
    }

    fn render_health_card(
        &mut self,
        f: &mut ratatui::Frame,
        area: Rect,
        stacked: bool,
        snap: &EngineSnapshot,
        diag: &crate::dsp::DiagnosticSnapshot,
    ) {
        let is_unavailable = matches!(snap.phase, EnginePhase::Unavailable);
        let is_recovering = matches!(snap.phase, EnginePhase::Recovering { .. });
        let is_cap_fallback = snap.is_capture_fallback() && !is_unavailable && !is_recovering;

        let (title, border_col) = if is_unavailable {
            (" Audio Output (Unavailable) ", self.theme.error)
        } else if is_recovering {
            (" Audio Output (Recovering) ", self.theme.warning)
        } else if is_cap_fallback {
            (" System Capture Unavailable ", self.theme.warning)
        } else {
            (" Responsiveness & Health ", self.theme.border)
        };

        let health_block = Block::default()
            .title(title)
            .borders(Borders::ALL)
            .border_type(BorderType::Rounded)
            .border_style(Style::default().fg(border_col));
        let inner = health_block.inner(area);
        f.render_widget(health_block, area);

        if inner.width < 12 || inner.height < 3 {
            return;
        }
        let max_w = inner.width.saturating_sub(2) as usize;

        // State 1: Output Unavailable (terminal after bounded budget exhaustion)
        if is_unavailable {
            let err_line = snap
                .actionable_error
                .as_ref()
                .map(|e| e.summary())
                .unwrap_or_else(|| "Audio output device did not start.".to_string());
            let mut lines = vec![
                Line::from(Span::styled(
                    truncate_text(
                        &format!(" ✕ Output unavailable · {}", friendly_device_name(&snap.active_output_name)),
                        max_w,
                    ),
                    Style::default().fg(self.theme.error).add_modifier(Modifier::BOLD),
                )),
                Line::from(Span::styled(
                    format!(" {}", truncate_text(&err_line, max_w.saturating_sub(1))),
                    Style::default().fg(self.theme.text),
                )),
            ];
            let target_rows = inner.height.saturating_sub(2) as usize;
            while lines.len() < target_rows {
                lines.push(Line::from(""));
            }
            lines.truncate(target_rows);

            let row1_y = inner.y.saturating_add(lines.len() as u16);
            let rec_lbl = "[ Recover Audio ]";
            let choose_lbl = "[ Choose Output ]";
            let mut ax = inner.x.saturating_add(1);
            self.system_eq_hitboxes.routing_recover_btn =
                Rect::new(ax, row1_y, rec_lbl.len() as u16, 1);
            ax = ax.saturating_add(rec_lbl.len() as u16 + 2);
            if ax + choose_lbl.len() as u16 <= inner.right() {
                self.system_eq_hitboxes.routing_choose_output_btn =
                    Rect::new(ax, row1_y, choose_lbl.len() as u16, 1);
            }
            lines.push(Line::from(vec![
                Span::raw(" "),
                Span::styled(
                    rec_lbl,
                    Style::default().fg(self.theme.success).add_modifier(Modifier::BOLD),
                ),
                Span::raw("  "),
                Span::styled(
                    choose_lbl,
                    Style::default().fg(self.theme.accent).add_modifier(Modifier::BOLD),
                ),
            ]));

            let row2_y = row1_y.saturating_add(1);
            if row2_y < inner.bottom() {
                let adv_lbl = "[ Advanced ]";
                let det_lbl = "[ Details ]";
                let mut bx = inner.x.saturating_add(1);
                self.system_eq_hitboxes.routing_advanced_btn =
                    Rect::new(bx, row2_y, adv_lbl.len() as u16, 1);
                bx = bx.saturating_add(adv_lbl.len() as u16 + 2);
                if bx + det_lbl.len() as u16 <= inner.right() {
                    self.system_eq_hitboxes.routing_details_btn =
                        Rect::new(bx, row2_y, det_lbl.len() as u16, 1);
                }
                lines.push(Line::from(vec![
                    Span::raw(" "),
                    Span::styled(
                        adv_lbl,
                        Style::default().fg(self.theme.primary).add_modifier(Modifier::BOLD),
                    ),
                    Span::raw("  "),
                    Span::styled(
                        det_lbl,
                        Style::default().fg(self.theme.secondary).add_modifier(Modifier::BOLD),
                    ),
                ]));
            }
            f.render_widget(Paragraph::new(lines), inner);
            return;
        }

        // State 2: Bounded Recovering in progress
        if let EnginePhase::Recovering {
            attempt,
            max_attempts,
            ..
        } = snap.phase
        {
            let secs_left = (snap.recovery_remaining_ms + 999) / 1000;
            let err_short = snap
                .actionable_error
                .as_ref()
                .map(|e| e.message.as_str())
                .unwrap_or("retrying route");
            let mode_str = match snap.policy.mode {
                BufferingMode::Automatic => {
                    format!("Automatic · {}", snap.policy.preference.label())
                }
                BufferingMode::Manual => format!("Manual · {}f", format_frames(snap.policy.manual_frames)),
            };
            let mut lines = vec![
                Line::from(Span::styled(
                    truncate_text(
                        &format!(" {} · {}", friendly_device_name(&snap.active_output_name), mode_str),
                        max_w,
                    ),
                    Style::default().fg(self.theme.text),
                )),
                Line::from(Span::styled(
                    format!(
                        " ◌ Recovering · attempt {} of {} ({}s left)",
                        attempt.max(1),
                        max_attempts,
                        secs_left
                    ),
                    Style::default().fg(self.theme.warning).add_modifier(Modifier::BOLD),
                )),
                Line::from(Span::styled(
                    truncate_text(&format!(" Last error · {}", err_short), max_w),
                    Style::default().fg(self.theme.text_dim),
                )),
            ];
            let target_rows = inner.height.saturating_sub(1) as usize;
            while lines.len() < target_rows {
                lines.push(Line::from(""));
            }
            lines.truncate(target_rows);
            let act_y = inner.y.saturating_add(lines.len() as u16);
            let det_lbl = "[ Details ]";
            let act_lbl = "[ Actions (.) ]";
            let mut ax = inner.x.saturating_add(1);
            self.system_eq_hitboxes.routing_details_btn =
                Rect::new(ax, act_y, det_lbl.len() as u16, 1);
            ax = ax.saturating_add(det_lbl.len() as u16 + 2);
            if ax + act_lbl.len() as u16 <= inner.right() {
                self.system_eq_hitboxes.routing_actions_btn =
                    Rect::new(ax, act_y, act_lbl.len() as u16, 1);
            }
            lines.push(Line::from(vec![
                Span::raw(" "),
                Span::styled(
                    det_lbl,
                    Style::default().fg(self.theme.primary).add_modifier(Modifier::BOLD),
                ),
                Span::raw("  "),
                Span::styled(
                    act_lbl,
                    Style::default().fg(self.theme.secondary).add_modifier(Modifier::BOLD),
                ),
            ]));
            f.render_widget(Paragraph::new(lines), inner);
            return;
        }

        // State 3: System Capture Unavailable (App Only playback still working!)
        if is_cap_fallback {
            let mut lines = vec![
                Line::from(Span::styled(
                    " ▲ App Only playback is working.",
                    Style::default().fg(self.theme.warning).add_modifier(Modifier::BOLD),
                )),
                Line::from(Span::styled(
                    " OS default restored · mute preserved.",
                    Style::default().fg(self.theme.text_dim),
                )),
                Line::from(Span::styled(
                    format!(
                        " Target {} · {:.1} ms",
                        format_frames(snap.effective_frames),
                        snap.effective_ms
                    ),
                    Style::default().fg(self.theme.text),
                )),
            ];
            let target_rows = inner.height.saturating_sub(2) as usize;
            while lines.len() < target_rows {
                lines.push(Line::from(""));
            }
            lines.truncate(target_rows);
            let row1_y = inner.y.saturating_add(lines.len() as u16);
            let retry_lbl = "[ Retry Capture ]";
            let det_lbl = "[ Details ]";
            let mut ax = inner.x.saturating_add(1);
            self.system_eq_hitboxes.routing_retry_capture_btn =
                Rect::new(ax, row1_y, retry_lbl.len() as u16, 1);
            ax = ax.saturating_add(retry_lbl.len() as u16 + 2);
            if ax + det_lbl.len() as u16 <= inner.right() {
                self.system_eq_hitboxes.routing_details_btn =
                    Rect::new(ax, row1_y, det_lbl.len() as u16, 1);
            }
            lines.push(Line::from(vec![
                Span::raw(" "),
                Span::styled(
                    retry_lbl,
                    Style::default().fg(self.theme.success).add_modifier(Modifier::BOLD),
                ),
                Span::raw("  "),
                Span::styled(
                    det_lbl,
                    Style::default().fg(self.theme.primary).add_modifier(Modifier::BOLD),
                ),
            ]));
            let row2_y = row1_y.saturating_add(1);
            if row2_y < inner.bottom() {
                let adv_lbl = "[ Advanced Settings ]";
                let pause_lbl = if snap.is_paused { "[ Resume ]" } else { "[ Pause ]" };
                let mut bx = inner.x.saturating_add(1);
                self.system_eq_hitboxes.routing_advanced_btn =
                    Rect::new(bx, row2_y, adv_lbl.len() as u16, 1);
                bx = bx.saturating_add(adv_lbl.len() as u16 + 2);
                if bx + pause_lbl.len() as u16 <= inner.right() {
                    self.system_eq_hitboxes.routing_pause_btn =
                        Rect::new(bx, row2_y, pause_lbl.len() as u16, 1);
                }
                lines.push(Line::from(vec![
                    Span::raw(" "),
                    Span::styled(
                        adv_lbl,
                        Style::default().fg(self.theme.secondary).add_modifier(Modifier::BOLD),
                    ),
                    Span::raw("  "),
                    Span::styled(
                        pause_lbl,
                        Style::default().fg(self.theme.accent).add_modifier(Modifier::BOLD),
                    ),
                ]));
            }
            f.render_widget(Paragraph::new(lines), inner);
            return;
        }

        // State 4: Normal Healthy / Paused / Connecting card (Wide & Stacked)
        let show_use_auto = snap.is_migrated_manual() && !snap.game_mode_active;
        let buffering_text = if snap.game_mode_active {
            format!(
                "Game Mode override (cap {}f)",
                format_frames(snap.game_mode_cap_frames)
            )
        } else {
            match snap.policy.mode {
                BufferingMode::Automatic => {
                    if snap.at_ceiling_jitter {
                        format!("Automatic · {} (at ceiling)", snap.policy.preference.label())
                    } else if snap.adapted_delta_frames > 0 {
                        format!(
                            "Automatic · {} (+{}f auto)",
                            snap.policy.preference.label(),
                            format_frames(snap.adapted_delta_frames as usize)
                        )
                    } else {
                        format!("Automatic · {}", snap.policy.preference.label())
                    }
                }
                BufferingMode::Manual => {
                    format!("Manual · {}f", format_frames(snap.policy.manual_frames))
                }
            }
        };

        let shown_buf = truncate_text(
            &buffering_text,
            inner
                .width
                .saturating_sub(if show_use_auto { 27 } else { 14 }) as usize,
        );
        let shown_buf_w = shown_buf.chars().count() as u16;
        let mut buf_spans = vec![
            Span::styled(" Buffering   ", Style::default().fg(self.theme.text_dim)),
            Span::styled(
                shown_buf,
                Style::default()
                    .fg(if snap.game_mode_active {
                        self.theme.accent
                    } else {
                        self.theme.text
                    })
                    .add_modifier(Modifier::BOLD),
            ),
        ];
        if show_use_auto {
            let use_auto_lbl = "[ Use Auto ]";
            let ux = inner.x.saturating_add(13 + shown_buf_w + 2);
            if ux + use_auto_lbl.len() as u16 <= inner.right() {
                self.system_eq_hitboxes.routing_use_auto_btn =
                    Rect::new(ux, inner.y, use_auto_lbl.len() as u16, 1);
                buf_spans.push(Span::raw("  "));
                buf_spans.push(Span::styled(
                    use_auto_lbl,
                    Style::default()
                        .fg(self.theme.success)
                        .add_modifier(Modifier::BOLD),
                ));
            }
        }

        let (health_word, health_col): (String, ratatui::style::Color) = if !snap.is_running {
            ("◌ Connecting audio...".to_string(), self.theme.accent)
        } else if snap.is_paused {
            ("○ Paused (Click Resume)".to_string(), self.theme.warning)
        } else if snap.overflows_4s > 0 {
            (
                format!(
                    "▲ Ring overflow: {} drop(s) ({}f)",
                    snap.overflows_4s, diag.frames_dropped
                ),
                self.theme.warning,
            )
        } else if !snap.ipc_ok {
            (
                "▲ IPC unavailable (Local playback OK)".to_string(),
                self.theme.warning,
            )
        } else if snap.at_ceiling_jitter {
            (
                "▲ Jitter at ceiling · press D for Details".to_string(),
                self.theme.warning,
            )
        } else if snap.underruns_10s >= 3 {
            (
                format!("▲ {} hiccups in 10s · press D for Details", snap.underruns_10s),
                self.theme.warning,
            )
        } else {
            ("● Smooth".to_string(), self.theme.success)
        };

        let target_text = if snap.direct_player_bypass {
            "Direct local player (bypasses ring)".to_string()
        } else {
            let hw_part = if snap.observed_hw_frames > 0 {
                format!("HW {}f", format_frames(snap.observed_hw_frames))
            } else {
                "HW OS-managed".to_string()
            };
            format!(
                "{:.1} ms · {}f ({})",
                snap.effective_ms,
                format_frames(snap.effective_frames),
                hw_part
            )
        };

        let khz_str = format!("{:.1}", snap.output_sample_rate as f32 / 1000.0);
        let khz_clean = khz_str.trim_end_matches(".0");
        let ch_lbl = if snap.channels <= 2 { "Stereo" } else { "Multi" };
        let format_text = format!("{} kHz · {} · {}", khz_clean, ch_lbl, snap.resampling_label());
        let cpu_text = if diag.callback.total_calls > 0 {
            format!(
                "{:.1}% (p99 {:.0}us · {} miss)",
                snap.dsp_load_percent, snap.callback_p99_us, snap.callback_misses
            )
        } else {
            format!("{:.1}%", snap.dsp_load_percent)
        };

        let mut health_lines: Vec<Line> = vec![
            Line::from(buf_spans),
            Line::from(vec![
                Span::styled(" Health      ", Style::default().fg(self.theme.text_dim)),
                Span::styled(
                    truncate_text(&health_word, inner.width.saturating_sub(14) as usize),
                    Style::default().fg(health_col).add_modifier(Modifier::BOLD),
                ),
            ]),
            Line::from(vec![
                Span::styled(" Target      ", Style::default().fg(self.theme.text_dim)),
                Span::styled(
                    truncate_text(&target_text, inner.width.saturating_sub(14) as usize),
                    Style::default().fg(self.theme.secondary),
                ),
            ]),
        ];

        if stacked {
            // 6 interior rows in Stacked mode: combine Format & CPU on 1 compact row.
            health_lines.push(Line::from(vec![
                Span::styled(" Format/CPU  ", Style::default().fg(self.theme.text_dim)),
                Span::styled(
                    truncate_text(
                        &format!("{} · {:.1}%", format_text, snap.dsp_load_percent),
                        inner.width.saturating_sub(14) as usize,
                    ),
                    Style::default().fg(self.theme.text),
                ),
            ]));
        } else {
            health_lines.push(Line::from(vec![
                Span::styled(" Format      ", Style::default().fg(self.theme.text_dim)),
                Span::styled(
                    truncate_text(&format_text, inner.width.saturating_sub(14) as usize),
                    Style::default().fg(self.theme.text),
                ),
            ]));
            health_lines.push(Line::from(vec![
                Span::styled(" CPU         ", Style::default().fg(self.theme.text_dim)),
                Span::styled(
                    truncate_text(&cpu_text, inner.width.saturating_sub(14) as usize),
                    Style::default().fg(self.theme.text_dim),
                ),
            ]));
        }

        // Action bar: wrap below 48 inner columns so every action stays visible down to HEALTH_MIN=41.
        let adv_lbl = "[ Advanced Settings ]";
        let resync_lbl = "[ Re-Sync ]";
        let pause_lbl = if snap.is_paused {
            "[ Resume ]"
        } else {
            "[ Pause ]"
        };
        let det_lbl = "[ Details ]";
        let wrap_actions = inner.width < 48;
        let footer_rows = if wrap_actions { 2usize } else { 1usize };
        let body_budget = (inner.height as usize).saturating_sub(footer_rows);

        while health_lines.len() < body_budget {
            health_lines.push(Line::from(""));
        }
        health_lines.truncate(body_budget);

        let row1_y = inner.y.saturating_add(health_lines.len() as u16);
        let mut ax = inner.x.saturating_add(1);
        let a_max = inner.right();
        let adv_w = adv_lbl.len() as u16;
        if row1_y < inner.bottom() && ax + adv_w <= a_max {
            self.system_eq_hitboxes.routing_advanced_btn = Rect::new(ax, row1_y, adv_w, 1);
        }
        ax = ax.saturating_add(adv_w + 1);
        let rs_w = resync_lbl.len() as u16;
        if row1_y < inner.bottom() && ax + rs_w <= a_max {
            self.system_eq_hitboxes.routing_resync_btn = Rect::new(ax, row1_y, rs_w, 1);
        }
        ax = ax.saturating_add(rs_w + 1);

        if !wrap_actions {
            let pa_w = pause_lbl.len() as u16;
            if row1_y < inner.bottom() && ax + pa_w <= a_max {
                self.system_eq_hitboxes.routing_pause_btn = Rect::new(ax, row1_y, pa_w, 1);
            }
            health_lines.push(Line::from(vec![
                Span::raw(" "),
                Span::styled(
                    adv_lbl,
                    Style::default()
                        .fg(self.theme.primary)
                        .add_modifier(Modifier::BOLD),
                ),
                Span::raw(" "),
                Span::styled(
                    resync_lbl,
                    Style::default()
                        .fg(self.theme.secondary)
                        .add_modifier(Modifier::BOLD),
                ),
                Span::raw(" "),
                Span::styled(
                    pause_lbl,
                    Style::default()
                        .fg(if snap.is_paused {
                            self.theme.success
                        } else {
                            self.theme.accent
                        })
                        .add_modifier(Modifier::BOLD),
                ),
            ]));
        } else {
            health_lines.push(Line::from(vec![
                Span::raw(" "),
                Span::styled(
                    adv_lbl,
                    Style::default()
                        .fg(self.theme.primary)
                        .add_modifier(Modifier::BOLD),
                ),
                Span::raw(" "),
                Span::styled(
                    resync_lbl,
                    Style::default()
                        .fg(self.theme.secondary)
                        .add_modifier(Modifier::BOLD),
                ),
            ]));
            let row2_y = row1_y.saturating_add(1);
            if row2_y < inner.bottom() {
                let mut bx = inner.x.saturating_add(1);
                let pa_w = pause_lbl.len() as u16;
                if bx + pa_w <= a_max {
                    self.system_eq_hitboxes.routing_pause_btn = Rect::new(bx, row2_y, pa_w, 1);
                }
                bx = bx.saturating_add(pa_w + 1);
                let det_w = det_lbl.len() as u16;
                if bx + det_w <= a_max {
                    self.system_eq_hitboxes.routing_details_btn = Rect::new(bx, row2_y, det_w, 1);
                }
                health_lines.push(Line::from(vec![
                    Span::raw(" "),
                    Span::styled(
                        pause_lbl,
                        Style::default()
                            .fg(if snap.is_paused {
                                self.theme.success
                            } else {
                                self.theme.accent
                            })
                            .add_modifier(Modifier::BOLD),
                    ),
                    Span::raw(" "),
                    Span::styled(
                        det_lbl,
                        Style::default()
                            .fg(self.theme.text_dim)
                            .add_modifier(Modifier::BOLD),
                    ),
                ]));
            }
        }

        f.render_widget(Paragraph::new(health_lines), inner);
    }

    /// Compact `Readings` card (`28×8` minimum): preserves hearing warning priority,
    /// one-line device/health status, effective buffer + CPU, and `[ Actions (.) ]`.
    fn render_routing_readings(
        &mut self,
        f: &mut ratatui::Frame,
        area: Rect,
        snap: &EngineSnapshot,
    ) {
        let block = Block::default()
            .title(" Audio Output ")
            .borders(Borders::ALL)
            .border_type(BorderType::Rounded)
            .border_style(Style::default().fg(self.theme.border));
        let inner = block.inner(area);
        f.render_widget(block, area);
        if inner.width < 10 || inner.height < 4 {
            return;
        }

        let zone = self.hearing_safety.zone;
        let zone_col = match zone {
            HearingLevelZone::TooLoud => self.theme.error,
            HearingLevelZone::GettingLoud => self.theme.warning,
            HearingLevelZone::Safe => self.theme.success,
            _ => self.theme.text_dim,
        };
        let hearing_line = if self.hearing_safety.config.show_digital_view {
            let peak = self.routing_peak_history.back().copied().unwrap_or(-60.0);
            if matches!(
                zone,
                HearingLevelZone::TooLoud | HearingLevelZone::GettingLoud
            ) {
                format!("! {} · {:.0} dBFS", zone.label(), peak)
            } else {
                format!("* Digital {:.1} dBFS", peak)
            }
        } else if let Some(spl) = self.hearing_safety.smoothed_spl_db {
            format!("* {} ~{:.0} dB est.", zone.label(), spl.round())
        } else {
            format!("* {}", zone.label())
        };

        let (short_health, health_col) = match snap.phase {
            EnginePhase::Unavailable => ("✕ Unavailable", self.theme.error),
            EnginePhase::Recovering { .. } => ("◌ Recovering", self.theme.warning),
            _ if snap.is_paused => ("○ Paused", self.theme.warning),
            _ if !snap.is_running => ("◌ Connecting", self.theme.accent),
            _ if snap.at_ceiling_jitter => ("▲ Jitter", self.theme.warning),
            _ => ("● Smooth", self.theme.success),
        };
        let dev_short = friendly_device_name(&snap.active_output_name);
        let status_line = format!(
            "{} · {}",
            truncate_text(&dev_short, inner.width.saturating_sub(14).max(6) as usize),
            short_health
        );

        let buf_prefix = match snap.policy.mode {
            BufferingMode::Automatic => "Auto",
            BufferingMode::Manual => "Man",
        };
        let metric_line = if matches!(snap.phase, EnginePhase::Unavailable) {
            snap.actionable_error
                .as_ref()
                .map(|e| e.message.clone())
                .unwrap_or_else(|| "Output unavailable".to_string())
        } else {
            format!(
                "{} {:.1} ms · {:.1}% CPU",
                buf_prefix, snap.effective_ms, snap.dsp_load_percent
            )
        };

        let actions = "[ Actions (.) ]";
        let adjust = "[ Adjust ]";
        let action_row = inner.height.saturating_sub(1).min(3);
        let row_y = inner.y.saturating_add(action_row);
        self.system_eq_hitboxes.routing_actions_btn =
            Rect::new(inner.x, row_y, (actions.len() as u16).min(inner.width), 1);

        let show_adjust = inner.width >= (actions.len() + 1 + adjust.len()) as u16;
        let action_line = if show_adjust {
            self.system_eq_hitboxes.routing_hearing_adjust_btn = Rect::new(
                inner.x.saturating_add(actions.len() as u16 + 1),
                row_y,
                adjust.len() as u16,
                1,
            );
            Line::from(vec![
                Span::styled(
                    actions,
                    Style::default()
                        .fg(self.theme.primary)
                        .add_modifier(Modifier::BOLD),
                ),
                Span::raw(" "),
                Span::styled(
                    adjust,
                    Style::default()
                        .fg(self.theme.secondary)
                        .add_modifier(Modifier::BOLD),
                ),
            ])
        } else {
            Line::styled(
                actions,
                Style::default()
                    .fg(self.theme.primary)
                    .add_modifier(Modifier::BOLD),
            )
        };

        let mut lines = vec![
            Line::styled(
                truncate_text(&hearing_line, inner.width as usize),
                Style::default().fg(zone_col).add_modifier(Modifier::BOLD),
            ),
            Line::styled(
                truncate_text(&status_line, inner.width as usize),
                Style::default().fg(health_col),
            ),
            Line::styled(
                truncate_text(&metric_line, inner.width as usize),
                Style::default().fg(self.theme.text_dim),
            ),
        ];
        lines.push(action_line);
        f.render_widget(Paragraph::new(lines), inner);
    }
}
