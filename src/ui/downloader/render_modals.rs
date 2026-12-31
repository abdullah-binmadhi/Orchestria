//! Query override, seed expansion and advanced search dialogs.

use super::state::DownloaderState;
use super::types::AcquisitionPolicy;
use crate::ui::preset_modal::centered_rect;
use crate::ui::theme::ThemePalette;
use ratatui::layout::{Alignment, Constraint, Direction, Layout, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, BorderType, Borders, Clear, Paragraph};

impl DownloaderState {
    pub(super) fn render_job_details(
        &mut self,
        f: &mut ratatui::Frame,
        area: Rect,
        theme: &ThemePalette,
    ) {
        let Some(job) = self.details_job_id.and_then(|id| self.queue.job(id)) else {
            return;
        };
        let popup = centered_rect(85, 70, area);
        f.render_widget(Clear, popup);
        let block = Block::default()
            .title(format!(" Download #{} ", job.id))
            .borders(Borders::ALL)
            .border_style(Style::default().fg(theme.accent));
        let mut body = block.inner(popup);
        f.render_widget(block, popup);
        if body.height == 0 || body.width == 0 {
            return;
        }
        body.height -= 1;
        let (status, _) = job.queue_status();
        let query = if job.search.query.is_empty() {
            job.target().query()
        } else {
            job.search.query.clone()
        };
        let mut text = format!("{}\n{}\nQuery  {}", job.display_name, status, query);
        if let Some(file) = &job.selected_file {
            text.push_str(&format!("\nFile  {file}"));
        }
        if let Some(message) = &job.spectral_verdict {
            if !status.contains(message) {
                text.push_str(&format!("\n{message}"));
            }
        }

        let lines = super::types::wrap_text_to_chunks(&text, body.width as usize);
        self.details_scroll = self
            .details_scroll
            .min(lines.len().saturating_sub(body.height as usize) as u16);
        f.render_widget(
            Paragraph::new(lines.join("\n")).scroll((self.details_scroll, 0)),
            body,
        );
        let mut x = body.x;
        let mut button = |label: &str| {
            let avail = body.right().saturating_sub(x);
            if avail == 0 {
                return Rect::default();
            }
            let width = (label.len() as u16).min(avail);
            if width < label.len() as u16 && x > body.x {
                return Rect::default();
            }
            let rect = Rect::new(x, body.bottom(), width, 1);
            f.render_widget(
                Paragraph::new(label).style(Style::default().fg(theme.secondary)),
                rect,
            );
            x = x.saturating_add(width + 2);
            rect
        };
        self.hitboxes.details_back = button("[Esc Back]");
        if matches!(job.phase, super::types::JobPhase::Failed(_)) {
            self.hitboxes.details_retry = button("[R Retry]");
            if job.search.saved.is_some() {
                self.hitboxes.details_results = button("[U Saved results]");
            }
        }
    }

    pub(super) fn render_query_override_modal(
        &mut self,
        f: &mut ratatui::Frame,
        area: Rect,
        theme: &ThemePalette,
    ) {
        let popup_area = centered_rect(80, 60, area);
        self.hitboxes.query_override_rect = popup_area;
        f.render_widget(Clear, popup_area);

        let job = self.query_override_job_id.and_then(|id| self.queue.job(id));
        let title = job
            .map(|job| format!(" #{} · {} · Refine search ", job.id, job.display_name))
            .unwrap_or_else(|| " Refine search ".into());
        let block = Block::default()
            .title(title)
            .borders(Borders::ALL)
            .border_style(Style::default().fg(theme.warning));
        let inner = block.inner(popup_area);
        f.render_widget(block, popup_area);

        let chunks = Layout::default()
            .direction(Direction::Vertical)
            .constraints([
                Constraint::Length(3),
                Constraint::Length(3),
                Constraint::Length(2),
            ])
            .split(inner);

        let info = Paragraph::new(vec![
            Line::from(Span::styled(
                "Soulseek found no lossless releases for this search.",
                Style::default().fg(Color::Yellow),
            )),
            Line::from(Span::styled(
                "Enter a refined or simplified search term below (e.g. track title only):",
                Style::default().fg(theme.text),
            )),
        ]);
        f.render_widget(info, chunks[0]);

        let input_box = Paragraph::new(format!("> {}_", self.query_override_input))
            .style(
                Style::default()
                    .fg(theme.primary)
                    .add_modifier(Modifier::BOLD),
            )
            .block(
                Block::default()
                    .title(" CUSTOM SOULSEEK SEARCH QUERY ")
                    .borders(Borders::ALL)
                    .border_style(Style::default().fg(theme.accent)),
            );
        f.render_widget(input_box, chunks[1]);

        let submit = "[Enter Search]";
        let back = "[Esc Back to queue]";
        let width = (submit.len() + back.len() + 2) as u16;
        let x = chunks[2].x + chunks[2].width.saturating_sub(width) / 2;
        let y = chunks[2].y;
        if chunks[2].height > 0 {
            let buttons = Line::from(vec![
                Span::styled(submit, Style::default().fg(theme.accent)),
                Span::raw("  "),
                Span::styled(back, Style::default().fg(theme.secondary)),
            ]);
            self.hitboxes.query_submit =
                Rect::new(x, y, submit.len() as u16, 1).intersection(chunks[2]);
            self.hitboxes.query_back =
                Rect::new(x + submit.len() as u16 + 2, y, back.len() as u16, 1)
                    .intersection(chunks[2]);
            f.render_widget(
                Paragraph::new(buttons).alignment(Alignment::Center),
                chunks[2],
            );
            if chunks[2].height > 1 && job.is_some_and(|job| job.search.saved.is_some()) {
                let saved = "[F1 Saved results]";
                self.hitboxes.query_results =
                    Rect::new(chunks[2].x, y + 1, saved.len() as u16, 1).intersection(chunks[2]);
                f.render_widget(
                    Paragraph::new(saved).style(Style::default().fg(theme.secondary)),
                    self.hitboxes.query_results,
                );
            }
        }
    }

    pub(super) fn render_seed_expansion_modal(
        &mut self,
        f: &mut ratatui::Frame,
        area: Rect,
        theme: &ThemePalette,
    ) {
        if !self.seed_expansion.is_open {
            return;
        }

        let popup_width = 72.min(area.width.saturating_sub(4));
        let popup_height = 14.min(area.height.saturating_sub(4));
        let x = area.x + (area.width.saturating_sub(popup_width)) / 2;
        let y = area.y + (area.height.saturating_sub(popup_height)) / 2;
        let popup_area = Rect::new(x, y, popup_width, popup_height);
        self.hitboxes.seed_modal_rect = popup_area;

        f.render_widget(Clear, popup_area);

        let title = self
            .seed_expansion
            .job_id
            .and_then(|id| self.queue.job(id))
            .map(|job| format!(" #{} · {} · Review ", job.id, job.display_name))
            .unwrap_or_else(|| " Soulseek results ".into());
        let border_block = Block::default()
            .title(title)
            .borders(Borders::ALL)
            .border_style(
                Style::default()
                    .fg(theme.accent)
                    .add_modifier(Modifier::BOLD),
            );
        f.render_widget(border_block, popup_area);

        let inner_area = popup_area.inner(ratatui::layout::Margin {
            vertical: 1,
            horizontal: 2,
        });
        let chunks = Layout::default()
            .direction(Direction::Vertical)
            .constraints([
                Constraint::Length(2), // Status header
                Constraint::Length(3), // Description
                Constraint::Length(2), // Search duration row
                Constraint::Length(2), // Action keys
            ])
            .split(inner_area);

        let found = self.seed_expansion.found_count;
        let target = self.seed_expansion.target_seeds;
        let next_target = target + 10;
        let duration = self.seed_expansion.duration_secs;

        let status_line = Line::from(vec![
            Span::styled(
                "SWARM STATUS: ",
                Style::default().fg(theme.text).add_modifier(Modifier::BOLD),
            ),
            Span::styled(
                format!("{} Lossless Seed(s) Discovered", found),
                Style::default()
                    .fg(if found > 0 { Color::Green } else { Color::Red })
                    .add_modifier(Modifier::BOLD),
            ),
            Span::raw("  |  "),
            Span::styled(
                format!("Target: {} Seeds", target),
                Style::default().fg(Color::Yellow),
            ),
        ]);
        f.render_widget(Paragraph::new(status_line), chunks[0]);

        let desc_text = if found == 0 {
            format!(
                "The Soulseek swarm did not return any lossless seeds matching your query within the initial search window. Would you like to expand the target to {} seeds and deepen the search, or abort?",
                next_target
            )
        } else {
            format!(
                "The Soulseek swarm returned {} seed(s), which is fewer than your target of {} seeds. You may proceed to expand the swarm search to {} seeds, use the discovered seeds, or abort.",
                found, target, next_target
            )
        };
        let desc_p = Paragraph::new(desc_text)
            .style(Style::default().fg(theme.text_dim))
            .wrap(ratatui::widgets::Wrap { trim: true });
        f.render_widget(desc_p, chunks[1]);

        let duration_line = if self.seed_expansion.editing_time {
            Line::from(vec![
                Span::styled(
                    "SEARCH DURATION: [ ",
                    Style::default()
                        .fg(Color::Yellow)
                        .add_modifier(Modifier::BOLD),
                ),
                Span::styled(
                    format!("{}_", self.seed_expansion.time_input),
                    Style::default()
                        .fg(Color::White)
                        .add_modifier(Modifier::BOLD),
                ),
                Span::styled(
                    " ] seconds",
                    Style::default()
                        .fg(Color::Yellow)
                        .add_modifier(Modifier::BOLD),
                ),
                Span::raw("    "),
                Span::styled(
                    "[Type digits | Enter/T: Commit | Esc: Cancel]",
                    Style::default().fg(theme.text_dim),
                ),
            ])
        } else {
            Line::from(vec![
                Span::styled(
                    "SEARCH DURATION: ",
                    Style::default().fg(theme.text).add_modifier(Modifier::BOLD),
                ),
                Span::styled(
                    format!("< {}s >", duration),
                    Style::default()
                        .fg(Color::Cyan)
                        .add_modifier(Modifier::BOLD),
                ),
                Span::raw("    "),
                Span::styled(
                    "[Left/Right or Up/Down: -/+5s | T: Type Exact Seconds]",
                    Style::default().fg(theme.text_dim),
                ),
            ])
        };
        f.render_widget(Paragraph::new(duration_line), chunks[2]);

        let lbl_expand = if chunks[3].width < 58 {
            "[P] More".into()
        } else {
            format!("[P] Search more (+10, {}s)", duration)
        };
        let lbl_use = if chunks[3].width < 58 {
            "[U] Use".into()
        } else {
            format!("[U] Use current ({})", found)
        };
        let lbl_cancel = "[A] Abort";
        let gap = if chunks[3].width < 58 { " " } else { "   " };
        let gap_w = gap.chars().count() as u16;
        let mut actions = vec![Span::styled(
            lbl_expand.clone(),
            Style::default()
                .fg(Color::Green)
                .add_modifier(Modifier::BOLD),
        )];
        let total_w: u16 = if found > 0 {
            lbl_expand.chars().count() as u16
                + gap_w
                + lbl_use.chars().count() as u16
                + gap_w
                + lbl_cancel.chars().count() as u16
        } else {
            lbl_expand.chars().count() as u16 + gap_w + lbl_cancel.chars().count() as u16
        };
        let mut ax = chunks[3].x + chunks[3].width.saturating_sub(total_w) / 2;
        let act_y = chunks[3].y;
        let max_ax = chunks[3].x.saturating_add(chunks[3].width);

        let exp_w = (lbl_expand.chars().count() as u16).min(max_ax.saturating_sub(ax));
        self.hitboxes.seed_btn_expand = Rect::new(ax, act_y, exp_w, 1).intersection(chunks[3]);
        ax = ax.saturating_add(exp_w + gap_w);

        if found > 0 {
            actions.push(Span::raw(gap));
            actions.push(Span::styled(
                lbl_use.clone(),
                Style::default()
                    .fg(Color::Cyan)
                    .add_modifier(Modifier::BOLD),
            ));
            let use_w = (lbl_use.chars().count() as u16).min(max_ax.saturating_sub(ax));
            self.hitboxes.seed_btn_use = Rect::new(ax, act_y, use_w, 1).intersection(chunks[3]);
            ax = ax.saturating_add(use_w + gap_w);
        } else {
            self.hitboxes.seed_btn_use = Rect::default();
        }

        actions.push(Span::raw(gap));
        actions.push(Span::styled(
            lbl_cancel,
            Style::default().fg(Color::Red).add_modifier(Modifier::BOLD),
        ));
        let can_w = (lbl_cancel.chars().count() as u16).min(max_ax.saturating_sub(ax));
        self.hitboxes.seed_btn_cancel = Rect::new(ax, act_y, can_w, 1).intersection(chunks[3]);

        let actions_p = Paragraph::new(Line::from(actions)).alignment(Alignment::Center);
        f.render_widget(actions_p, chunks[3]);
        if chunks[3].height > 1 {
            let back = "[Esc] Back to queue";
            self.hitboxes.seed_back =
                Rect::new(chunks[3].x, act_y + 1, back.len() as u16, 1).intersection(chunks[3]);
            if self.hitboxes.seed_back.width > 0 {
                f.render_widget(
                    Paragraph::new(back).style(Style::default().fg(theme.secondary)),
                    self.hitboxes.seed_back,
                );
            }
        }
    }

    pub(super) fn render_advanced_search_modal(
        &mut self,
        f: &mut ratatui::Frame,
        area: Rect,
        theme: &ThemePalette,
    ) {
        if !self.adv_search.is_open {
            return;
        }

        let popup_width = 90.min(area.width.saturating_sub(4)).max(54.min(area.width));
        let popup_height = 22
            .min(area.height.saturating_sub(2))
            .max(16.min(area.height));
        let x = area.x + (area.width.saturating_sub(popup_width)) / 2;
        let y = area.y + (area.height.saturating_sub(popup_height)) / 2;
        let popup_area = Rect::new(x, y, popup_width, popup_height);
        self.hitboxes.search_modal_rect = popup_area;

        f.render_widget(Clear, popup_area);

        let keybinds_label = " [ Keybinds ] ";
        let border_block = Block::default()
            .title(Span::styled(
                " Search & Download ",
                Style::default()
                    .fg(theme.accent)
                    .add_modifier(Modifier::BOLD),
            ))
            .title_top(
                Line::from(Span::styled(
                    keybinds_label,
                    Style::default()
                        .fg(theme.secondary)
                        .add_modifier(Modifier::BOLD),
                ))
                .right_aligned(),
            )
            .borders(Borders::ALL)
            .border_type(BorderType::Rounded)
            .border_style(Style::default().fg(theme.accent));
        f.render_widget(border_block, popup_area);

        let kb_w = keybinds_label.chars().count() as u16;
        if popup_area.width > kb_w + 2 {
            self.hitboxes.search_keybinds_btn = Rect::new(
                popup_area.x + popup_area.width - kb_w - 1,
                popup_area.y,
                kb_w,
                1,
            );
        }

        let inner_area = popup_area.inner(ratatui::layout::Margin {
            vertical: 1,
            horizontal: 2,
        });
        let chunks = Layout::default()
            .direction(Direction::Vertical)
            .constraints([
                Constraint::Length(3), // 0: Link or Quick Search
                Constraint::Length(1), // Hint label
                Constraint::Length(3), // 1..3: Artist | Song | Album
                Constraint::Length(4), // 4: Source Mode
                Constraint::Length(3), // 5: Output Format & Save Lyrics
                Constraint::Length(1), // Spacer
                Constraint::Length(1), // Action buttons
            ])
            .split(inner_area);

        let f0 = self.adv_search.focused_field == 0;
        let f1 = self.adv_search.focused_field == 1;
        let f2 = self.adv_search.focused_field == 2;
        let f3 = self.adv_search.focused_field == 3;
        let f4 = self.adv_search.focused_field == 4;
        let f5 = self.adv_search.focused_field == 5;

        // 0. Link or Quick Search
        self.hitboxes.search_field_link = chunks[0];
        let link_display = if self.input_text.is_empty() && !f0 {
            "Paste a YouTube, Spotify, or SoundCloud link — or type a song name".to_string()
        } else {
            format!("> {}{}", self.input_text, if f0 { "_" } else { "" })
        };
        let link_p = Paragraph::new(link_display)
            .style(if f0 {
                Style::default()
                    .fg(theme.accent)
                    .add_modifier(Modifier::BOLD)
            } else if self.input_text.is_empty() {
                Style::default().fg(theme.text_dim)
            } else {
                Style::default().fg(theme.text)
            })
            .block(
                Block::default()
                    .title(" Link or Quick Search ")
                    .borders(Borders::ALL)
                    .border_type(BorderType::Rounded)
                    .border_style(Style::default().fg(if f0 {
                        theme.accent
                    } else {
                        theme.primary
                    })),
            );
        f.render_widget(link_p, chunks[0]);

        f.render_widget(
            Paragraph::new(Line::from(Span::styled(
                " Or search by details (optional — best for exact lossless matches):",
                Style::default().fg(theme.text_dim),
            ))),
            chunks[1],
        );

        // 1-3. Artist | Song | Album side-by-side
        let detail_cols = Layout::default()
            .direction(Direction::Horizontal)
            .constraints([
                Constraint::Percentage(34),
                Constraint::Percentage(33),
                Constraint::Percentage(33),
            ])
            .split(chunks[2]);

        self.hitboxes.search_field_artist = detail_cols[0];
        self.hitboxes.search_field_track = detail_cols[1];
        self.hitboxes.search_field_album = detail_cols[2];

        let artist_p = Paragraph::new(format!(
            "> {}{}",
            self.adv_search.artist,
            if f1 { "_" } else { "" }
        ))
        .style(if f1 {
            Style::default()
                .fg(theme.accent)
                .add_modifier(Modifier::BOLD)
        } else {
            Style::default().fg(theme.text)
        })
        .block(
            Block::default()
                .title(" Artist ")
                .borders(Borders::ALL)
                .border_type(BorderType::Rounded)
                .border_style(Style::default().fg(if f1 { theme.accent } else { theme.primary })),
        );
        f.render_widget(artist_p, detail_cols[0]);

        let track_p = Paragraph::new(format!(
            "> {}{}",
            self.adv_search.track,
            if f2 { "_" } else { "" }
        ))
        .style(if f2 {
            Style::default()
                .fg(theme.accent)
                .add_modifier(Modifier::BOLD)
        } else {
            Style::default().fg(theme.text)
        })
        .block(
            Block::default()
                .title(" Song ")
                .borders(Borders::ALL)
                .border_type(BorderType::Rounded)
                .border_style(Style::default().fg(if f2 { theme.accent } else { theme.primary })),
        );
        f.render_widget(track_p, detail_cols[1]);

        let album_p = Paragraph::new(format!(
            "> {}{}",
            self.adv_search.album,
            if f3 { "_" } else { "" }
        ))
        .style(if f3 {
            Style::default()
                .fg(theme.accent)
                .add_modifier(Modifier::BOLD)
        } else {
            Style::default().fg(theme.text)
        })
        .block(
            Block::default()
                .title(" Album ")
                .borders(Borders::ALL)
                .border_type(BorderType::Rounded)
                .border_style(Style::default().fg(if f3 { theme.accent } else { theme.primary })),
        );
        f.render_widget(album_p, detail_cols[2]);

        // 4. Source Mode (clickable radios)
        let engine_block = Block::default()
            .title(" Source Mode ")
            .borders(Borders::ALL)
            .border_type(BorderType::Rounded)
            .border_style(Style::default().fg(if f4 { theme.accent } else { theme.primary }));
        let engine_inner = engine_block.inner(chunks[3]);
        f.render_widget(engine_block, chunks[3]);

        let engine = self.adv_search.target_engine;
        let lbl_lossless = if engine == AcquisitionPolicy::LosslessOnly {
            "(●) Lossless Only"
        } else {
            "( ) Lossless Only"
        };
        let lbl_fallback = if engine == AcquisitionPolicy::Fallback {
            "(●) Best Available (Auto)"
        } else {
            "( ) Best Available (Auto)"
        };
        let lbl_mp3 = if engine == AcquisitionPolicy::StandardMp3 {
            "(●) Web Audio / MP3"
        } else {
            "( ) Web Audio / MP3"
        };

        let mut mx = engine_inner.x + 1;
        let w1 = lbl_lossless.chars().count() as u16;
        self.hitboxes.search_mode_lossless = Rect::new(mx, engine_inner.y, w1, 1);
        mx = mx.saturating_add(w1 + 4);

        let w2 = lbl_fallback.chars().count() as u16;
        self.hitboxes.search_mode_fallback = Rect::new(mx, engine_inner.y, w2, 1);
        mx = mx.saturating_add(w2 + 4);

        let w3 = lbl_mp3.chars().count() as u16;
        self.hitboxes.search_mode_mp3 = Rect::new(mx, engine_inner.y, w3, 1);

        let engine_lines = vec![
            Line::from(vec![
                Span::raw(" "),
                Span::styled(
                    lbl_lossless,
                    if engine == AcquisitionPolicy::LosslessOnly {
                        Style::default()
                            .fg(theme.secondary)
                            .add_modifier(Modifier::BOLD)
                    } else {
                        Style::default().fg(theme.text_dim)
                    },
                ),
                Span::raw("    "),
                Span::styled(
                    lbl_fallback,
                    if engine == AcquisitionPolicy::Fallback {
                        Style::default()
                            .fg(theme.success)
                            .add_modifier(Modifier::BOLD)
                    } else {
                        Style::default().fg(theme.text_dim)
                    },
                ),
                Span::raw("    "),
                Span::styled(
                    lbl_mp3,
                    if engine == AcquisitionPolicy::StandardMp3 {
                        Style::default()
                            .fg(theme.accent)
                            .add_modifier(Modifier::BOLD)
                    } else {
                        Style::default().fg(theme.text_dim)
                    },
                ),
            ]),
            Line::from(vec![
                Span::raw(" "),
                Span::styled(engine.description(), Style::default().fg(theme.text_dim)),
            ]),
        ];
        f.render_widget(Paragraph::new(engine_lines), engine_inner);

        // 5. Output Format & Save Lyrics (all conversion controls in one clean row!)
        let fmt_block = Block::default()
            .title(" Output Format & Options ")
            .borders(Borders::ALL)
            .border_type(BorderType::Rounded)
            .border_style(Style::default().fg(if f5 { theme.accent } else { theme.primary }));
        let fmt_inner = fmt_block.inner(chunks[4]);
        f.render_widget(fmt_block, chunks[4]);

        let fmt_prefix = " Format: ";
        let prev_btn = "[ ◄ ]";
        let fmt_name = format!(" {} ", self.selected_quality.label());
        let next_btn = "[ ► ]";
        let lyr_prefix = "      Save Lyrics: ";
        let lyr_btn = if self.download_lyrics {
            "[ ● ON ]"
        } else {
            "[ ○ OFF ]"
        };

        let mut ox = fmt_inner.x + fmt_prefix.chars().count() as u16;
        let prev_w = prev_btn.chars().count() as u16;
        self.hitboxes.search_format_prev = Rect::new(ox, fmt_inner.y, prev_w, 1);
        ox = ox.saturating_add(prev_w + fmt_name.chars().count() as u16);

        let next_w = next_btn.chars().count() as u16;
        self.hitboxes.search_format_next = Rect::new(ox, fmt_inner.y, next_w, 1);
        ox = ox.saturating_add(next_w + lyr_prefix.chars().count() as u16);

        let lyr_w = lyr_btn.chars().count() as u16;
        self.hitboxes.search_lyrics_toggle = Rect::new(ox, fmt_inner.y, lyr_w, 1);

        let fmt_line = Line::from(vec![
            Span::styled(fmt_prefix, Style::default().fg(theme.text_dim)),
            Span::styled(
                prev_btn,
                Style::default()
                    .fg(theme.secondary)
                    .add_modifier(Modifier::BOLD),
            ),
            Span::styled(
                fmt_name,
                Style::default()
                    .fg(if f5 { theme.accent } else { theme.text })
                    .add_modifier(Modifier::BOLD),
            ),
            Span::styled(
                next_btn,
                Style::default()
                    .fg(theme.secondary)
                    .add_modifier(Modifier::BOLD),
            ),
            Span::styled(lyr_prefix, Style::default().fg(theme.text_dim)),
            Span::styled(
                lyr_btn,
                Style::default()
                    .fg(if self.download_lyrics {
                        theme.success
                    } else {
                        theme.text_dim
                    })
                    .add_modifier(Modifier::BOLD),
            ),
        ]);
        f.render_widget(Paragraph::new(fmt_line), fmt_inner);

        // 6. Clean Centered Action Buttons
        let submit_lbl = " [ Search & Download (Enter) ] ";
        let cancel_lbl = " [ Cancel (Esc) ] ";
        let total_btn_w = submit_lbl.chars().count() + 4 + cancel_lbl.chars().count();
        let btn_start_x = chunks[6].x + chunks[6].width.saturating_sub(total_btn_w as u16) / 2;

        let sub_w = submit_lbl.chars().count() as u16;
        let can_w = cancel_lbl.chars().count() as u16;
        self.hitboxes.search_submit_btn = Rect::new(btn_start_x, chunks[6].y, sub_w, 1);
        self.hitboxes.search_cancel_btn = Rect::new(btn_start_x + sub_w + 4, chunks[6].y, can_w, 1);

        let btn_line = Line::from(vec![
            Span::styled(
                submit_lbl,
                Style::default()
                    .fg(theme.success)
                    .add_modifier(Modifier::BOLD),
            ),
            Span::raw("    "),
            Span::styled(
                cancel_lbl,
                Style::default()
                    .fg(theme.error)
                    .add_modifier(Modifier::BOLD),
            ),
        ]);
        f.render_widget(
            Paragraph::new(btn_line).alignment(Alignment::Center),
            chunks[6],
        );
    }
}
