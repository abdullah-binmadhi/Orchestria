//! Rendering for Audio Output routing telemetry, AutoEQ browser, and presets browser.

use std::collections::VecDeque;
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

use ratatui::layout::{Constraint, Direction, Layout, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, BorderType, Borders, List, ListItem, Paragraph};

use crate::dsp::streamer::{AudioStreamer, SyncMode};

use super::render_header::{friendly_device_name, truncate_text};
use super::{App, FREQS_10_BAND};

impl App {
    /// Samples instantaneous stereo peak, buffer cushion %, and PLL drift into 60-point rolling history rings.
    pub fn record_routing_telemetry_sample(&mut self) {
        let snap = self.streamer.telemetry_snapshot();
        let peak_db = snap
            .peak_left_db
            .max(snap.peak_right_db)
            .clamp(-60.0, 0.0);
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
        let allow_cross_tab = !(self.active_mode == crate::ui::mode_modal::WorkstationMode::SystemEq
            && self.active_tab == 2);
        let notice = self
            .hearing_safety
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

    pub(super) fn render_routing(&mut self, f: &mut ratatui::Frame, area: Rect) {
        let mid_h = if area.height >= 26 { 12 } else { 10 };
        let v_chunks = Layout::default()
            .direction(Direction::Vertical)
            .constraints([
                Constraint::Length(4),     // Tier 1: Audio Path (mode pills + flow + live status)
                Constraint::Length(mid_h), // Tier 2: Speakers & Headphones | Responsiveness & Health
                Constraint::Min(6),        // Tier 3: Live Sound Level | Playback Smoothness (Braille)
            ])
            .split(area);

        // Live telemetry snapshot
        let sample_rate_hz = self.streamer.active_sample_rate().max(8000.0);
        let (_, pll_opt) = self.streamer.telemetry();
        let target_frames = self.streamer.sync_mode.target_frames();
        let (avail_frames, target_pll, _drift_ppm) = pll_opt.unwrap_or((0, target_frames, 0.0));
        let (_, _, _total_ms, _, _underruns) = self.streamer.effective_latency_breakdown();
        let system_wide_active = self.streamer.is_input_capture_enabled();
        let is_running = self.streamer.is_running.load(Ordering::SeqCst);
        let is_paused = self.streamer.is_paused();
        let dsp_load_pct = self.streamer.dsp_load_percent();
        let chip_prof = self.streamer.hardware_chip_profile();

        let snap = self.streamer.telemetry_snapshot();
        let (peak_l, peak_r, phase_corr) = (
            snap.peak_left_db,
            snap.peak_right_db,
            snap.phase_correlation,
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

        // =========================================================================
        // 1. TOP CARD: Audio Path (Clickable Mode Pills + Visual Flow + Status)
        // =========================================================================
        let path_block = Block::default()
            .title(" Audio Path ")
            .borders(Borders::ALL)
            .border_type(BorderType::Rounded)
            .border_style(Style::default().fg(self.theme.border));
        let path_inner = path_block.inner(v_chunks[0]);
        f.render_widget(path_block, v_chunks[0]);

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

        let mode_lbl = "  Mode:  ";
        row0_spans.push(Span::styled(mode_lbl, Style::default().fg(self.theme.text_dim)));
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
        let row1_spans = vec![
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
                truncate_text(&friendly_out, path_inner.width.saturating_sub(54).max(12) as usize),
                Style::default()
                    .fg(self.theme.accent)
                    .add_modifier(Modifier::BOLD),
            ),
        ];

        f.render_widget(
            Paragraph::new(vec![Line::from(row0_spans), Line::from(row1_spans)]),
            path_inner,
        );

        // =========================================================================
        // 2. MIDDLE ROW: Speakers & Headphones (52%) | Responsiveness & Health (48%)
        // =========================================================================
        let mid_chunks = Layout::default()
            .direction(Direction::Horizontal)
            .constraints([Constraint::Percentage(52), Constraint::Percentage(48)])
            .split(v_chunks[1]);

        // --- LEFT CARD: Speakers & Headphones (Individually Clickable Rows) ---
        let dev_block = Block::default()
            .title(" Speakers & Headphones ")
            .borders(Borders::ALL)
            .border_type(BorderType::Rounded)
            .border_style(Style::default().fg(self.theme.border));
        let dev_inner = dev_block.inner(mid_chunks[0]);
        f.render_widget(dev_block, mid_chunks[0]);

        self.system_eq_hitboxes.routing_device_rows.clear();
        let mut dev_lines: Vec<Line> = Vec::new();
        dev_lines.push(Line::from(Span::styled(
            "  Click any device to switch sound output:",
            Style::default().fg(self.theme.text_dim),
        )));

        let max_dev_rows = dev_inner.height.saturating_sub(4).clamp(1, 5) as usize;
        let devices_to_show: Vec<String> = if avail_outputs.is_empty() {
            vec![out_name.clone()]
        } else {
            avail_outputs.iter().take(max_dev_rows).cloned().collect()
        };

        let dev_name_w = dev_inner.width.saturating_sub(26).clamp(14, 30) as usize;
        for (idx, raw_dev) in devices_to_show.iter().enumerate() {
            let is_active = raw_dev == &out_name || (avail_outputs.is_empty() && idx == 0);
            let y = dev_inner.y.saturating_add(1 + idx as u16);
            if y < dev_inner.y.saturating_add(dev_inner.height.saturating_sub(2)) {
                self.system_eq_hitboxes.routing_device_rows.push((
                    raw_dev.clone(),
                    Rect::new(dev_inner.x, y, dev_inner.width, 1),
                ));
            }
            let dev_type =
                crate::dsp::hardware_detect::HardwareChipProfile::classify_transducer(Some(raw_dev));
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
                    format!("{:<width$}", truncate_text(&nice_name, dev_name_w), width = dev_name_w),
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
                    .fg(if auto_on { self.theme.success } else { self.theme.text_dim })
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
        let health_inner = health_block.inner(mid_chunks[1]);
        f.render_widget(health_block, mid_chunks[1]);

        let (hw_ms, ring_ms, total_ms, _hw_frames, _underruns_total) =
            self.streamer.effective_latency_breakdown();
        let recent_underruns = self.streamer.recent_underruns_10s();
        let speed_presets: [(SyncMode, &str, &str, &str); 4] = [
            (SyncMode::Extreme, "Instant", "5 ms", "Best for fast competitive gaming"),
            (SyncMode::Ultra, "Fast", "11 ms", "Great for gaming & watching videos"),
            (SyncMode::Balanced, "Balanced", "21 ms", "Recommended for everyday music & apps"),
            (SyncMode::Stable, "Extra Smooth", "43 ms", "Best for Bluetooth & zero crackles"),
        ];
        let compact_pills = health_inner.width < 56;
        let pill_y = health_inner.y.saturating_add(1);
        let mut px = health_inner.x.saturating_add(2);
        let p_max_x = health_inner.x.saturating_add(health_inner.width);
        let mut preset_spans: Vec<Span> = vec![Span::raw("  ")];
        let mut active_desc = ("21 ms target".to_string(), "Recommended for everyday music & apps");

        for (idx, (mode, full_lbl, ms_lbl, desc)) in speed_presets.iter().enumerate() {
            let is_act = self.streamer.sync_mode == *mode;
            if is_act {
                let latency_lbl = if is_running && !is_paused && (hw_ms + ring_ms) > 0.0 {
                    format!("~{:.0} ms live", total_ms)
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
            } else {
                self.system_eq_hitboxes.routing_sync_btns[idx] = Rect::default();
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

        let health_label_buf: String;
        let (health_word, health_col) = if !is_running {
            ("◌ Reconnecting audio...", self.theme.warning)
        } else if is_paused {
            ("○ Paused (Click Resume to play)", self.theme.warning)
        } else if recent_underruns >= 3 {
            if let Some(smoother) = self.streamer.sync_mode.next_smoother() {
                health_label_buf = format!("▲ Occasional hiccups — try {}", smoother.friendly_label());
                (health_label_buf.as_str(), self.theme.warning)
            } else {
                ("▲ Occasional hiccups — try Re-Sync Audio", self.theme.warning)
            }
        } else if matches!(
            self.streamer.health_state(),
            crate::dsp::streamer::AudioHealthState::SmoothExtraCushion
        ) {
            ("● Smooth (Auto-Cushion Active)", self.theme.success)
        } else {
            ("● Smooth & Stable", self.theme.success)
        };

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
        let cpu_word = if dsp_load_pct < 3.0 {
            "Very Light"
        } else if dsp_load_pct < 12.0 {
            "Light"
        } else {
            "Moderate"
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
                    truncate_text(active_desc.1, health_inner.width.saturating_sub(12) as usize)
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
                    .fg(if is_paused { self.theme.success } else { self.theme.accent })
                    .add_modifier(Modifier::BOLD),
            ),
        ]));
        f.render_widget(Paragraph::new(health_lines), health_inner);

        // =========================================================================
        // 3. BOTTOM ROW: Dual Smooth Braille Charts (Zero Bottom Keybind Clutter!)
        // =========================================================================
        let chart_chunks = Layout::default()
            .direction(Direction::Horizontal)
            .constraints([Constraint::Percentage(50), Constraint::Percentage(50)])
            .split(v_chunks[2]);

        // Left Chart: Live Sound Level · Hearing Safety (or classic Digital dB view)
        self.system_eq_hitboxes.routing_hearing_card = chart_chunks[0];
        self.system_eq_hitboxes.routing_hearing_limit_btn = Rect::default();
        self.system_eq_hitboxes.routing_hearing_adjust_btn = Rect::default();
        self.system_eq_hitboxes.routing_hearing_lower_btn = Rect::default();

        if !self.hearing_safety.config.show_digital_view {
            use crate::dsp::hearing_safety::HearingLevelZone;

            let limit = self.hearing_safety.config.safe_limit_db;
            let zone = self.hearing_safety.zone;
            let border_color = match zone {
                HearingLevelZone::TooLoud => self.theme.error,
                HearingLevelZone::GettingLoud => self.theme.warning,
                _ => self.theme.border,
            };
            let limit_pill = format!(" [ {} dB Limit ] ", limit);
            let pill_w = limit_pill.chars().count() as u16;
            if chart_chunks[0].width > pill_w + 18 {
                let px = chart_chunks[0].x + chart_chunks[0].width.saturating_sub(pill_w + 1);
                self.system_eq_hitboxes.routing_hearing_limit_btn =
                    Rect::new(px, chart_chunks[0].y, pill_w, 1);
            }

            let lvl_block = Block::default()
                .title(" Live Sound Level · Hearing Safety ")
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
            let lvl_inner = lvl_block.inner(chart_chunks[0]);
            f.render_widget(lvl_block, chart_chunks[0]);

            let lvl_h = lvl_inner.height.saturating_sub(1).max(2) as usize;
            let lvl_w = lvl_inner.width.saturating_sub(9).clamp(12, 64) as usize;
            let max_y = (limit as f32 + 15.0).max(95.0);
            let top_lbl = format!("{:>3.0}dB", max_y);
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
            let adjust_lbl = "[ Adjust Safety ]";
            let short_adj_lbl = "[ Adjust ]";
            let lower_lbl = "[ Lower to Safe ]";
            let excess = self.hearing_safety.excess_db();

            let (status_txt, status_col, show_lower) = match (zone, self.hearing_safety.smoothed_spl_db) {
                (HearingLevelZone::TooLoud, Some(spl)) => (
                    format!("! Too Loud (~{:.0} dB) · -{:.0} dB", spl.round(), excess.ceil().max(1.0)),
                    self.theme.error,
                    true,
                ),
                (HearingLevelZone::GettingLoud, Some(spl)) => (
                    format!("^ Getting Loud (~{:.0} dB)", spl.round()),
                    self.theme.warning,
                    excess > 0.5,
                ),
                (HearingLevelZone::Safe, Some(spl)) => (
                    format!("* Safe (~{:.0} dB) · {}", spl.round(), cal.drive_profile.short_label()),
                    self.theme.success,
                    false,
                ),
                _ => (
                    "* Quiet · Play music to check ear safety".to_string(),
                    self.theme.text_dim,
                    false,
                ),
            };

            let inner_w = lvl_inner.width as usize;
            let adj_choice = if show_lower && inner_w < status_txt.len() + lower_lbl.len() + adjust_lbl.len() + 6 {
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
            let left_str = format!("  {}", truncate_text(&status_txt, left_budget));
            let left_w = left_str.chars().count();
            let gap = inner_w.saturating_sub(left_w + right_w + 1);

            let mut fspans = vec![
                Span::styled(left_str, Style::default().fg(status_col).add_modifier(if show_lower { Modifier::BOLD } else { Modifier::empty() })),
                Span::raw(" ".repeat(gap)),
            ];
            let mut cur_x = lvl_inner.x + (left_w + gap) as u16;
            if show_lower && inner_w > lower_lbl.len() + adj_choice.len() + 18 {
                self.system_eq_hitboxes.routing_hearing_lower_btn =
                    Rect::new(cur_x, footer_y, lower_lbl.len() as u16, 1);
                fspans.push(Span::styled(
                    lower_lbl,
                    Style::default().fg(self.theme.accent).add_modifier(Modifier::BOLD),
                ));
                fspans.push(Span::raw(" "));
                cur_x = cur_x.saturating_add(lower_lbl.len() as u16 + 1);
            }
            self.system_eq_hitboxes.routing_hearing_adjust_btn =
                Rect::new(cur_x, footer_y, adj_choice.len() as u16, 1);
            fspans.push(Span::styled(
                adj_choice,
                Style::default().fg(self.theme.primary).add_modifier(Modifier::BOLD),
            ));

            lvl_lines.push(Line::from(fspans));
            f.render_widget(Paragraph::new(lvl_lines), lvl_inner);
        } else {
            // Classic Digital dB view (opt-in toggle)
            let ear_pill = " [ Ear Safety ] ";
            let pill_w = ear_pill.chars().count() as u16;
            if chart_chunks[0].width > pill_w + 18 {
                let px = chart_chunks[0].x + chart_chunks[0].width.saturating_sub(pill_w + 1);
                self.system_eq_hitboxes.routing_hearing_limit_btn =
                    Rect::new(px, chart_chunks[0].y, pill_w, 1);
            }
            let lvl_block = Block::default()
                .title(" Live Sound Level · Digital ")
                .title_top(
                    Line::from(Span::styled(
                        ear_pill,
                        Style::default().fg(self.theme.accent).add_modifier(Modifier::BOLD),
                    ))
                    .right_aligned(),
                )
                .borders(Borders::ALL)
                .border_type(BorderType::Rounded)
                .border_style(Style::default().fg(self.theme.border));
            let lvl_inner = lvl_block.inner(chart_chunks[0]);
            f.render_widget(lvl_block, chart_chunks[0]);

            let lvl_h = lvl_inner.height.saturating_sub(1).max(2) as usize;
            let lvl_w = lvl_inner.width.saturating_sub(9).clamp(12, 64) as usize;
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
                format!("Left / Right: {:>4.1} / {:>4.1} dB · {}", peak_l, peak_r, bal)
            };
            let adj_lbl = "[ Adjust ]";
            let footer_y = lvl_inner.y + lvl_inner.height.saturating_sub(1);
            let inner_w = lvl_inner.width as usize;
            let left_str = format!("  {}", truncate_text(&stereo_summary, inner_w.saturating_sub(adj_lbl.len() + 4).max(8)));
            let gap = inner_w.saturating_sub(left_str.chars().count() + adj_lbl.len() + 1);
            self.system_eq_hitboxes.routing_hearing_adjust_btn = Rect::new(
                lvl_inner.x + (left_str.chars().count() + gap) as u16,
                footer_y,
                adj_lbl.len() as u16,
                1,
            );
            lvl_lines.push(Line::from(vec![
                Span::styled(left_str, Style::default().fg(self.theme.text_dim)),
                Span::raw(" ".repeat(gap)),
                Span::styled(adj_lbl, Style::default().fg(self.theme.primary).add_modifier(Modifier::BOLD)),
            ]));
            f.render_widget(Paragraph::new(lvl_lines), lvl_inner);
        }

        // Right Chart: Playback Smoothness (Smooth Braille stability curve)
        let smooth_block = Block::default()
            .title(" Playback Smoothness ")
            .borders(Borders::ALL)
            .border_type(BorderType::Rounded)
            .border_style(Style::default().fg(self.theme.border));
        let smooth_inner = smooth_block.inner(chart_chunks[1]);
        f.render_widget(smooth_block, chart_chunks[1]);

        let smooth_h = smooth_inner.height.saturating_sub(1).max(2) as usize;
        let smooth_w = smooth_inner.width.saturating_sub(9).clamp(12, 64) as usize;
        // Convert cushion history into a smooth, non-spiky playback stability percentage (0..100%)
        let mut smooth_samples: VecDeque<f32> = VecDeque::with_capacity(60);
        let raw_has_audio = self.routing_cushion_history.iter().any(|&v| v > 1.0);
        let mut ema = if is_running && !is_paused { 98.0f32 } else { 0.0f32 };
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
        let mut smooth_lines = render_braille_curve(
            &smooth_samples,
            0.0,
            100.0,
            smooth_w,
            smooth_h,
            ["100% ", " 50% ", "  0% "],
            self.theme.secondary,
            self.theme.success,
            self.theme.text_dim,
            false,
            Some(50.0),
        );

        let avg_smooth = if smooth_samples.is_empty() {
            if is_running && !is_paused { 100.0 } else { 0.0 }
        } else {
            smooth_samples.iter().sum::<f32>() / smooth_samples.len() as f32
        };
        let smooth_note = if !is_running || is_paused {
            format!("Paused · Target Delay: {:.0} ms", total_ms)
        } else {
            format!(
                "Stability: {:.0}% Smooth · Delay: {:.0} ms ({})",
                avg_smooth.clamp(0.0, 100.0),
                total_ms.max(target_pll as f32 * 1000.0 / sample_rate_hz),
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

    pub(super) fn render_autoeq_browser(&mut self, f: &mut ratatui::Frame, area: Rect) {
        let v_chunks = Layout::default()
            .direction(Direction::Vertical)
            .constraints([Constraint::Length(3), Constraint::Min(0)])
            .split(area);

        // Top Banner: Intuitive Active Gear Dropdown + Calibrate New Button
        let block = Block::default()
            .borders(Borders::ALL)
            .border_type(BorderType::Rounded)
            .title(" [4] PRESETS & GEAR ")
            .border_style(Style::default().fg(self.theme.primary));
        let inner = block.inner(v_chunks[0]);
        f.render_widget(block, v_chunks[0]);

        let prefix = " ACTIVE GEAR: ";
        let arrow = if self.gear_dropdown_open { "▴" } else { "▾" };
        let new_lbl = "[ + Calibrate New (G) ]";
        let max_pill_w = inner
            .width
            .saturating_sub((prefix.chars().count() + new_lbl.chars().count() + 4) as u16)
            .max(18) as usize;
        let short_meta = format!(
            "{} · {}",
            self.gear_profile.form_factor_label(),
            self.gear_profile.tonal_label()
        );
        let full_pill_text = format!(" {} ({}) {} ", self.gear_profile.name, short_meta, arrow);
        let pill_text = if full_pill_text.chars().count() > max_pill_w {
            let cut: String = self
                .gear_profile
                .name
                .chars()
                .take(max_pill_w.saturating_sub(6))
                .collect();
            format!(" {}... {} ", cut, arrow)
        } else {
            full_pill_text
        };
        let pill_display = format!("[{}]", pill_text.trim());

        let px = inner.x + prefix.chars().count() as u16;
        let pw = pill_display.chars().count() as u16;
        self.system_eq_hitboxes.autoeq_gear_btn = Rect::new(px, inner.y, pw, 1);

        let nx = (px + pw + 2).min(inner.x + inner.width.saturating_sub(new_lbl.chars().count() as u16));
        let nw = new_lbl.chars().count() as u16;
        self.system_eq_hitboxes.autoeq_gear_new_btn = if nx + nw <= inner.x + inner.width {
            Rect::new(nx, inner.y, nw, 1)
        } else {
            Rect::default()
        };

        let banner_line = Line::from(vec![
            Span::styled(
                prefix,
                Style::default()
                    .fg(self.theme.secondary)
                    .add_modifier(Modifier::BOLD),
            ),
            Span::styled(
                pill_display,
                Style::default()
                    .fg(self.theme.accent)
                    .add_modifier(Modifier::BOLD),
            ),
            Span::raw("  "),
            Span::styled(
                new_lbl,
                Style::default()
                    .fg(self.theme.warning)
                    .add_modifier(Modifier::BOLD),
            ),
        ]);
        f.render_widget(Paragraph::new(banner_line), inner);

        // Unified Presets Browser
        self.render_autoeq_presets_browser(f, v_chunks[1]);

        // Render saved-gear dropdown overlay on top when open
        if self.gear_dropdown_open {
            self.render_gear_dropdown(f, area);
        } else {
            self.system_eq_hitboxes.gear_dropdown_area = Rect::default();
            self.system_eq_hitboxes.gear_dropdown_rows.clear();
            self.system_eq_hitboxes.gear_dropdown_new_row = Rect::default();
        }
    }

    fn render_gear_dropdown(&mut self, f: &mut ratatui::Frame, tab_area: Rect) {
        self.system_eq_hitboxes.gear_dropdown_rows.clear();
        self.system_eq_hitboxes.gear_dropdown_new_row = Rect::default();

        let anchor = self.system_eq_hitboxes.autoeq_gear_btn;
        let max_rows = (tab_area.height.saturating_sub(7) as usize).clamp(3, 10);
        let visible_gears = self.gear_library.gears.len().min(max_rows);
        let popup_w = tab_area.width.saturating_sub(4).clamp(50, 68);
        let popup_h = (visible_gears as u16) + 4; // border(2) + sep(1) + "+ Calibrate New"(1)
        let popup_x = anchor
            .x
            .min(tab_area.x + tab_area.width.saturating_sub(popup_w));
        let popup_y = (anchor.y + 2).min(tab_area.y + tab_area.height.saturating_sub(popup_h));
        let popup = Rect::new(popup_x, popup_y, popup_w, popup_h);
        self.system_eq_hitboxes.gear_dropdown_area = popup;

        f.render_widget(ratatui::widgets::Clear, popup);
        let block = Block::default()
            .title(" Saved Audio Gear ")
            .borders(Borders::ALL)
            .border_type(BorderType::Rounded)
            .border_style(Style::default().fg(self.theme.accent));
        let inner = block.inner(popup);
        f.render_widget(block, popup);

        let mut y = inner.y;
        let active_id = self.gear_library.active_gear_id.as_deref().unwrap_or("");
        for (idx, gear) in self.gear_library.gears.iter().take(max_rows).enumerate() {
            if y >= inner.y + inner.height.saturating_sub(2) {
                break;
            }
            let is_active = gear.id == active_id;
            let is_sel = idx == self.gear_dropdown_idx;
            let row_w = inner.width;
            let del_w = 5u16; // "[Del]"
            let edit_w = 6u16; // "[Edit]"
            let actions_start = inner.x + row_w.saturating_sub(edit_w + 1 + del_w + 1);
            let edit_rect = Rect::new(actions_start, y, edit_w, 1);
            let del_rect = Rect::new(actions_start + edit_w + 1, y, del_w, 1);
            let sel_rect = Rect::new(inner.x, y, actions_start.saturating_sub(inner.x), 1);
            self.system_eq_hitboxes
                .gear_dropdown_rows
                .push((gear.id.clone(), sel_rect, edit_rect, del_rect));

            let marker = if is_active { "● " } else { "  " };
            let ptr = if is_sel { "▸" } else { " " };
            let name_w = (sel_rect.width as usize).saturating_sub(22).clamp(10, 26);
            let meta = format!("{} · {}", gear.form_factor_label(), gear.tonal_label());
            let name_style = if is_sel {
                Style::default()
                    .fg(self.theme.accent)
                    .add_modifier(Modifier::BOLD)
            } else if is_active {
                Style::default()
                    .fg(self.theme.success)
                    .add_modifier(Modifier::BOLD)
            } else {
                Style::default().fg(self.theme.text)
            };
            let line = Line::from(vec![
                Span::styled(ptr, name_style),
                Span::styled(marker, Style::default().fg(self.theme.success)),
                Span::styled(
                    format!("{:<width$}", truncate_text(&gear.name, name_w), width = name_w),
                    name_style,
                ),
                Span::styled(
                    format!(" {}", truncate_text(&meta, 18)),
                    Style::default().fg(self.theme.text_dim),
                ),
            ]);
            f.render_widget(Paragraph::new(line), sel_rect);
            f.render_widget(
                Paragraph::new(Span::styled("[Edit]", Style::default().fg(self.theme.primary))),
                edit_rect,
            );
            f.render_widget(
                Paragraph::new(Span::styled("[Del]", Style::default().fg(self.theme.error))),
                del_rect,
            );
            y += 1;
        }

        // Divider + "+ Calibrate New Gear" footer row
        if y < inner.y + inner.height {
            let sep = "─".repeat(inner.width as usize);
            f.render_widget(
                Paragraph::new(Span::styled(sep, Style::default().fg(self.theme.border))),
                Rect::new(inner.x, y, inner.width, 1),
            );
            y += 1;
        }
        if y < inner.y + inner.height {
            let new_rect = Rect::new(inner.x, y, inner.width, 1);
            self.system_eq_hitboxes.gear_dropdown_new_row = new_rect;
            f.render_widget(
                Paragraph::new(Span::styled(
                    "  + Calibrate New Gear  (Enter select · E edit · D del · Esc close)",
                    Style::default().fg(self.theme.warning),
                )),
                new_rect,
            );
        }
    }

    fn render_autoeq_presets_browser(&mut self, f: &mut ratatui::Frame, area: Rect) {
        let block = Block::default()
            .title(format!(" AUDIOPHILE MOOD & MASTERING PRESETS ({}) [Tab: Headphone DB | G: Acoustic Gear Wizard] ", self.mastering_presets.len()))
            .borders(Borders::ALL)
            .border_style(Style::default().fg(self.theme.border));
        let inner = block.inner(area);
        f.render_widget(block, area);

        let h_chunks = Layout::default()
            .direction(Direction::Horizontal)
            .constraints([Constraint::Percentage(42), Constraint::Percentage(58)])
            .split(inner);

        // LEFT PANE: 20 Presets List
        let list_block = Block::default()
            .title(format!(" PRESET LIBRARY ({}) [Up/Down: Select | Enter: Apply] ", self.mastering_presets.len()))
            .borders(Borders::ALL)
            .border_style(Style::default().fg(self.theme.border));
        let list_inner = list_block.inner(h_chunks[0]);
        self.system_eq_hitboxes.autoeq_preset_list = list_inner;
        f.render_widget(list_block, h_chunks[0]);

        let col_w = h_chunks[0].width as usize;
        let items: Vec<ListItem> = self
            .mastering_presets
            .iter()
            .enumerate()
            .map(|(i, p)| {
                let is_sel = i == self.selected_mastering_preset_idx;
                let is_act = i == self.active_mastering_preset_idx;
                let sel_marker = if is_sel { "▸" } else { " " };
                let act_marker = if is_act { "[●]" } else { "   " };
                let clean_name = p.name.trim_start_matches(|c: char| c.is_ascii_digit() || c == '.' || c == ' ');
                let clean_chars: Vec<char> = clean_name.chars().collect();
                let max_name_len = col_w.saturating_sub(10);
                let display_name = if clean_chars.len() > max_name_len && max_name_len > 3 {
                    let prefix: String = clean_chars.into_iter().take(max_name_len - 2).collect();
                    format!("{}..", prefix)
                } else {
                    clean_name.to_string()
                };
                let text = format!("{} {} {:>2}. {}", sel_marker, act_marker, i + 1, display_name);
                let style = if is_sel {
                    Style::default().fg(self.theme.accent).add_modifier(Modifier::BOLD)
                } else if is_act {
                    Style::default().fg(self.theme.success).add_modifier(Modifier::BOLD)
                } else {
                    Style::default().fg(self.theme.text)
                };
                ListItem::new(text).style(style)
            })
            .collect();

        let list = List::new(items)
            .highlight_style(Style::default().fg(self.theme.accent).add_modifier(Modifier::BOLD))
            .highlight_symbol("");

        self.mastering_preset_list_state.select(Some(self.selected_mastering_preset_idx));
        f.render_stateful_widget(list, list_inner, &mut self.mastering_preset_list_state);

        // RIGHT COLUMN: Traditional Frequency Response Plot (Top) and DSP Rack + Gear Profiling (Bottom)
        let right_chunks = Layout::default()
            .direction(Direction::Vertical)
            .constraints([Constraint::Percentage(52), Constraint::Percentage(48)])
            .split(h_chunks[1]);

        let sel_preset = &self.mastering_presets[self.selected_mastering_preset_idx];

        // TOP RIGHT: Traditional 2D Frequency Response Cartesian Plot
        let eq_block = Block::default()
            .title(" EQ Frequency Curve ")
            .borders(Borders::ALL)
            .border_style(Style::default().fg(self.theme.border));
        self.system_eq_hitboxes.autoeq_graph_area = right_chunks[0];
        let eq_inner = eq_block.inner(right_chunks[0]);
        f.render_widget(eq_block, right_chunks[0]);

        // Evaluate 10-band peaking filters across 20Hz - 20kHz
        let eval_10_band = |freq: f32| -> f32 {
            let mut sum_db = 0.0f32;
            for (band_idx, &f0) in FREQS_10_BAND.iter().enumerate() {
                let g = sel_preset.eq_10_band[band_idx];
                if g.abs() > 0.01 {
                    let octaves = (freq / f0).log2().abs();
                    let bw = 1.0 / 1.414;
                    if octaves < bw * 2.5 {
                        sum_db += g * (-(octaves * octaves) / (2.0 * (bw * 0.5) * (bw * 0.5))).exp();
                    }
                }
            }
            sum_db
        };

        let total_w = eq_inner.width as usize;
        let total_h = eq_inner.height as usize;
        let axis_w = 7;
        let graph_w = total_w.saturating_sub(axis_w).max(10);
        let graph_h = total_h.saturating_sub(4).max(4);

        let mut freqs: Vec<f32> = Vec::with_capacity(graph_w);
        for col in 0..graph_w {
            let ratio = if graph_w > 1 { col as f32 / (graph_w - 1) as f32 } else { 0.5 };
            freqs.push(20.0 * (1000.0_f32).powf(ratio));
        }
        let sub_w = graph_w * 2;
        let sub_h = graph_h * 4;
        let min_db = -12.0f32;
        let max_db = 12.0f32;

        let mut sub_ys = Vec::with_capacity(sub_w);
        let mut sub_gains = Vec::with_capacity(sub_w);
        for sx in 0..sub_w {
            let ratio = if sub_w > 1 { sx as f32 / (sub_w - 1) as f32 } else { 0.5 };
            let f = 20.0 * (1000.0_f32).powf(ratio);
            let g = eval_10_band(f).clamp(min_db, max_db);
            let sy = ((max_db - g) / (max_db - min_db) * (sub_h - 1) as f32).round() as i32;
            let clamped_sy = sy.clamp(0, (sub_h - 1) as i32) as usize;
            sub_ys.push(clamped_sy);
            sub_gains.push(g);
        }

        // 2x4 Braille Dot Matrix Canvas
        let mut cell_masks = vec![vec![0u8; graph_w]; graph_h];
        let mut cell_gains = vec![vec![0.0f32; graph_w]; graph_h];

        let set_dot = |masks: &mut Vec<Vec<u8>>, gains: &mut Vec<Vec<f32>>, x: usize, y: usize, gain: f32| {
            let col = x / 2;
            let row = y / 4;
            let sub_col = x % 2;
            let sub_row = y % 4;
            if col < graph_w && row < graph_h {
                let bit = match (sub_col, sub_row) {
                    (0, 0) => 0x01,
                    (0, 1) => 0x02,
                    (0, 2) => 0x04,
                    (0, 3) => 0x40,
                    (1, 0) => 0x08,
                    (1, 1) => 0x10,
                    (1, 2) => 0x20,
                    (1, 3) => 0x80,
                    _ => 0,
                };
                masks[row][col] |= bit;
                gains[row][col] = gain;
            }
        };

        // Plot continuous vector line with vertical interpolation
        for sx in 0..sub_w {
            let curr_y = sub_ys[sx];
            let curr_g = sub_gains[sx];
            if sx == 0 {
                set_dot(&mut cell_masks, &mut cell_gains, sx, curr_y, curr_g);
            } else {
                let prev_y = sub_ys[sx - 1];
                let y_start = prev_y.min(curr_y);
                let y_end = prev_y.max(curr_y);
                for y in y_start..=y_end {
                    let col_idx = if (y as i32 - prev_y as i32).abs() < (y as i32 - curr_y as i32).abs() {
                        sx - 1
                    } else {
                        sx
                    };
                    set_dot(&mut cell_masks, &mut cell_gains, col_idx, y, curr_g);
                }
            }
        }

        let mut plot_lines = Vec::new();

        // 1. Header Line showing selected preset clean name and gain values
        let clean_preset_name = sel_preset.name.trim_start_matches(|c: char| c.is_ascii_digit() || c == '.' || c == ' ');
        let full_header_text = format!("Profile: {} | Target: {}", clean_preset_name, sel_preset.target);
        let avail_w = eq_inner.width.saturating_sub(2) as usize;

        if full_header_text.chars().count() + 2 <= avail_w {
            plot_lines.push(Line::from(vec![
                Span::styled(" Profile: ", Style::default().fg(self.theme.secondary).add_modifier(Modifier::BOLD)),
                Span::styled(clean_preset_name, Style::default().fg(self.theme.primary).add_modifier(Modifier::BOLD)),
                Span::styled(" | Target: ", Style::default().fg(self.theme.secondary).add_modifier(Modifier::BOLD)),
                Span::styled(sel_preset.target.as_ref(), Style::default().fg(self.theme.accent)),
            ]));
        } else {
            // Stock market running tape ticker
            let now_ms = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_millis() as u64)
                .unwrap_or(0);
            let tape_content = format!("Profile: {}   |   Target: {}    +++    ", clean_preset_name, sel_preset.target);
            let chars: Vec<char> = tape_content.chars().collect();
            let tape_len = chars.len();
            let window_w = avail_w.saturating_sub(10).max(10);
            let step = (now_ms / 200) as usize;
            let offset = step % tape_len;
            let mut window = String::with_capacity(window_w);
            for i in 0..window_w {
                window.push(chars[(offset + i) % tape_len]);
            }
            plot_lines.push(Line::from(vec![
                Span::styled(" [TAPE] ", Style::default().fg(self.theme.warning).add_modifier(Modifier::BOLD)),
                Span::styled(window, Style::default().fg(self.theme.primary).add_modifier(Modifier::BOLD)),
            ]));
        }

        let zero_r = ((max_db - 0.0) / (max_db - min_db) * (graph_h - 1) as f32).round() as usize;

        // 2. Multi-Row Cartesian Graph with Braille Vector Line
        for r in 0..graph_h {
            let db_val = max_db - (r as f32 / (graph_h - 1) as f32) * (max_db - min_db);
            let label = if (db_val - 12.0).abs() < 1.0 {
                "+12dB|"
            } else if (db_val - 6.0).abs() < 1.0 {
                " +6dB|"
            } else if db_val.abs() < 1.0 {
                "  0dB|"
            } else if (db_val - (-6.0)).abs() < 1.0 {
                " -6dB|"
            } else if (db_val - (-12.0)).abs() < 1.0 {
                "-12dB|"
            } else {
                "     |"
            };

            let mut spans = vec![Span::styled(label, Style::default().fg(self.theme.text_dim))];

            for c in 0..graph_w {
                let mask = cell_masks[r][c];
                if mask > 0 {
                    let ch = char::from_u32(0x2800 + mask as u32).unwrap_or('·');
                    let g = cell_gains[r][c];
                    let style = if g > 0.05 {
                        Style::default().fg(self.theme.primary).add_modifier(Modifier::BOLD)
                    } else if g < -0.05 {
                        Style::default().fg(self.theme.accent).add_modifier(Modifier::BOLD)
                    } else {
                        Style::default().fg(self.theme.secondary)
                    };
                    spans.push(Span::styled(ch.to_string(), style));
                } else if r == zero_r {
                    spans.push(Span::styled("·", Style::default().fg(self.theme.surface)));
                } else {
                    spans.push(Span::styled(" ", Style::default()));
                }
            }
            plot_lines.push(Line::from(spans));
        }

        // 3. Frequency X-axis line: +──────────────
        let axis_chars = vec!['─'; graph_w];
        let mut spans_axis = vec![Span::styled("     +", Style::default().fg(self.theme.text_dim))];
        let axis_str: String = axis_chars.into_iter().collect();
        spans_axis.push(Span::styled(axis_str, Style::default().fg(self.theme.text_dim)));
        plot_lines.push(Line::from(spans_axis));

        // 4. Logarithmic frequency text markers
        let markers: [(f32, &str); 10] = [
            (20.0, "20Hz"),
            (50.0, "50"),
            (100.0, "100"),
            (250.0, "250"),
            (500.0, "500"),
            (1000.0, "1kHz"),
            (2000.0, "2k"),
            (4000.0, "4k"),
            (8000.0, "8k"),
            (20000.0, "20kHz"),
        ];

        let mut label_chars = vec![' '; graph_w];
        let mut last_end = 0;
        for (target_f, text) in markers {
            let best_col = freqs
                .iter()
                .enumerate()
                .min_by(|(_, a), (_, b)| {
                    ((*a - target_f).abs())
                        .partial_cmp(&((*b - target_f).abs()))
                        .unwrap_or(std::cmp::Ordering::Equal)
                })
                .map(|(i, _)| i)
                .unwrap_or(0);

            let pos = best_col.saturating_sub(text.len() / 2);
            if pos >= last_end && pos + text.len() <= graph_w {
                for (j, c) in text.chars().enumerate() {
                    label_chars[pos + j] = c;
                }
                last_end = pos + text.len() + 1;
            }
        }
        let f_label_str: String = label_chars.into_iter().collect();
        plot_lines.push(Line::from(vec![
            Span::styled("      ", Style::default().fg(self.theme.text_dim)),
            Span::styled(f_label_str, Style::default().fg(self.theme.accent)),
        ]));

        let p_plot = Paragraph::new(plot_lines);
        f.render_widget(p_plot, eq_inner);

        // BOTTOM RIGHT: DSP Enhancer Modules & Acoustic Gear Profile
        let dsp_block = Block::default()
            .title(" DSP MODULES & ACOUSTIC GEAR PROFILE ")
            .borders(Borders::ALL)
            .border_style(Style::default().fg(self.theme.border));
        let dsp_inner = dsp_block.inner(right_chunks[1]);
        f.render_widget(dsp_block, right_chunks[1]);

        let dsp_lines = vec![
            Line::from(vec![
                Span::styled(" Profile Intent: ", Style::default().fg(self.theme.secondary).add_modifier(Modifier::BOLD)),
                Span::styled(sel_preset.description.as_ref(), Style::default().fg(self.theme.text)),
            ]),
            Line::from(vec![
                Span::styled(" Target Gear:    ", Style::default().fg(self.theme.secondary).add_modifier(Modifier::BOLD)),
                Span::styled(sel_preset.target.as_ref(), Style::default().fg(self.theme.accent)),
            ]),
            Line::from(""),
            Line::from(vec![
                Span::styled(" [DSP Rack Configuration]", Style::default().fg(self.theme.primary).add_modifier(Modifier::BOLD)),
            ]),
            Line::from(vec![
                Span::styled("   * Soundstage Aperture: ", Style::default().fg(self.theme.text_dim)),
                Span::styled(format!("{:.2}x width", sel_preset.spatial_width), Style::default().fg(self.theme.text)),
                Span::styled("   * Class-A Tube Warmth: ", Style::default().fg(self.theme.text_dim)),
                Span::styled(format!("{:.2} drive", sel_preset.tube_warmth), Style::default().fg(self.theme.text)),
            ]),
            Line::from(vec![
                Span::styled("   * Bass Punch: ", Style::default().fg(self.theme.text_dim)),
                Span::styled(format!("+{}dB", sel_preset.bass_punch_db), Style::default().fg(self.theme.text)),
                Span::styled("   * Air Clarity: ", Style::default().fg(self.theme.text_dim)),
                Span::styled(format!("+{}dB", sel_preset.air_clarity_db), Style::default().fg(self.theme.text)),
            ]),
            Line::from(vec![
                Span::styled("   * 1/2-Inch Master Tape: ", Style::default().fg(self.theme.text_dim)),
                Span::styled(if sel_preset.tape_emulation { format!("Active ({:.1}x drive)", sel_preset.tape_drive) } else { "Bypassed".to_string() }, Style::default().fg(self.theme.text)),
                Span::styled("   * Mono Sub-Bass: ", Style::default().fg(self.theme.text_dim)),
                Span::styled(if sel_preset.mono_bass { format!("Active (<{}Hz)", sel_preset.mono_bass_freq) } else { "Stereo Wide".to_string() }, Style::default().fg(self.theme.text)),
            ]),
            Line::from(""),
            Line::from(vec![
                Span::styled(" [Active Gear Acoustic Calibration]", Style::default().fg(self.theme.accent).add_modifier(Modifier::BOLD)),
                Span::styled(format!("  \"{}\"", self.gear_profile.name), Style::default().fg(self.theme.primary).add_modifier(Modifier::BOLD)),
            ]),
            Line::from(vec![
                Span::styled("   * Transducer: ", Style::default().fg(self.theme.text_dim)),
                Span::styled(format!("{} ({})", self.gear_profile.form_factor_label(), self.gear_profile.enclosure_label()), Style::default().fg(self.theme.text)),
                Span::styled("   * Drivers: ", Style::default().fg(self.theme.text_dim)),
                Span::styled(self.gear_profile.driver_summary(), Style::default().fg(self.theme.text)),
            ]),
            Line::from(vec![
                Span::styled("   * Coupling: ", Style::default().fg(self.theme.text_dim)),
                Span::styled(format!("{:?}", self.gear_profile.coupling), Style::default().fg(self.theme.text)),
                Span::styled("   * Innate Balance: ", Style::default().fg(self.theme.text_dim)),
                Span::styled(self.gear_profile.tonal_label(), Style::default().fg(self.theme.text)),
                Span::styled("   * Source Amp: ", Style::default().fg(self.theme.text_dim)),
                Span::styled(format!("{:?}", self.gear_profile.source_amp), Style::default().fg(self.theme.text)),
            ]),
            Line::from(""),
            Line::from(vec![
                Span::styled(" [Enter] Apply Preset & Retune DSP  [G] Calibrate & Rename Gear  [S] Save Preset", Style::default().fg(self.theme.primary).add_modifier(Modifier::BOLD)),
            ]),
        ];

        let p_dsp = Paragraph::new(dsp_lines).wrap(ratatui::widgets::Wrap { trim: true });
        f.render_widget(p_dsp, dsp_inner);
    }

}

/// Renders a smooth, high-resolution 2×4 Unicode Braille curve (line or filled area)
/// with zero colored backgrounds and clean plain-English Y-axis labels.
#[allow(clippy::too_many_arguments)]
pub(super) fn render_braille_curve(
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
    const DOT_BITS: [[u8; 2]; 4] = [
        [0x01, 0x08],
        [0x02, 0x10],
        [0x04, 0x20],
        [0x40, 0x80],
    ];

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
                spans.push(Span::styled(ch.to_string(), Style::default().fg(color)));
            } else if r != 0 {
                let ch = char::from_u32(0x2800 + r as u32).unwrap_or('⠄');
                spans.push(Span::styled(ch.to_string(), Style::default().fg(dim_color)));
            } else if row == rows - 1 {
                spans.push(Span::styled("─", Style::default().fg(dim_color)));
            } else {
                spans.push(Span::raw(" "));
            }
        }
        lines.push(Line::from(spans));
    }
    lines
}

/// Renders a threshold-aware 2x4 Unicode Braille curve for Hearing Safety.
/// Cells above `limit_val` are highlighted in `over_color`, cells at/below stay in `safe_color`.
fn render_hearing_braille_curve(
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

    const DOT_BITS: [[u8; 2]; 4] = [
        [0x01, 0x08],
        [0x02, 0x10],
        [0x04, 0x20],
        [0x40, 0x80],
    ];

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
            Style::default().fg(if row == lim_row { over_color } else { dim_color }),
        )];
        for col in 0..cols {
            let om = over_grid[row][col];
            let sm = safe_grid[row][col];
            let rm = ref_grid[row][col];
            let combined = om | sm | rm;
            if om != 0 {
                let ch = char::from_u32(0x2800 + combined as u32).unwrap_or('⣿');
                spans.push(Span::styled(ch.to_string(), Style::default().fg(over_color)));
            } else if sm != 0 {
                let ch = char::from_u32(0x2800 + combined as u32).unwrap_or('⣿');
                spans.push(Span::styled(ch.to_string(), Style::default().fg(safe_color)));
            } else if rm != 0 {
                let ch = char::from_u32(0x2800 + rm as u32).unwrap_or('⠄');
                spans.push(Span::styled(ch.to_string(), Style::default().fg(dim_color)));
            } else if row == rows - 1 {
                spans.push(Span::styled("─", Style::default().fg(dim_color)));
            } else {
                spans.push(Span::raw(" "));
            }
        }
        lines.push(Line::from(spans));
    }
    lines
}

