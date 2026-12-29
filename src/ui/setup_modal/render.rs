use super::*;

impl SetupModalState {
    /// Render the setup modal interface.
    pub fn render(&self, f: &mut Frame, area: Rect) {
        if !self.is_open {
            return;
        }

        let modal_w = 84.min(area.width.saturating_sub(4));
        let modal_h = 26.min(area.height.saturating_sub(2));

        let popup_area = Rect {
            x: area.x + (area.width.saturating_sub(modal_w)) / 2,
            y: area.y + (area.height.saturating_sub(modal_h)) / 2,
            width: modal_w,
            height: modal_h,
        };

        f.render_widget(Clear, popup_area);

        let title = if self.first_run_gate {
            " ORCHESTRIA FIRST-RUN SETUP & PRE-FLIGHT CHECK "
        } else {
            " SYSTEM SETUP & SOUND ENGINE HEALTH WIZARD "
        };

        let border_color = match self.phase {
            SetupPhase::Ready(_) => Color::Green,
            SetupPhase::RebootRequired(_) => Color::Yellow,
            SetupPhase::Failed(_) => Color::Red,
            _ => Color::Cyan,
        };

        let block = Block::default()
            .title(title)
            .title_alignment(Alignment::Center)
            .borders(Borders::ALL)
            .border_type(BorderType::Double)
            .border_style(
                Style::default()
                    .fg(border_color)
                    .add_modifier(Modifier::BOLD),
            );
        f.render_widget(block, popup_area);

        let inner = popup_area.inner(ratatui::layout::Margin {
            horizontal: 2,
            vertical: 1,
        });

        match &self.phase {
            SetupPhase::RebootRequired(msg) => {
                let chunks = Layout::default()
                    .direction(Direction::Vertical)
                    .constraints([
                        Constraint::Length(3),
                        Constraint::Min(8),
                        Constraint::Length(3),
                    ])
                    .split(inner);

                let hdr =
                    Paragraph::new(vec![
                    Line::from(Span::styled(
                        "SETUP COMPLETE — ONE-TIME RESTART REQUIRED",
                        Style::default().fg(Color::Yellow).add_modifier(Modifier::BOLD),
                    )),
                    Line::from(Span::styled(
                        "Your OS needs one quick restart to finish activating the audio device.",
                        Style::default().fg(Color::White),
                    )),
                ]);
                f.render_widget(hdr, chunks[0]);

                let body = Paragraph::new(vec![
                    Line::from(""),
                    Line::from(Span::styled(format!("Details: {}", msg), Style::default().fg(Color::Cyan))),
                    Line::from(""),
                    Line::from(Span::styled(
                        "After restarting your computer, just launch `orchestria` and System-Wide EQ",
                        Style::default().fg(Color::Gray),
                    )),
                    Line::from(Span::styled(
                        "will activate automatically with nothing else to configure.",
                        Style::default().fg(Color::Gray),
                    )),
                ]);
                f.render_widget(body, chunks[1]);

                let footer = Paragraph::new(Line::from(vec![
                    Span::styled(
                        "[R / Enter] Restart Computer Now   ",
                        Style::default()
                            .fg(Color::Yellow)
                            .add_modifier(Modifier::BOLD),
                    ),
                    Span::styled(
                        "[Q / Esc] Save & I'll Restart Later",
                        Style::default().fg(Color::White),
                    ),
                ]));
                f.render_widget(footer, chunks[2]);
                return;
            }
            SetupPhase::Ready(msg) => {
                let chunks = Layout::default()
                    .direction(Direction::Vertical)
                    .constraints([
                        Constraint::Length(3),
                        Constraint::Min(8),
                        Constraint::Length(3),
                    ])
                    .split(inner);

                let hdr = Paragraph::new(vec![
                    Line::from(Span::styled(
                        "ORCHESTRIA READY — ALL SYSTEMS GREEN",
                        Style::default()
                            .fg(Color::Green)
                            .add_modifier(Modifier::BOLD),
                    )),
                    Line::from(Span::styled(
                        "No restart required. System-Wide EQ is active across all apps.",
                        Style::default().fg(Color::White),
                    )),
                ]);
                f.render_widget(hdr, chunks[0]);

                let out_lbl = self
                    .audio_health
                    .physical_output_name
                    .as_deref()
                    .unwrap_or("Detected Hardware Output");
                let body = Paragraph::new(vec![
                    Line::from(""),
                    Line::from(Span::styled(
                        format!("  [x] Sound Engine    : {}", msg),
                        Style::default().fg(Color::Green),
                    )),
                    Line::from(Span::styled(
                        format!("  [x] Physical Output : {}", out_lbl),
                        Style::default().fg(Color::Green),
                    )),
                    Line::from(Span::styled(
                        format!(
                            "  [x] Media Tools     : yt-dlp={} • ffmpeg={}",
                            if self.ytdlp_info.is_installed {
                                "Ready"
                            } else {
                                "Optional"
                            },
                            if self.ffmpeg_info.is_installed {
                                "Ready"
                            } else {
                                "Optional"
                            }
                        ),
                        Style::default().fg(Color::Green),
                    )),
                ]);
                f.render_widget(body, chunks[1]);

                let footer = Paragraph::new(Line::from(vec![Span::styled(
                    "[Enter / Esc] Launch Orchestria Now",
                    Style::default()
                        .fg(Color::Green)
                        .add_modifier(Modifier::BOLD),
                )]));
                f.render_widget(footer, chunks[2]);
                return;
            }
            _ => {}
        }

        let chunks = Layout::default()
            .direction(Direction::Vertical)
            .constraints([
                Constraint::Length(3), // Header tagline
                Constraint::Length(9), // Listening mode choice + output + helpers + restore
                Constraint::Length(4), // Progress / Status / A-B compare
                Constraint::Min(3),    // Action footer (calm by default; expert via [E])
            ])
            .split(inner);

        let header =
            Paragraph::new(vec![
            Line::from(Span::styled(
                "Tune your headphones across apps. Play and organize your music from the terminal.",
                Style::default().fg(Color::White).add_modifier(Modifier::BOLD),
            )),
            Line::from(Span::styled(
                "Pick how you want to start — switch modes or open [E] Expert controls anytime.",
                Style::default().fg(Color::DarkGray),
            )),
        ]);
        f.render_widget(header, chunks[0]);

        let ytdlp_status = if self.ytdlp_info.is_installed {
            Span::styled(
                format!(
                    "[INSTALLED] {}",
                    self.ytdlp_info.version.as_deref().unwrap_or("Active")
                ),
                Style::default()
                    .fg(Color::Green)
                    .add_modifier(Modifier::BOLD),
            )
        } else {
            Span::styled(
                "[OPTIONAL] Downloaded on setup/stream",
                Style::default().fg(Color::Yellow),
            )
        };

        let ffmpeg_status = if self.ffmpeg_info.is_installed {
            Span::styled(
                format!(
                    "[INSTALLED] {}",
                    self.ffmpeg_info.version.as_deref().unwrap_or("Active")
                ),
                Style::default()
                    .fg(Color::Green)
                    .add_modifier(Modifier::BOLD),
            )
        } else {
            Span::styled(
                "[OPTIONAL] Checked on setup",
                Style::default().fg(Color::Cyan),
            )
        };

        let driver_status = if self.audio_health.needs_upgrade {
            Span::styled(
                format!(
                    "[UPGRADE] v{} -> v{} (Zero-Dot SHM)",
                    self.audio_health.driver_version.unwrap_or(1),
                    self.audio_health.expected_version
                ),
                Style::default()
                    .fg(Color::Yellow)
                    .add_modifier(Modifier::BOLD),
            )
        } else if self.audio_health.driver_installed && self.audio_health.driver_loaded {
            #[cfg(target_os = "macos")]
            let msg = "[ACTIVE] Zero-Dot CoreAudio HAL v2";
            #[cfg(target_os = "windows")]
            let msg = "[ACTIVE] Windows Virtual Endpoint";
            #[cfg(target_os = "linux")]
            let msg = "[ACTIVE] PipeWire/PulseAudio User Sink";
            #[cfg(not(any(target_os = "macos", target_os = "windows", target_os = "linux")))]
            let msg = "[ACTIVE] Sound Engine Ready";
            Span::styled(
                msg,
                Style::default()
                    .fg(Color::Green)
                    .add_modifier(Modifier::BOLD),
            )
        } else if self.audio_health.driver_installed {
            Span::styled(
                "[PENDING] Installed — Waiting for OS Audio Refresh",
                Style::default()
                    .fg(Color::Yellow)
                    .add_modifier(Modifier::BOLD),
            )
        } else {
            #[cfg(target_os = "linux")]
            let msg = if !self.audio_health.missing_system_packages.is_empty() {
                "[NEEDED FOR SYSTEM-WIDE] Missing pactl/parec tools"
            } else {
                "[NEEDED FOR SYSTEM-WIDE] Audio daemon unreachable"
            };
            #[cfg(target_os = "windows")]
            let msg = "[NEEDED FOR SYSTEM-WIDE] Guided VB-Cable Setup";
            #[cfg(not(any(target_os = "linux", target_os = "windows")))]
            let msg = "[NEEDED FOR SYSTEM-WIDE] 1-Click OS Bridge Install";
            Span::styled(
                msg,
                Style::default()
                    .fg(Color::Yellow)
                    .add_modifier(Modifier::BOLD),
            )
        };

        let tools_dir_str = ToolResolver::user_tools_dir().to_string_lossy().to_string();
        let app_only_sel = self.selected_mode == ListeningMode::AppOnly;
        let sys_wide_sel = self.selected_mode == ListeningMode::SystemWide;
        let compare_label = if self.level_matched_eq_on {
            format!(
                "Warm EQ ON (RMS-matched, Δ {:.2} dB)",
                self.last_compare_rms_delta_db
            )
        } else {
            "Flat Reference (press [C] to compare)".to_string()
        };

        let mut health_lines = vec![
            Line::from(vec![
                Span::styled(
                    if app_only_sel {
                        "▸ [1] App-Only Playback : "
                    } else {
                        "  [1] App-Only Playback : "
                    },
                    Style::default()
                        .fg(if app_only_sel {
                            Color::Cyan
                        } else {
                            Color::White
                        })
                        .add_modifier(if app_only_sel {
                            Modifier::BOLD
                        } else {
                            Modifier::empty()
                        }),
                ),
                Span::styled(
                    "Player + EQ inside Orchestria (no driver/route changes)",
                    Style::default().fg(Color::Gray),
                ),
            ]),
            Line::from(vec![
                Span::styled(
                    if sys_wide_sel {
                        "▸ [2] System-Wide Tuning: "
                    } else {
                        "  [2] System-Wide Tuning: "
                    },
                    Style::default()
                        .fg(if sys_wide_sel {
                            Color::Green
                        } else {
                            Color::White
                        })
                        .add_modifier(if sys_wide_sel {
                            Modifier::BOLD
                        } else {
                            Modifier::empty()
                        }),
                ),
                driver_status,
            ]),
            Line::from(vec![
                Span::styled("  Output   : ", Style::default().fg(Color::White)),
                Span::styled(
                    self.audio_health
                        .physical_output_name
                        .as_deref()
                        .unwrap_or("Auto-Detected Output"),
                    Style::default().fg(Color::Cyan),
                ),
            ]),
            Line::from(vec![
                Span::styled("  Helpers  : ", Style::default().fg(Color::White)),
                Span::raw("yt-dlp "),
                ytdlp_status,
                Span::raw(" · ffmpeg "),
                ffmpeg_status,
            ]),
            Line::from(vec![
                Span::styled("  Compare  : ", Style::default().fg(Color::White)),
                Span::styled(
                    compare_label,
                    Style::default().fg(if self.level_matched_eq_on {
                        Color::Green
                    } else {
                        Color::Gray
                    }),
                ),
            ]),
            Line::from(vec![
                Span::styled("  Restore  : ", Style::default().fg(Color::White)),
                Span::styled(
                    "[O] Restore original output · [X] / [Q] in app · `orchestria doctor --fix`",
                    Style::default().fg(Color::Yellow),
                ),
            ]),
        ];
        if self.expert_expanded {
            health_lines.push(Line::from(vec![
                Span::styled("  ToolsDir : ", Style::default().fg(Color::DarkGray)),
                Span::styled(tools_dir_str, Style::default().fg(Color::DarkGray)),
            ]));
        } else if !self.audio_health.driver_installed {
            if let Some(ref hint) = self.audio_health.fix_hint {
                health_lines.push(Line::from(vec![
                    Span::styled("  Fix Hint : ", Style::default().fg(Color::Yellow)),
                    Span::styled(hint.as_str(), Style::default().fg(Color::Yellow)),
                ]));
            }
        }
        let health_p = Paragraph::new(health_lines);
        f.render_widget(health_p, chunks[1]);

        if self.is_downloading {
            let spin = SPINNER_FRAMES[self.spinner_idx % SPINNER_FRAMES.len()];
            let gauge = Gauge::default()
                .block(
                    Block::default()
                        .borders(Borders::ALL)
                        .title(format!(" {} {} ", spin, self.download_tool)),
                )
                .gauge_style(Style::default().fg(Color::Magenta))
                .percent(self.download_progress_pct)
                .label(format!(
                    "{}% - {}",
                    self.download_progress_pct, self.download_status
                ));
            f.render_widget(gauge, chunks[2]);
        } else if let SetupPhase::Failed(err) = &self.phase {
            let err_p = Paragraph::new(vec![
                Line::from(Span::styled(
                    format!("Error: {}", err),
                    Style::default().fg(Color::Red),
                )),
                Line::from(Span::styled(
                    "Press [Enter] to retry, [1] for App-Only Playback, or [O] to restore sound.",
                    Style::default().fg(Color::DarkGray),
                )),
            ]);
            f.render_widget(err_p, chunks[2]);
        } else if !self.download_status.is_empty() {
            let note = Paragraph::new(vec![
                Line::from(Span::styled(
                    self.download_status.as_str(),
                    Style::default().fg(Color::Green),
                )),
                Line::from(Span::styled(
                    "In EQ workspace press [B] to bypass/compare processing anytime.",
                    Style::default().fg(Color::DarkGray),
                )),
            ]);
            f.render_widget(note, chunks[2]);
        } else {
            let next_step = if app_only_sel {
                "Press [Enter] to start App-Only Playback (no system routing changes)."
            } else {
                "Press [Enter] to configure System-Wide Tuning & helpers, or [1] for App-Only."
            };
            let note = Paragraph::new(vec![
                Line::from(Span::styled(next_step, Style::default().fg(Color::Gray))),
                Line::from(Span::styled(
                    "A/B comparison is RMS level-matched so louder volume never skews your choice.",
                    Style::default().fg(Color::DarkGray),
                )),
            ]);
            f.render_widget(note, chunks[2]);
        }

        let footer_lines = if self.expert_expanded {
            vec![
                Line::from(vec![
                    Span::styled("[1] App-Only  ", Style::default().fg(Color::Cyan)),
                    Span::styled("[2] System-Wide  ", Style::default().fg(Color::Green)),
                    Span::styled(
                        "[Enter] Continue  ",
                        Style::default()
                            .fg(Color::Green)
                            .add_modifier(Modifier::BOLD),
                    ),
                    Span::styled("[C] Compare  ", Style::default().fg(Color::Magenta)),
                    Span::styled("[O] Restore  ", Style::default().fg(Color::Yellow)),
                    Span::styled("[E] Hide Expert", Style::default().fg(Color::White)),
                ]),
                Line::from(vec![
                    Span::styled("[I] Install Driver  ", Style::default().fg(Color::Magenta)),
                    Span::styled("[X] Uninstall  ", Style::default().fg(Color::Red)),
                    Span::styled("[T] Test Audio  ", Style::default().fg(Color::Cyan)),
                    Span::styled("[U] Update  ", Style::default().fg(Color::Cyan)),
                    Span::styled("[R] Rescan  ", Style::default().fg(Color::White)),
                    Span::styled("[Esc] Close", Style::default().fg(Color::DarkGray)),
                ]),
            ]
        } else {
            vec![
                Line::from(""),
                Line::from(vec![
                    Span::styled("[1] App-Only  ", Style::default().fg(Color::Cyan)),
                    Span::styled("[2] System-Wide  ", Style::default().fg(Color::Green)),
                    Span::styled(
                        "[Enter] Continue  ",
                        Style::default()
                            .fg(Color::Green)
                            .add_modifier(Modifier::BOLD),
                    ),
                    Span::styled("[C] Compare  ", Style::default().fg(Color::Magenta)),
                    Span::styled("[O] Restore  ", Style::default().fg(Color::Yellow)),
                    Span::styled("[E] Expert  ", Style::default().fg(Color::White)),
                    Span::styled("[Esc] Close", Style::default().fg(Color::DarkGray)),
                ]),
            ]
        };
        let footer = Paragraph::new(footer_lines);
        f.render_widget(footer, chunks[3]);
    }
}
