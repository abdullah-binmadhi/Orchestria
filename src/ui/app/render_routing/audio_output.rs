//! Panel renderer for Tab [3] Audio Output (path, devices, health & smoothness telemetry).

use std::collections::VecDeque;
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, BorderType, Borders, Paragraph};

use crate::dsp::hearing_safety::HearingLevelZone;
use crate::dsp::streamer::{AudioStreamer, SyncMode};
use crate::ui::layout_settings::LayoutPreference;

use super::super::render_header::{friendly_device_name, truncate_text};
use super::super::App;
use super::curves::{render_braille_curve, render_hearing_braille_curve};
use super::layout::{RoutingLayout, Variant};

impl App {
    /// Samples instantaneous stereo peak, buffer cushion %, and PLL drift into 60-point rolling history rings.
    pub fn record_routing_telemetry_sample(&mut self) {
        let snap = self.streamer.telemetry_snapshot();
        let peak_db = snap.peak_left_db.max(snap.peak_right_db).clamp(-60.0, 0.0);
        let (_, pll_opt) = self.streamer.telemetry();
        let target_frames = self.streamer.sync_mode.target_frames();
        let (avail, target, drift) = pll_opt.unwrap_or((0, target_frames, 0.0));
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
        let dev_name = self.active_routing_device_name();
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

    pub(in crate::ui::app) fn render_routing(
        &mut self,
        f: &mut ratatui::Frame,
        layout: RoutingLayout,
    ) {
        let limit = self.hearing_safety.config.safe_limit_db;
        let max_y = (limit as f32 + 15.0).max(95.0);
        let top_lbl = format!("{:>3.0}dB", max_y);
        self.system_eq_hitboxes.routing_group = layout.group;
        if layout.variant == Variant::Resize {
            f.render_widget(Paragraph::new("Resize terminal"), layout.group);
            return;
        }

        // Unified timestamped diagnostic snapshot
        let diag = self.streamer.diagnostic_snapshot();
        let sample_rate_hz = self.streamer.active_sample_rate().max(8000.0);
        let avail_frames = diag.servo_available_frames;
        let system_wide_active = self.streamer.is_input_capture_enabled();
        let is_running = self.streamer.is_running.load(Ordering::SeqCst);
        let is_paused = self.streamer.is_paused();
        let dsp_load_pct = self.streamer.dsp_load_percent();
        let (peak_l, peak_r, phase_corr) = (
            diag.audio.peak_left_db,
            diag.audio.peak_right_db,
            diag.audio.phase_correlation,
        );

        let needs_refresh = self
            .routing_device_cache
            .as_ref()
            .map(|(t, _, _, _)| t.elapsed() >= Duration::from_secs(3))
            .unwrap_or(true);
        if needs_refresh {
            let out_n = self.streamer.active_output_name();
            let os_def = self.streamer.live_os_default_output_name();
            let avail = AudioStreamer::available_output_names();
            self.routing_device_cache = Some((Instant::now(), out_n, os_def, avail));
        }
        let (out_name, _os_default_out, avail_outputs) = self
            .routing_device_cache
            .as_ref()
            .map(|(_, o, d, a)| (o.clone(), d.clone(), a.clone()))
            .unwrap_or_default();
        let recent_underruns = self.streamer.recent_underruns_10s();
        let recent_overflows = self.streamer.recent_overflow_events();
        let health_label_buf: String;
        let (health_word, health_col) = if !is_running {
            ("◌ Reconnecting audio...", self.theme.warning)
        } else if is_paused {
            ("○ Paused (Click Resume to play)", self.theme.warning)
        } else if recent_overflows > 0 {
            health_label_buf = format!(
                "▲ Ring overflow: {} drop(s) in last 4s ({} frames total)",
                recent_overflows, diag.frames_dropped
            );
            (health_label_buf.as_str(), self.theme.warning)
        } else if !diag.ipc_listener_ok {
            health_label_buf = "▲ IPC listener unavailable (Local playback OK)".to_string();
            (health_label_buf.as_str(), self.theme.warning)
        } else if recent_underruns >= 3 {
            if let Some(smoother) = self.streamer.sync_mode.next_smoother() {
                health_label_buf =
                    format!("▲ Occasional hiccups — try {}", smoother.friendly_label());
                (health_label_buf.as_str(), self.theme.warning)
            } else {
                (
                    "▲ Occasional hiccups — try Re-Sync Audio",
                    self.theme.warning,
                )
            }
        } else if matches!(
            self.streamer.health_state(),
            crate::dsp::streamer::AudioHealthState::SmoothExtraCushion
        ) {
            ("● Smooth (Auto-Cushion Active)", self.theme.success)
        } else {
            ("● Smooth & Stable", self.theme.success)
        };

        // Convert cushion history into a smooth, non-spiky playback stability percentage (0..100%)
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
            self.render_routing_readings(
                f,
                layout.group,
                &out_name,
                Span::styled(health_word, Style::default().fg(health_col)),
                avg_smooth,
            );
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
        let (status_pill, status_col) = if !is_running {
            ("[ ◌ Reconnecting ]", self.theme.warning)
        } else if is_paused {
            ("[ ○ Paused ]", self.theme.warning)
        } else if avail_frames > 64 || self.streamer.player.is_playing() {
            ("[ ● Playing Smoothly ]", self.theme.success)
        } else {
            ("[ ● Ready ]", self.theme.success)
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

        // Pad to place Hardware line + Action buttons neatly at the bottom of the card
        let target_before_footer = dev_inner.height.saturating_sub(2) as usize;
        while dev_lines.len() < target_before_footer {
            dev_lines.push(Line::from(""));
        }

        // Clean hardware summary line
        let hw_line = format!(
            "  Active Hardware: {} · {} kHz {}-bit",
            truncate_text(&chip_prof.vendor, 22),
            chip_prof.max_sample_rate_khz,
            chip_prof.bit_depth
        );
        dev_lines.push(Line::from(Span::styled(
            truncate_text(&hw_line, dev_inner.width as usize),
            Style::default().fg(self.theme.text_dim),
        )));

        // Action pills: [ Auto-Pick Best: ON/OFF ]  [ Refresh Devices ]
        let btn_y = dev_inner.y.saturating_add(dev_lines.len() as u16);
        let auto_on = !self.streamer.user_pinned_output;
        let auto_lbl = if auto_on {
            "[ Auto-Pick Best: ON ]"
        } else {
            "[ Auto-Pick Best: OFF ]"
        };
        let refresh_lbl = "[ Refresh Devices ]";
        let mut bx = dev_inner.x.saturating_add(2);
        let b_max_x = dev_inner.x.saturating_add(dev_inner.width);
        let auto_w = auto_lbl.chars().count() as u16;
        if btn_y < dev_inner.y.saturating_add(dev_inner.height) && bx + auto_w <= b_max_x {
            self.system_eq_hitboxes.routing_auto_btn = Rect::new(bx, btn_y, auto_w, 1);
        }
        bx = bx.saturating_add(auto_w + 3);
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
            Span::raw("   "),
            Span::styled(
                refresh_lbl,
                Style::default()
                    .fg(self.theme.secondary)
                    .add_modifier(Modifier::BOLD),
            ),
        ]));
        f.render_widget(Paragraph::new(dev_lines), dev_inner);

        // --- RIGHT CARD: Responsiveness & Health (4 Plain-English Delay Presets) ---
        let health_block = Block::default()
            .title(" Responsiveness & Health ")
            .borders(Borders::ALL)
            .border_type(BorderType::Rounded)
            .border_style(Style::default().fg(self.theme.border));
        let health_inner = health_block.inner(layout.health);
        f.render_widget(health_block, layout.health);

        let total_ms = diag.latency.total_buffer_target_ms;
        let speed_presets: [(SyncMode, &str, &str, &str); 4] = [
            (
                SyncMode::Extreme,
                "Instant",
                "5 ms",
                "Best for fast competitive gaming",
            ),
            (
                SyncMode::Ultra,
                "Fast",
                "11 ms",
                "Great for gaming & watching videos",
            ),
            (
                SyncMode::Balanced,
                "Balanced",
                "21 ms",
                "Recommended for everyday music & apps",
            ),
            (
                SyncMode::Stable,
                "Extra Smooth",
                "43 ms",
                "Best for Bluetooth & zero crackles",
            ),
        ];
        let compact_pills = health_inner.width < 56;
        let pill_y = health_inner.y.saturating_add(1);
        let mut px = health_inner.x.saturating_add(2);
        let p_max_x = health_inner.x.saturating_add(health_inner.width);
        let mut preset_spans: Vec<Span> = vec![Span::raw("  ")];
        let mut active_desc = (
            "21 ms target".to_string(),
            "Recommended for everyday music & apps",
        );

        for (idx, (mode, full_lbl, ms_lbl, desc)) in speed_presets.iter().enumerate() {
            let is_act = self.streamer.sync_mode == *mode;
            if is_act {
                let latency_lbl = if is_running && !is_paused && total_ms > 0.0 {
                    format!("~{:.0} ms target (phys. unmeasured)", total_ms)
                } else {
                    format!("{} target", ms_lbl)
                };
                active_desc = (latency_lbl, desc);
            }
            let short = if compact_pills && *full_lbl == "Extra Smooth" {
                "Smooth"
            } else {
                full_lbl
            };
            let pill = if is_act {
                format!("▸[{}]", short)
            } else {
                format!("[{}]", short)
            };
            let pw = pill.chars().count() as u16;
            if pill_y < health_inner.y.saturating_add(health_inner.height) && px + pw <= p_max_x {
                self.system_eq_hitboxes.routing_sync_btns[idx] = Rect::new(px, pill_y, pw, 1);
            }
            let style = if is_act {
                Style::default()
                    .fg(self.theme.accent)
                    .add_modifier(Modifier::BOLD)
            } else {
                Style::default().fg(self.theme.text_dim)
            };
            preset_spans.push(Span::styled(pill, style));
            px = px.saturating_add(pw);
            if idx < 3 {
                preset_spans.push(Span::raw(" "));
                px = px.saturating_add(1);
            }
        }

        let khz_str = format!("{:.1}", sample_rate_hz / 1000.0);
        let khz_clean = khz_str.trim_end_matches(".0");
        let quality_word = if self.streamer.is_game_mode_enabled() {
            format!("{} kHz · Fast Low-Delay Mode", khz_clean)
        } else {
            format!("{} kHz · High-Precision Sound", khz_clean)
        };

        let cpu_bars = ((dsp_load_pct / 10.0).round() as usize)
            .clamp(usize::from(is_running && !is_paused), 10);
        let cpu_bar_str = format!("{}{}", "▰".repeat(cpu_bars), "▱".repeat(10 - cpu_bars));
        let cpu_word = if diag.callback.total_calls > 0 {
            format!(
                "p99 {:.0}us · max {:.0}us · {} miss",
                diag.callback.p99_us, diag.callback.max_us, diag.callback.missed_deadlines
            )
        } else if dsp_load_pct < 3.0 {
            "Very Light".to_string()
        } else if dsp_load_pct < 12.0 {
            "Light".to_string()
        } else {
            "Moderate".to_string()
        };

        let mut health_lines: Vec<Line> = vec![
            Line::from(Span::styled(
                "  Audio Delay Preset (Click to choose):",
                Style::default().fg(self.theme.text_dim),
            )),
            Line::from(preset_spans),
            Line::from(Span::styled(
                format!(
                    "  {} · {}",
                    active_desc.0,
                    truncate_text(
                        active_desc.1,
                        health_inner.width.saturating_sub(12) as usize
                    )
                ),
                Style::default().fg(self.theme.secondary),
            )),
            Line::from(""),
            Line::from(vec![
                Span::styled("  Health  : ", Style::default().fg(self.theme.text_dim)),
                Span::styled(
                    truncate_text(health_word, health_inner.width.saturating_sub(13) as usize),
                    Style::default().fg(health_col).add_modifier(Modifier::BOLD),
                ),
            ]),
            Line::from(vec![
                Span::styled("  Quality : ", Style::default().fg(self.theme.text_dim)),
                Span::styled(quality_word, Style::default().fg(self.theme.text)),
            ]),
            Line::from(vec![
                Span::styled("  CPU Use : ", Style::default().fg(self.theme.text_dim)),
                Span::styled(cpu_bar_str, Style::default().fg(self.theme.success)),
                Span::styled(
                    format!("  {:.1}% ({})", dsp_load_pct, cpu_word),
                    Style::default().fg(self.theme.text_dim),
                ),
            ]),
        ];

        let target_h_footer = health_inner.height.saturating_sub(1) as usize;
        if layout.variant == Variant::Stacked {
            // Keep the health status and both actions in the six interior rows.
            health_lines.remove(3);
            health_lines.truncate(target_h_footer);
        }
        while health_lines.len() < target_h_footer {
            health_lines.push(Line::from(""));
        }

        // Action pills: [ Re-Sync Audio ]  [ Pause / Resume ]
        let act_y = health_inner.y.saturating_add(health_lines.len() as u16);
        let resync_lbl = "[ Re-Sync Audio ]";
        let pause_lbl = if is_paused { "[ Resume ]" } else { "[ Pause ]" };
        let mut ax = health_inner.x.saturating_add(2);
        let a_max_x = health_inner.x.saturating_add(health_inner.width);
        let rsw = resync_lbl.chars().count() as u16;
        if act_y < health_inner.y.saturating_add(health_inner.height) && ax + rsw <= a_max_x {
            self.system_eq_hitboxes.routing_resync_btn = Rect::new(ax, act_y, rsw, 1);
        }
        ax = ax.saturating_add(rsw + 3);
        let paw = pause_lbl.chars().count() as u16;
        if act_y < health_inner.y.saturating_add(health_inner.height) && ax + paw <= a_max_x {
            self.system_eq_hitboxes.routing_pause_btn = Rect::new(ax, act_y, paw, 1);
        }
        health_lines.push(Line::from(vec![
            Span::raw("  "),
            Span::styled(
                resync_lbl,
                Style::default()
                    .fg(self.theme.primary)
                    .add_modifier(Modifier::BOLD),
            ),
            Span::raw("   "),
            Span::styled(
                pause_lbl,
                Style::default()
                    .fg(if is_paused {
                        self.theme.success
                    } else {
                        self.theme.accent
                    })
                    .add_modifier(Modifier::BOLD),
            ),
        ]));
        f.render_widget(Paragraph::new(health_lines), health_inner);

        // =========================================================================
        // 3. BOTTOM ROW: Dual Smooth Braille Charts (Zero Bottom Keybind Clutter!)
        // =========================================================================
        // Left Chart: Live Sound Level · Hearing Safety (or classic Digital dB view)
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

            let dev_key = self.active_routing_device_name();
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
            // Classic Digital dB view (opt-in toggle)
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
            // Digital peaks and estimated listening level use different scales.
            // Keep the hearing warning explicit even when the graph shows peaks.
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

        // Right Chart: Playback Smoothness (Smooth Braille stability curve)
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

        let smooth_note = if !is_running || is_paused {
            format!("Paused · Target Delay: {:.0} ms", total_ms)
        } else {
            format!(
                "Stability: {:.0}% Smooth · Delay: {:.0} ms ({})",
                avg_smooth.clamp(0.0, 100.0),
                total_ms,
                active_desc.0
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

    fn render_routing_readings(
        &mut self,
        f: &mut ratatui::Frame,
        area: Rect,
        output: &str,
        health: Span<'_>,
        smoothness: f32,
    ) {
        let block = Block::default()
            .title(" Audio Output ")
            .borders(Borders::ALL)
            .border_type(BorderType::Rounded)
            .border_style(Style::default().fg(self.theme.border));
        let inner = block.inner(area);
        f.render_widget(block, area);
        let mode = if self.streamer.is_input_capture_enabled() {
            "All System Audio"
        } else {
            "App Only"
        };
        let zone = self.hearing_safety.zone;
        let color = match zone {
            HearingLevelZone::TooLoud => self.theme.error,
            HearingLevelZone::GettingLoud => self.theme.warning,
            _ => self.theme.text,
        };
        let reading = if self.hearing_safety.config.show_digital_view {
            let peak = self.routing_peak_history.back().copied().unwrap_or(-60.0);
            if matches!(
                zone,
                HearingLevelZone::TooLoud | HearingLevelZone::GettingLoud
            ) {
                format!("{} · {:.1} dBFS", zone.label(), peak)
            } else {
                format!("Digital {:.1} dBFS", peak)
            }
        } else if let Some(spl) = self.hearing_safety.smoothed_spl_db {
            format!("{} · ~{:.0} dB est.", zone.label(), spl)
        } else {
            zone.label().to_string()
        };
        let actions = "[ Actions (.) ]";
        let adjust = "[ Adjust ]";
        let row = inner.y + 5;
        let hb = &mut self.system_eq_hitboxes;
        hb.routing_actions_btn = Rect::new(inner.x, row, actions.len() as u16, 1);
        hb.routing_hearing_adjust_btn = Rect::new(
            inner.x + actions.len() as u16 + 1,
            row,
            adjust.len() as u16,
            1,
        );
        let lines = vec![
            Line::from(format!(
                "{} · {}",
                mode,
                self.streamer.sync_mode.friendly_label()
            )),
            Line::from(truncate_text(
                &friendly_device_name(output),
                inner.width as usize,
            )),
            Line::from(health),
            Line::styled(reading, Style::default().fg(color)),
            Line::from(format!("Smoothness {:.0}%", smoothness)),
            Line::styled(
                format!("{} {}", actions, adjust),
                Style::default().fg(self.theme.primary),
            ),
        ];
        f.render_widget(Paragraph::new(lines), inner);
    }
}
