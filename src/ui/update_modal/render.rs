use super::*;

mod notes;
use notes::format_plain_english_bullet;

impl UpdateModalState {
    /// Renders the custom Orchestria Update Modal using transparent colored text (zero background fills).
    pub fn render(&mut self, f: &mut Frame, area: Rect, theme: &ThemePalette) {
        self.hitboxes = UpdateModalHitboxes::default();
        if !self.is_visible() {
            return;
        }

        let popup_area = centered_rect(74, 72, area);
        self.hitboxes.modal_area = popup_area;
        f.render_widget(Clear, popup_area);

        let (title, border_color) = match &self.mode {
            UpdateModalMode::Hidden => return,
            UpdateModalMode::Idle { .. } => (
                " ◈ ORCHESTRIA — UPDATES & WHAT'S NEW ◈ ".to_string(),
                theme.primary,
            ),
            UpdateModalMode::Available(_) => (
                " ◈ ORCHESTRIA UPDATE AVAILABLE ◈ ".to_string(),
                theme.primary,
            ),
            UpdateModalMode::Downloading { .. } => (
                " ◈ DOWNLOADING ORCHESTRIA UPDATE ◈ ".to_string(),
                theme.secondary,
            ),
            UpdateModalMode::ReadyToRestart { .. } => {
                (" ◈ ORCHESTRIA UPDATE READY ◈ ".to_string(), theme.success)
            }
            UpdateModalMode::PostUpdateWelcome { version_label, .. } => (
                format!(
                    " ◈ Orchestria Just Got Better! (v{}) ◈ ",
                    version_label.trim_start_matches(['v', 'V'])
                ),
                theme.success,
            ),
            UpdateModalMode::Failed { .. } => {
                (" ⚠ ORCHESTRIA UPDATE NOTICE ".to_string(), theme.warning)
            }
        };

        let outer = Block::default()
            .title(Span::styled(
                title,
                Style::default()
                    .fg(border_color)
                    .add_modifier(Modifier::BOLD),
            ))
            .title_alignment(Alignment::Center)
            .borders(Borders::ALL)
            .border_type(BorderType::Rounded)
            .border_style(Style::default().fg(border_color));
        let inner = outer.inner(popup_area).inner(Margin {
            horizontal: 1,
            vertical: 0,
        });
        f.render_widget(outer, popup_area);

        match self.mode.clone() {
            UpdateModalMode::Hidden => {}
            UpdateModalMode::Available(info) => {
                self.render_available(f, inner, &info, theme);
            }
            UpdateModalMode::Downloading {
                info, pct, status, ..
            } => {
                self.render_downloading(f, inner, &info, pct, &status, theme);
            }
            UpdateModalMode::ReadyToRestart {
                info,
                auto_relaunching,
            } => {
                self.render_ready_to_restart(f, inner, &info, auto_relaunching, theme);
            }
            UpdateModalMode::PostUpdateWelcome {
                version_label,
                notes,
            } => {
                self.render_post_update_welcome(f, inner, &version_label, &notes, theme);
            }
            UpdateModalMode::Failed { error, .. } => {
                self.render_failed(f, inner, &error, theme);
            }
            UpdateModalMode::Idle {
                checking,
                status_note,
            } => {
                self.render_idle(f, inner, checking, status_note.as_deref(), theme);
            }
        }
    }

    fn render_tab_bar(&mut self, f: &mut Frame, area: Rect, theme: &ThemePalette) {
        let t0 = if self.active_tab == 0 {
            "▸ [ What's New ]"
        } else {
            "  [ What's New ]"
        };
        let t1 = if self.active_tab == 1 {
            "▸ [ Update Info & Controls ]"
        } else {
            "  [ Update Info & Controls ]"
        };
        let t0_style = if self.active_tab == 0 {
            Style::default()
                .fg(theme.primary)
                .add_modifier(Modifier::BOLD)
        } else {
            Style::default().fg(theme.text_dim)
        };
        let t1_style = if self.active_tab == 1 {
            Style::default()
                .fg(theme.secondary)
                .add_modifier(Modifier::BOLD)
        } else {
            Style::default().fg(theme.text_dim)
        };

        let w0 = t0.chars().count() as u16;
        let w1 = t1.chars().count() as u16;
        let gap = 4u16;
        let total = w0 + gap + w1;
        let start_x = area.x + area.width.saturating_sub(total) / 2;

        self.hitboxes.tab_whats_new = Rect::new(
            start_x,
            area.y,
            w0.min(area.right().saturating_sub(start_x)),
            1,
        );
        let x1 = start_x.saturating_add(w0 + gap);
        self.hitboxes.tab_controls =
            Rect::new(x1, area.y, w1.min(area.right().saturating_sub(x1)), 1);

        let bar_rect = Rect::new(
            start_x,
            area.y,
            total.min(area.right().saturating_sub(start_x)),
            1,
        );
        f.render_widget(
            Paragraph::new(Line::from(vec![
                Span::styled(t0, t0_style),
                Span::raw("    "),
                Span::styled(t1, t1_style),
            ])),
            bar_rect,
        );
    }

    fn render_controls_body(
        &mut self,
        f: &mut Frame,
        area: Rect,
        status_text: &str,
        theme: &ThemePalette,
    ) {
        let channel = updater::detect_install_channel();
        let exe_path = updater::current_executable_display_path();
        let mode_pill = format!("▸ [ {} ]", self.auto_update_mode.label());

        let chunks = Layout::default()
            .direction(Direction::Vertical)
            .constraints([
                Constraint::Length(1),
                Constraint::Length(1),
                Constraint::Length(1),
                Constraint::Length(1),
                Constraint::Length(1),
                Constraint::Length(1),
                Constraint::Min(1),
            ])
            .split(area);

        f.render_widget(
            Paragraph::new(Line::from(vec![
                Span::styled(
                    "  Installed Version :  ",
                    Style::default().fg(theme.text_dim),
                ),
                Span::styled(
                    updater::current_display_version_label(),
                    Style::default().fg(theme.text).add_modifier(Modifier::BOLD),
                ),
            ])),
            chunks[0],
        );

        f.render_widget(
            Paragraph::new(Line::from(vec![
                Span::styled(
                    "  Install Method    :  ",
                    Style::default().fg(theme.text_dim),
                ),
                Span::styled(
                    format!("{} ({})", channel.label(), exe_path),
                    Style::default().fg(theme.text),
                ),
            ])),
            chunks[1],
        );

        f.render_widget(
            Paragraph::new(Line::from(vec![
                Span::styled(
                    "  Update Status     :  ",
                    Style::default().fg(theme.text_dim),
                ),
                Span::styled(
                    status_text.to_string(),
                    Style::default()
                        .fg(theme.success)
                        .add_modifier(Modifier::BOLD),
                ),
            ])),
            chunks[2],
        );

        // Clickable Auto-Update Mode row
        let prefix = "  Auto-Update Mode  :  ";
        let prefix_w = prefix.chars().count() as u16;
        let pill_w = mode_pill.chars().count() as u16;
        let pill_x = chunks[4].x.saturating_add(prefix_w);
        self.hitboxes.btn_mode_cycle = Rect::new(
            pill_x,
            chunks[4].y,
            pill_w.min(chunks[4].right().saturating_sub(pill_x)),
            1,
        );
        f.render_widget(
            Paragraph::new(Line::from(vec![
                Span::styled(prefix, Style::default().fg(theme.text_dim)),
                Span::styled(
                    mode_pill,
                    Style::default()
                        .fg(theme.primary)
                        .add_modifier(Modifier::BOLD),
                ),
                Span::styled(
                    "   (Click or press M to cycle)",
                    Style::default().fg(theme.text_dim),
                ),
            ])),
            chunks[4],
        );

        f.render_widget(
            Paragraph::new(Line::from(vec![
                Span::styled(
                    "                       ",
                    Style::default().fg(theme.text_dim),
                ),
                Span::styled(
                    self.auto_update_mode.description(),
                    Style::default().fg(theme.text_dim),
                ),
            ])),
            chunks[5],
        );

        let mut extra = vec![Line::from("")];
        if let Some(banner) = channel.upgrade_banner() {
            extra.push(Line::from(Span::styled(
                format!("  {}", banner),
                Style::default()
                    .fg(theme.warning)
                    .add_modifier(Modifier::BOLD),
            )));
        } else {
            extra.push(Line::from(Span::styled(
                "  CLI Tip: Run `orchestria update` or `orchestria --rollback` from any terminal.",
                Style::default().fg(theme.text_dim),
            )));
        }
        f.render_widget(Paragraph::new(extra).wrap(Wrap { trim: false }), chunks[6]);
    }

    fn render_available(
        &mut self,
        f: &mut Frame,
        area: Rect,
        info: &UpdateInfo,
        theme: &ThemePalette,
    ) {
        let chunks = Layout::default()
            .direction(Direction::Vertical)
            .constraints([
                Constraint::Length(1),
                Constraint::Length(2),
                Constraint::Min(6),
                Constraint::Length(2),
            ])
            .split(area);

        self.render_tab_bar(f, chunks[0], theme);

        let ver_line = Line::from(vec![
            Span::styled("Current: ", Style::default().fg(theme.text_dim)),
            Span::styled(
                info.current_display_version(),
                Style::default().fg(theme.text).add_modifier(Modifier::BOLD),
            ),
            Span::styled(
                "   ──►   ",
                Style::default()
                    .fg(theme.primary)
                    .add_modifier(Modifier::BOLD),
            ),
            Span::styled("New: ", Style::default().fg(theme.text_dim)),
            Span::styled(
                info.display_version(),
                Style::default()
                    .fg(theme.success)
                    .add_modifier(Modifier::BOLD),
            ),
        ]);
        f.render_widget(
            Paragraph::new(ver_line).alignment(Alignment::Center),
            chunks[1],
        );

        if self.active_tab == 1 {
            let status = format!("Update {} available", info.display_version());
            self.render_controls_body(f, chunks[2], &status, theme);
        } else {
            let mut lines = vec![
                Line::from(Span::styled(
                    "  What's New & Fixed for You:",
                    Style::default()
                        .fg(theme.warning)
                        .add_modifier(Modifier::BOLD),
                )),
                Line::from(""),
            ];
            let notes = if info.simple_notes.is_empty() {
                updater::default_current_release_notes()
            } else {
                info.simple_notes.clone()
            };
            for (i, note) in notes.iter().enumerate() {
                lines.push(format_plain_english_bullet(note, theme));
                if i + 1 < notes.len() {
                    lines.push(Line::from(""));
                }
            }
            lines.push(Line::from(""));
            lines.push(Line::from(Span::styled(
                "  Your presets, EQ curves, library, and Soulseek settings stay untouched.",
                Style::default().fg(theme.text_dim),
            )));
            f.render_widget(
                Paragraph::new(lines)
                    .wrap(Wrap { trim: false })
                    .scroll((self.scroll, 0)),
                chunks[2],
            );
        }

        if info.is_externally_managed() && !info.is_homebrew {
            let hint = info
                .external_upgrade_hint()
                .unwrap_or_else(|| "Update via your system package manager.".to_string());
            let close_lbl = "[ Close (Esc) ]";
            render_centered_buttons(
                f,
                chunks[3],
                &[
                    (&hint, theme.warning, false),
                    (close_lbl, theme.text_dim, false),
                ],
                &mut [None, Some(&mut self.hitboxes.btn_tertiary)],
            );
        } else if info.is_homebrew {
            render_centered_buttons(
                f,
                chunks[3],
                &[
                    ("[ Upgrade via Homebrew (Enter) ]", theme.success, true),
                    ("[ Remind Later (Esc) ]", theme.text_dim, false),
                ],
                &mut [
                    Some(&mut self.hitboxes.btn_primary),
                    Some(&mut self.hitboxes.btn_secondary),
                ],
            );
        } else {
            render_centered_buttons(
                f,
                chunks[3],
                &[
                    ("[ Update & Restart (Enter) ]", theme.success, true),
                    ("[ Background (B) ]", theme.secondary, true),
                    ("[ Remind Later (Esc) ]", theme.text_dim, false),
                ],
                &mut [
                    Some(&mut self.hitboxes.btn_primary),
                    Some(&mut self.hitboxes.btn_secondary),
                    Some(&mut self.hitboxes.btn_tertiary),
                ],
            );
        }
    }

    fn render_downloading(
        &mut self,
        f: &mut Frame,
        area: Rect,
        info: &UpdateInfo,
        pct: u16,
        status: &str,
        theme: &ThemePalette,
    ) {
        let chunks = Layout::default()
            .direction(Direction::Vertical)
            .constraints([
                Constraint::Length(2),
                Constraint::Length(3),
                Constraint::Length(2),
                Constraint::Min(5),
                Constraint::Length(2),
            ])
            .split(area);

        f.render_widget(
            Paragraph::new(Line::from(vec![
                Span::styled("Updating Orchestria: ", Style::default().fg(theme.text_dim)),
                Span::styled(
                    info.current_display_version(),
                    Style::default().fg(theme.text),
                ),
                Span::styled("  ──►  ", Style::default().fg(theme.primary)),
                Span::styled(
                    info.display_version(),
                    Style::default()
                        .fg(theme.success)
                        .add_modifier(Modifier::BOLD),
                ),
            ]))
            .alignment(Alignment::Center),
            chunks[0],
        );

        let gauge = Gauge::default()
            .block(
                Block::default()
                    .borders(Borders::ALL)
                    .border_type(BorderType::Rounded)
                    .border_style(Style::default().fg(theme.secondary))
                    .title(" Download Progress "),
            )
            .gauge_style(
                Style::default()
                    .fg(theme.secondary)
                    .add_modifier(Modifier::BOLD),
            )
            .percent(pct.min(100));
        f.render_widget(gauge, chunks[1]);

        f.render_widget(
            Paragraph::new(Line::from(vec![
                Span::styled("Status: ", Style::default().fg(theme.text_dim)),
                Span::styled(
                    status.to_string(),
                    Style::default()
                        .fg(theme.success)
                        .add_modifier(Modifier::BOLD),
                ),
                Span::styled("   ·   ", Style::default().fg(theme.text_dim)),
                Span::styled(
                    "EQ presets & settings stay safe",
                    Style::default().fg(theme.text_dim),
                ),
            ]))
            .alignment(Alignment::Center),
            chunks[2],
        );

        let mut notes_lines = vec![
            Line::from(Span::styled(
                "  What's New & Fixed in This Update:",
                Style::default()
                    .fg(theme.warning)
                    .add_modifier(Modifier::BOLD),
            )),
            Line::from(""),
        ];
        for (i, note) in info.simple_notes.iter().enumerate() {
            notes_lines.push(format_plain_english_bullet(note, theme));
            if i + 1 < info.simple_notes.len() {
                notes_lines.push(Line::from(""));
            }
        }
        f.render_widget(
            Paragraph::new(notes_lines)
                .wrap(Wrap { trim: false })
                .scroll((self.scroll, 0)),
            chunks[3],
        );

        render_centered_buttons(
            f,
            chunks[4],
            &[
                ("[ Finish in Background (B) ]", theme.secondary, true),
                ("[ Cancel (Esc) ]", theme.warning, false),
            ],
            &mut [
                Some(&mut self.hitboxes.btn_primary),
                Some(&mut self.hitboxes.btn_secondary),
            ],
        );
    }

    fn render_ready_to_restart(
        &mut self,
        f: &mut Frame,
        area: Rect,
        info: &UpdateInfo,
        auto_relaunching: bool,
        theme: &ThemePalette,
    ) {
        let chunks = Layout::default()
            .direction(Direction::Vertical)
            .constraints([
                Constraint::Length(2),
                Constraint::Min(5),
                Constraint::Length(2),
            ])
            .split(area);

        let header = if auto_relaunching {
            format!(
                "◈ Orchestria {} is verified & installed — relaunching automatically...",
                info.display_version()
            )
        } else {
            format!(
                "◈ Orchestria {} is verified and ready to launch!",
                info.display_version()
            )
        };
        f.render_widget(
            Paragraph::new(Line::from(Span::styled(
                header,
                Style::default()
                    .fg(theme.success)
                    .add_modifier(Modifier::BOLD),
            )))
            .alignment(Alignment::Center),
            chunks[0],
        );

        let mut lines = vec![
            Line::from(Span::styled(
                "  What's Included:",
                Style::default()
                    .fg(theme.warning)
                    .add_modifier(Modifier::BOLD),
            )),
            Line::from(""),
        ];
        for (i, note) in info.simple_notes.iter().enumerate() {
            lines.push(format_plain_english_bullet(note, theme));
            if i + 1 < info.simple_notes.len() {
                lines.push(Line::from(""));
            }
        }
        f.render_widget(
            Paragraph::new(lines)
                .wrap(Wrap { trim: false })
                .scroll((self.scroll, 0)),
            chunks[1],
        );

        let secondary_lbl = if auto_relaunching {
            "[ Cancel Auto-Relaunch (Esc) ]"
        } else {
            "[ Continue Session (Esc) ]"
        };
        render_centered_buttons(
            f,
            chunks[2],
            &[
                ("[ Relaunch Now (Enter) ]", theme.success, true),
                (secondary_lbl, theme.text_dim, false),
            ],
            &mut [
                Some(&mut self.hitboxes.btn_primary),
                Some(&mut self.hitboxes.btn_secondary),
            ],
        );
    }

    fn render_post_update_welcome(
        &mut self,
        f: &mut Frame,
        area: Rect,
        _version_label: &str,
        notes: &[String],
        theme: &ThemePalette,
    ) {
        let chunks = Layout::default()
            .direction(Direction::Vertical)
            .constraints([
                Constraint::Length(1),
                Constraint::Length(2),
                Constraint::Min(6),
                Constraint::Length(2),
            ])
            .split(area);

        self.render_tab_bar(f, chunks[0], theme);

        f.render_widget(
            Paragraph::new(Line::from(Span::styled(
                "You are running the latest Orchestria! Here is what changed:",
                Style::default().fg(theme.text).add_modifier(Modifier::BOLD),
            )))
            .alignment(Alignment::Center),
            chunks[1],
        );

        if self.active_tab == 1 {
            self.render_controls_body(f, chunks[2], "✓ Updated & up to date", theme);
        } else {
            let mut lines = vec![
                Line::from(Span::styled(
                    "  What's New & Fixed:",
                    Style::default()
                        .fg(theme.warning)
                        .add_modifier(Modifier::BOLD),
                )),
                Line::from(""),
            ];
            let display_notes = if notes.is_empty() {
                updater::default_current_release_notes()
            } else {
                notes.to_vec()
            };
            for (i, note) in display_notes.iter().enumerate() {
                lines.push(format_plain_english_bullet(note, theme));
                if i + 1 < display_notes.len() {
                    lines.push(Line::from(""));
                }
            }
            lines.push(Line::from(""));
            lines.push(Line::from(Span::styled(
                "  Tip: Need to revert? Open [ Update Info & Controls ] or run `orchestria --rollback`.",
                Style::default().fg(theme.text_dim),
            )));
            f.render_widget(
                Paragraph::new(lines)
                    .wrap(Wrap { trim: false })
                    .scroll((self.scroll, 0)),
                chunks[2],
            );
        }

        render_centered_buttons(
            f,
            chunks[3],
            &[("[ Start Listening (Enter) ]", theme.success, true)],
            &mut [Some(&mut self.hitboxes.btn_primary)],
        );
    }

    fn render_failed(&mut self, f: &mut Frame, area: Rect, error: &str, theme: &ThemePalette) {
        let chunks = Layout::default()
            .direction(Direction::Vertical)
            .constraints([
                Constraint::Length(2),
                Constraint::Min(5),
                Constraint::Length(2),
            ])
            .split(area);

        f.render_widget(
            Paragraph::new(Line::from(Span::styled(
                "Orchestria could not complete the update right now:",
                Style::default().fg(theme.text).add_modifier(Modifier::BOLD),
            )))
            .alignment(Alignment::Center),
            chunks[0],
        );

        let lines = vec![
            Line::from(""),
            Line::from(Span::styled(
                format!("  {}", error),
                Style::default().fg(theme.error),
            )),
            Line::from(""),
            Line::from(Span::styled(
                "  Your current Orchestria installation was not modified.",
                Style::default().fg(theme.text_dim),
            )),
            Line::from(Span::styled(
                "  You can also retry anytime from your terminal with `orchestria update`.",
                Style::default().fg(theme.text_dim),
            )),
        ];
        f.render_widget(Paragraph::new(lines).wrap(Wrap { trim: false }), chunks[1]);

        render_centered_buttons(
            f,
            chunks[2],
            &[
                ("[ Retry Update (Enter) ]", theme.primary, true),
                ("[ Close (Esc) ]", theme.text_dim, false),
            ],
            &mut [
                Some(&mut self.hitboxes.btn_primary),
                Some(&mut self.hitboxes.btn_secondary),
            ],
        );
    }

    fn render_idle(
        &mut self,
        f: &mut Frame,
        area: Rect,
        checking: bool,
        status_note: Option<&str>,
        theme: &ThemePalette,
    ) {
        let chunks = Layout::default()
            .direction(Direction::Vertical)
            .constraints([
                Constraint::Length(1),
                Constraint::Length(2),
                Constraint::Min(6),
                Constraint::Length(2),
            ])
            .split(area);

        self.render_tab_bar(f, chunks[0], theme);

        let banner = if checking {
            "Checking GitHub for the latest Orchestria release..."
        } else {
            status_note.unwrap_or("✓ Orchestria is up to date.")
        };
        f.render_widget(
            Paragraph::new(Line::from(Span::styled(
                banner,
                Style::default()
                    .fg(if checking {
                        theme.secondary
                    } else {
                        theme.success
                    })
                    .add_modifier(Modifier::BOLD),
            )))
            .alignment(Alignment::Center),
            chunks[1],
        );

        if self.active_tab == 1 {
            self.render_controls_body(f, chunks[2], banner, theme);
        } else {
            let mut lines = vec![
                Line::from(Span::styled(
                    format!(
                        "  What's New in Orchestria {}:",
                        updater::current_display_version_label()
                    ),
                    Style::default()
                        .fg(theme.warning)
                        .add_modifier(Modifier::BOLD),
                )),
                Line::from(""),
            ];
            let notes = updater::default_current_release_notes();
            for (i, note) in notes.iter().enumerate() {
                lines.push(format_plain_english_bullet(note, theme));
                if i + 1 < notes.len() {
                    lines.push(Line::from(""));
                }
            }
            f.render_widget(
                Paragraph::new(lines)
                    .wrap(Wrap { trim: false })
                    .scroll((self.scroll, 0)),
                chunks[2],
            );
        }

        render_centered_buttons(
            f,
            chunks[3],
            &[
                ("[ Check Now (C) ]", theme.primary, true),
                ("[ Rollback (R) ]", theme.warning, false),
                ("[ Close (Esc) ]", theme.text_dim, false),
            ],
            &mut [
                Some(&mut self.hitboxes.btn_check_now),
                Some(&mut self.hitboxes.btn_rollback),
                Some(&mut self.hitboxes.btn_tertiary),
            ],
        );
    }
}

fn render_centered_buttons(
    f: &mut Frame,
    area: Rect,
    buttons: &[(&str, Color, bool)],
    out_hitboxes: &mut [Option<&mut Rect>],
) {
    let gap = 3u16;
    let total_w: u16 = buttons
        .iter()
        .map(|(lbl, _, _)| lbl.chars().count() as u16)
        .sum::<u16>()
        + gap * buttons.len().saturating_sub(1) as u16;
    let start_x = area.x + area.width.saturating_sub(total_w) / 2;
    let mut cx = start_x;
    let mut spans = Vec::with_capacity(buttons.len() * 2);

    for (i, (lbl, color, bold)) in buttons.iter().enumerate() {
        let w = lbl.chars().count() as u16;
        let clamped_w = w.min(area.right().saturating_sub(cx));
        if let Some(Some(slot)) = out_hitboxes.get_mut(i) {
            **slot = Rect::new(cx, area.y, clamped_w, 1);
        }
        let mut style = Style::default().fg(*color);
        if *bold {
            style = style.add_modifier(Modifier::BOLD);
        }
        spans.push(Span::styled((*lbl).to_string(), style));
        cx = cx.saturating_add(w);
        if i + 1 < buttons.len() {
            spans.push(Span::raw("   "));
            cx = cx.saturating_add(gap);
        }
    }

    let row_rect = Rect::new(
        start_x,
        area.y,
        total_w.min(area.right().saturating_sub(start_x)),
        1,
    );
    f.render_widget(Paragraph::new(Line::from(spans)), row_rect);
}

fn centered_rect(percent_x: u16, percent_y: u16, r: Rect) -> Rect {
    let popup_layout = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Percentage((100 - percent_y) / 2),
            Constraint::Percentage(percent_y),
            Constraint::Percentage((100 - percent_y) / 2),
        ])
        .split(r);

    Layout::default()
        .direction(Direction::Horizontal)
        .constraints([
            Constraint::Percentage((100 - percent_x) / 2),
            Constraint::Percentage(percent_x),
            Constraint::Percentage((100 - percent_x) / 2),
        ])
        .split(popup_layout[1])[1]
}
