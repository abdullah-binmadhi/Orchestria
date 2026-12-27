//! Rendering for the Downloader shell, Queue tab, 10-band EQ tab, and Visuals tab.

use ratatui::layout::{Alignment, Constraint, Direction, Layout, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, BorderType, Borders, List, ListItem, Paragraph};

use crate::harvest::soulseek::SoulseekOrchestrator;
use crate::ui::theme::ThemePalette;

use super::state::DownloaderState;
use super::types::{
    safe_truncate, wrap_text_to_chunks, DownloaderHitboxes, DownloaderTab, JobPhase, FREQ_LABELS,
};

impl DownloaderState {
    pub fn render(&mut self, f: &mut ratatui::Frame, area: Rect, theme: &ThemePalette) {
        self.hitboxes = DownloaderHitboxes::default();

        let root_chunks = Layout::default()
            .direction(Direction::Vertical)
            .constraints([
                Constraint::Length(1), // Sleek 1-line action bar (sub-tabs + Search button + Soulseek pill)
                Constraint::Min(10),   // Tab Content Workspace
            ])
            .split(area);

        // 1. Sleek 1-Line Action Bar (replaces both the old 3-line Studio Workspace box & Picture 3)
        let bar_area = root_chunks[0];
        let mut left_spans: Vec<Span> = Vec::new();
        let mut lx = bar_area.x + 1;
        left_spans.push(Span::raw(" "));

        let compact = bar_area.width < 110;
        let subtabs = if compact {
            [
                (DownloaderTab::Queue, "[1]Queue"),
                (DownloaderTab::Library, "[2]Lib"),
                (DownloaderTab::Eq, "[3]EQ"),
                (DownloaderTab::Editor, "[4]Edit"),
                (DownloaderTab::Visuals, "[5]Play"),
            ]
        } else {
            [
                (DownloaderTab::Queue, "[1] Queue"),
                (DownloaderTab::Library, "[2] Library"),
                (DownloaderTab::Eq, "[3] EQ Lab"),
                (DownloaderTab::Editor, "[4] Editor"),
                (DownloaderTab::Visuals, "[5] Player"),
            ]
        };
        for (tab, label) in subtabs {
            let active = self.active_tab == tab;
            let text = if compact {
                label.to_string()
            } else {
                format!(" {} ", label)
            };
            let w = text.chars().count() as u16;
            let rect = Rect::new(
                lx,
                bar_area.y,
                w.min(bar_area.x + bar_area.width - lx.min(bar_area.x + bar_area.width)),
                1,
            );
            match tab {
                DownloaderTab::Queue => self.hitboxes.tab_queue = rect,
                DownloaderTab::Library => self.hitboxes.tab_library = rect,
                DownloaderTab::Eq => self.hitboxes.tab_eq = rect,
                DownloaderTab::Editor => self.hitboxes.tab_editor = rect,
                DownloaderTab::Visuals => self.hitboxes.tab_visuals = rect,
            }
            let style = if active {
                Style::default()
                    .fg(theme.accent)
                    .add_modifier(Modifier::BOLD)
            } else {
                Style::default().fg(theme.text_dim)
            };
            left_spans.push(Span::styled(text, style));
            left_spans.push(Span::raw(" "));
            lx = lx.saturating_add(w + 1);
        }

        // Right side: [ + Search & Download (S) ] and [ ● Soulseek: @user ]
        let search_btn_label = " [ + Search & Download (S) ] ";
        let is_soulseek_online = SoulseekOrchestrator::global().is_online();
        let (slsk_label, slsk_color) = if is_soulseek_online {
            if let Some(ref u) = self.active_soulseek_user {
                (
                    format!(" [ ● Soulseek: @{} ] ", safe_truncate(u, 14)),
                    theme.success,
                )
            } else {
                (" [ ● Soulseek: Online ] ".to_string(), theme.success)
            }
        } else {
            (" [ ○ Soulseek: Sign In ] ".to_string(), theme.warning)
        };

        let search_w = search_btn_label.chars().count() as u16;
        let slsk_w = slsk_label.chars().count() as u16;
        let right_total_w = search_w + 1 + slsk_w + 1;

        if bar_area.width > lx.saturating_sub(bar_area.x) + right_total_w {
            let right_start_x = bar_area.x + bar_area.width - right_total_w;
            let gap = right_start_x.saturating_sub(lx) as usize;
            left_spans.push(Span::raw(" ".repeat(gap)));

            self.hitboxes.btn_search_download = Rect::new(right_start_x, bar_area.y, search_w, 1);
            left_spans.push(Span::styled(
                search_btn_label,
                Style::default()
                    .fg(theme.secondary)
                    .add_modifier(Modifier::BOLD),
            ));
            left_spans.push(Span::raw(" "));

            let slsk_x = right_start_x + search_w + 1;
            self.hitboxes.btn_soulseek_account = Rect::new(slsk_x, bar_area.y, slsk_w, 1);
            left_spans.push(Span::styled(
                slsk_label,
                Style::default().fg(slsk_color).add_modifier(Modifier::BOLD),
            ));
        } else if bar_area.width > lx.saturating_sub(bar_area.x) + search_w + 1 {
            let right_start_x = bar_area.x + bar_area.width - search_w - 1;
            let gap = right_start_x.saturating_sub(lx) as usize;
            left_spans.push(Span::raw(" ".repeat(gap)));
            self.hitboxes.btn_search_download = Rect::new(right_start_x, bar_area.y, search_w, 1);
            left_spans.push(Span::styled(
                search_btn_label,
                Style::default()
                    .fg(theme.secondary)
                    .add_modifier(Modifier::BOLD),
            ));
        }

        f.render_widget(Paragraph::new(Line::from(left_spans)), bar_area);

        // 2. Tab Content Routing
        match self.active_tab {
            DownloaderTab::Queue => self.render_queue_tab(f, root_chunks[1], theme),
            DownloaderTab::Library => self.render_library_tab(f, root_chunks[1], theme),
            DownloaderTab::Eq => self.render_eq_tab(f, root_chunks[1], theme),
            DownloaderTab::Editor => self.render_editor_tab(f, root_chunks[1], theme),
            DownloaderTab::Visuals => self.render_visuals_tab(f, root_chunks[1], theme),
        }

        // 3. Modals & Overlays
        if self.export_modal.is_open {
            self.render_export_modal(f, area, theme);
        } else if self.adv_search.is_open {
            self.render_advanced_search_modal(f, area, theme);
        } else if self.picker.is_open {
            self.render_lossless_selector_modal(f, area, theme);
        } else if self.seed_expansion.is_open {
            self.render_seed_expansion_modal(f, area, theme);
        } else if self.show_query_override_modal {
            self.render_query_override_modal(f, area, theme);
        }
    }

    fn render_queue_tab(&mut self, f: &mut ratatui::Frame, area: Rect, theme: &ThemePalette) {
        let chunks = Layout::default()
            .direction(Direction::Vertical)
            .constraints([
                Constraint::Min(8),    // Downloads Queue (maximum breathing room!)
                Constraint::Length(5), // Plain-English Audio Quality Check
            ])
            .split(area);

        // 1. Downloads Queue
        let queue_title = if self.queue.jobs.is_empty() {
            " Downloads Queue ".to_string()
        } else {
            format!(" Downloads Queue ({}) ", self.queue.jobs.len())
        };
        let table_block = Block::default()
            .title(Span::styled(
                queue_title,
                Style::default()
                    .fg(theme.secondary)
                    .add_modifier(Modifier::BOLD),
            ))
            .borders(Borders::ALL)
            .border_type(BorderType::Rounded)
            .border_style(Style::default().fg(theme.border));
        let table_inner = table_block.inner(chunks[0]);
        f.render_widget(table_block, chunks[0]);
        self.hitboxes.queue_list_area = table_inner;
        self.hitboxes.queue_row_rects.clear();

        if self.queue.jobs.is_empty() {
            let empty_text = vec![
                Line::from(""),
                Line::from(vec![Span::styled(
                    "   No downloads yet.",
                    Style::default().fg(theme.text).add_modifier(Modifier::BOLD),
                )]),
                Line::from(vec![
                    Span::styled("   Click ", Style::default().fg(theme.text_dim)),
                    Span::styled(
                        "[ + Search & Download (S) ]",
                        Style::default()
                            .fg(theme.secondary)
                            .add_modifier(Modifier::BOLD),
                    ),
                    Span::styled(" above, press ", Style::default().fg(theme.text_dim)),
                    Span::styled(
                        "S",
                        Style::default()
                            .fg(theme.accent)
                            .add_modifier(Modifier::BOLD),
                    ),
                    Span::styled(
                        ", or paste any music link to begin.",
                        Style::default().fg(theme.text_dim),
                    ),
                ]),
                Line::from(vec![Span::styled(
                    "   Right-click anywhere for quick actions.",
                    Style::default().fg(theme.text_dim),
                )]),
            ];
            f.render_widget(Paragraph::new(empty_text), table_inner);
        } else {
            let mut item_heights: Vec<u16> = Vec::with_capacity(self.queue.jobs.len());
            let items: Vec<ListItem> = self
                .queue
                .jobs
                .iter()
                .enumerate()
                .map(|(i, j)| {
                    let is_sel = i == self.queue.selected_idx;
                    let phase_color = match j.phase {
                        JobPhase::Completed => theme.success,
                        JobPhase::Failed(_) => theme.error,
                        JobPhase::Downloading | JobPhase::Auditing => theme.accent,
                        _ => theme.text_dim,
                    };

                    let prefix = if is_sel { "> " } else { "  " };
                    let avail_w = table_inner.width as usize;
                    let (bar_width, title_col_w) = if avail_w < 95 {
                        (10, avail_w.saturating_sub(74).clamp(14, 30))
                    } else if avail_w < 120 {
                        (14, avail_w.saturating_sub(78).clamp(20, 36))
                    } else {
                        (16, avail_w.saturating_sub(82).clamp(24, 48))
                    };
                    let filled = ((j.progress / 100.0) * bar_width as f32) as usize;
                    let bar = format!(
                        "[{}{}]",
                        "=".repeat(filled.min(bar_width)),
                        " ".repeat(bar_width.saturating_sub(filled))
                    );

                    let disp_chars: Vec<char> = j.display_name.chars().collect();
                    let display_title = if disp_chars.len() <= title_col_w {
                        format!("{:<w$}", j.display_name, w = title_col_w)
                    } else {
                        let now_ms = std::time::SystemTime::now()
                            .duration_since(std::time::UNIX_EPOCH)
                            .map(|d| d.as_millis() as u64)
                            .unwrap_or(0);
                        let tape_content = format!("{}    ***    ", j.display_name);
                        let chars: Vec<char> = tape_content.chars().collect();
                        let tape_len = chars.len();
                        let step = (now_ms / 200) as usize;
                        let offset = step % tape_len;
                        let mut window = String::with_capacity(title_col_w);
                        for k in 0..title_col_w {
                            window.push(chars[(offset + k) % tape_len]);
                        }
                        window
                    };

                    let main_line = format!(
                        "{}#{:<2} {} {:<12} {:<14} {:>4.0}% {} {:<10} {}",
                        prefix,
                        j.id,
                        display_title,
                        j.quality.label(),
                        j.phase.short_label(),
                        j.progress,
                        bar,
                        j.speed,
                        j.eta
                    );

                    let mut item_lines = vec![Line::from(main_line)];

                    if let JobPhase::Failed(ref err) = j.phase {
                        let avail_w = (table_inner.width as usize).saturating_sub(12).max(35);
                        let err_chunks = wrap_text_to_chunks(err, avail_w);
                        for (c_idx, chk) in err_chunks.iter().enumerate() {
                            let pfx = if c_idx == 0 {
                                "      └─ Error: "
                            } else {
                                "                "
                            };
                            item_lines.push(Line::from(vec![
                                Span::styled(
                                    pfx,
                                    Style::default()
                                        .fg(theme.error)
                                        .add_modifier(Modifier::BOLD),
                                ),
                                Span::styled(chk.clone(), Style::default().fg(theme.error)),
                            ]));
                        }
                    }

                    item_heights.push(item_lines.len() as u16);

                    let style = if is_sel {
                        Style::default()
                            .fg(theme.accent)
                            .add_modifier(Modifier::BOLD)
                    } else {
                        Style::default().fg(phase_color)
                    };

                    ListItem::new(item_lines).style(style)
                })
                .collect();

            let list = List::new(items).highlight_style(
                Style::default()
                    .fg(theme.accent)
                    .add_modifier(Modifier::BOLD),
            );
            f.render_stateful_widget(list, table_inner, &mut self.queue.list_state);

            // Record exact visible row rectangles for left-click & right-click hit-testing
            let offset = self.queue.list_state.offset();
            let mut cur_y = table_inner.y;
            let max_y = table_inner.y + table_inner.height;
            for (idx, h) in item_heights.iter().enumerate().skip(offset) {
                if cur_y >= max_y {
                    break;
                }
                let clipped_h = (*h).min(max_y.saturating_sub(cur_y));
                self.hitboxes.queue_row_rects.push((
                    Rect::new(table_inner.x, cur_y, table_inner.width, clipped_h),
                    idx,
                ));
                cur_y = cur_y.saturating_add(*h);
            }
        }

        // 2. Plain-English Audio Quality Check Pane
        let is_failed = self
            .queue
            .jobs
            .get(self.queue.selected_idx)
            .map(|j| matches!(j.phase, JobPhase::Failed(_)))
            .unwrap_or(false);
        let (audit_title, audit_border_color) = if is_failed {
            (" Download Issue ", theme.error)
        } else {
            (" Audio Quality Check ", theme.secondary)
        };

        let audit_block = Block::default()
            .title(audit_title)
            .borders(Borders::ALL)
            .border_type(BorderType::Rounded)
            .border_style(Style::default().fg(audit_border_color));
        let audit_inner = audit_block.inner(chunks[1]);
        f.render_widget(audit_block, chunks[1]);

        let audit_lines = if let Some(job) = self.queue.jobs.get(self.queue.selected_idx) {
            match &job.phase {
                JobPhase::Failed(err) => {
                    let mut lines = vec![Line::from(vec![
                        Span::styled(
                            format!(" Track: {} · {} · ", job.display_name, job.quality.label()),
                            Style::default().fg(theme.text).add_modifier(Modifier::BOLD),
                        ),
                        Span::styled(
                            "Failed",
                            Style::default()
                                .fg(theme.error)
                                .add_modifier(Modifier::BOLD),
                        ),
                    ])];
                    let avail_w = (audit_inner.width as usize).saturating_sub(14).max(35);
                    let err_chunks = wrap_text_to_chunks(err, avail_w);
                    for (idx, chk) in err_chunks.iter().take(2).enumerate() {
                        let pfx = if idx == 0 { " Reason: " } else { "         " };
                        lines.push(Line::from(vec![
                            Span::styled(
                                pfx,
                                Style::default()
                                    .fg(theme.error)
                                    .add_modifier(Modifier::BOLD),
                            ),
                            Span::styled(chk.clone(), Style::default().fg(theme.text)),
                        ]));
                    }
                    lines
                }
                _ => {
                    let verdict = job
                        .spectral_verdict
                        .as_deref()
                        .unwrap_or("Waiting for download to finish...");
                    vec![
                        Line::from(vec![Span::styled(
                            format!(" Selected: {}  ({})", job.display_name, job.quality.label()),
                            Style::default().fg(theme.text).add_modifier(Modifier::BOLD),
                        )]),
                        Line::from(vec![
                            Span::styled(" Result:   ", Style::default().fg(theme.text_dim)),
                            Span::styled(
                                verdict,
                                Style::default().fg(
                                    if verdict.contains("TRUE") || verdict.contains("Authentic") {
                                        theme.success
                                    } else {
                                        theme.warning
                                    },
                                ),
                            ),
                        ]),
                    ]
                }
            }
        } else {
            vec![Line::from(vec![Span::styled(
                " Select a track in the queue to check its audio quality and tags.",
                Style::default().fg(theme.text_dim),
            )])]
        };

        f.render_widget(Paragraph::new(audit_lines), audit_inner);
    }

    fn render_eq_tab(&mut self, f: &mut ratatui::Frame, area: Rect, theme: &ThemePalette) {
        let chunks = Layout::default()
            .direction(Direction::Vertical)
            .constraints([
                Constraint::Length(3), // Live Mini Transport + [X Export EQ] bar
                Constraint::Length(3), // Top EQ Status & Master Switch bar
                Constraint::Min(10),   // 10-Band Sliders Rails
            ])
            .split(area);

        // 0. Live Lab Track Mini Transport + Export Button
        self.render_mini_transport_bar(f, chunks[0], theme, true);

        // 1. Status Bar
        let bypass_str = if self.eq.bypass {
            "[BYPASSED (FLAT)]"
        } else {
            "[ACTIVE]"
        };
        let bypass_color = if self.eq.bypass {
            theme.warning
        } else {
            theme.success
        };
        let hpf_str = if self.eq.hpf_30hz {
            "ON (Sub-bass Cut)"
        } else {
            "OFF"
        };
        let air_str = if self.eq.air_boost {
            "ON (+3dB @ 16kHz)"
        } else {
            "OFF"
        };

        let dac_flavor = crate::dsp::volume_storage::load_dac_flavor_setting();

        let status_spans = vec![
            Span::styled(
                " MASTER EQ STATUS: ",
                Style::default().fg(theme.text).add_modifier(Modifier::BOLD),
            ),
            Span::styled(
                bypass_str,
                Style::default()
                    .fg(bypass_color)
                    .add_modifier(Modifier::BOLD),
            ),
            Span::raw("   |   "),
            Span::styled("DAC: ", Style::default().fg(theme.text_dim)),
            Span::styled(
                format!("[{}]", dac_flavor.short_label()),
                Style::default()
                    .fg(theme.secondary)
                    .add_modifier(Modifier::BOLD),
            ),
            Span::raw("   |   "),
            Span::styled("30Hz HPF: ", Style::default().fg(theme.text_dim)),
            Span::styled(
                hpf_str,
                Style::default().fg(if self.eq.hpf_30hz {
                    theme.accent
                } else {
                    theme.text_dim
                }),
            ),
            Span::raw("   |   "),
            Span::styled("Air Boost: ", Style::default().fg(theme.text_dim)),
            Span::styled(
                air_str,
                Style::default().fg(if self.eq.air_boost {
                    theme.accent
                } else {
                    theme.text_dim
                }),
            ),
            Span::raw("   |   "),
            Span::styled(
                format!("Focus Band: {}", FREQ_LABELS[self.eq.selected_band]),
                Style::default()
                    .fg(theme.primary)
                    .add_modifier(Modifier::BOLD),
            ),
        ];

        let p_status = Paragraph::new(Line::from(status_spans)).block(
            Block::default()
                .borders(Borders::ALL)
                .border_style(Style::default().fg(theme.primary)),
        );
        let st_y = chunks[1].y + 1;
        let st_x = chunks[1].x + 1;
        let bypass_x = st_x + " MASTER EQ STATUS: ".chars().count() as u16;
        let bypass_w = bypass_str.chars().count() as u16;
        self.hitboxes.eq_bypass_btn = Rect::new(bypass_x, st_y, bypass_w, 1);
        let after_dac_x = bypass_x
            + bypass_w
            + "   |   DAC: ".chars().count() as u16
            + format!("[{}]", dac_flavor.short_label()).chars().count() as u16
            + "   |   ".chars().count() as u16;
        let hpf_full_w = ("30Hz HPF: ".chars().count() + hpf_str.chars().count()) as u16;
        self.hitboxes.eq_hpf_btn = Rect::new(after_dac_x, st_y, hpf_full_w, 1);
        let air_x = after_dac_x + hpf_full_w + "   |   ".chars().count() as u16;
        let air_full_w = ("Air Boost: ".chars().count() + air_str.chars().count()) as u16;
        self.hitboxes.eq_air_btn = Rect::new(air_x, st_y, air_full_w, 1);
        f.render_widget(p_status, chunks[1]);

        // 2. 10 Vertical Bands
        let bands_block = Block::default()
            .title(" 10-BAND ISO GRAPHIC EQUALIZER RAILS (-12.0 dB to +12.0 dB) ")
            .borders(Borders::ALL)
            .border_style(Style::default().fg(theme.border));
        let bands_inner = bands_block.inner(chunks[2]);
        f.render_widget(bands_block, chunks[2]);

        let col_constraints = vec![Constraint::Ratio(1, 10); 10];
        let cols = Layout::default()
            .direction(Direction::Horizontal)
            .constraints(col_constraints)
            .split(bands_inner);

        for i in 0..10 {
            self.hitboxes.eq_band_cols[i] = cols[i];
            let is_sel = i == self.eq.selected_band;
            let gain = self.eq.band_gains[i];
            let label = FREQ_LABELS[i];

            let border_color = if is_sel { theme.accent } else { theme.border };

            let gain_str = if gain > 0.0 {
                format!("+{:>4.1}dB", gain)
            } else if gain < 0.0 {
                format!("{:>5.1}dB", gain)
            } else {
                "  0.0dB".to_string()
            };

            let gain_color = if self.eq.bypass {
                theme.text_dim
            } else if gain > 0.0 {
                theme.accent
            } else if gain < 0.0 {
                theme.secondary
            } else {
                theme.text
            };

            // Rail graphic calculation (-12dB to +12dB => 25 discrete steps)
            let height = cols[i].height.saturating_sub(4) as usize;
            let mut rail_lines = Vec::new();

            // Generate visual slider track
            let norm_gain = ((gain + 12.0) / 24.0).clamp(0.0, 1.0);
            let knob_pos = if height > 0 {
                ((1.0 - norm_gain) * (height.saturating_sub(1) as f32)).round() as usize
            } else {
                0
            };

            for row in 0..height {
                let track_char = if row == knob_pos {
                    "[#]"
                } else if row == height / 2 {
                    "---"
                } else {
                    " | "
                };

                let style = if row == knob_pos {
                    Style::default()
                        .fg(if is_sel { theme.accent } else { theme.primary })
                        .add_modifier(Modifier::BOLD)
                } else if row == height / 2 {
                    Style::default().fg(theme.border)
                } else {
                    Style::default().fg(theme.text_dim)
                };

                rail_lines.push(Line::from(vec![Span::styled(track_char, style)]));
            }

            // Top frequency header + gain text
            let col_block = Block::default()
                .title(label)
                .borders(Borders::ALL)
                .border_style(Style::default().fg(border_color));
            let col_inner = col_block.inner(cols[i]);
            f.render_widget(col_block, cols[i]);

            let col_chunks = Layout::default()
                .direction(Direction::Vertical)
                .constraints([
                    Constraint::Length(1), // Gain readout
                    Constraint::Min(1),    // Slider track
                ])
                .split(col_inner);

            let p_gain = Paragraph::new(gain_str).alignment(Alignment::Center).style(
                Style::default().fg(gain_color).add_modifier(if is_sel {
                    Modifier::BOLD
                } else {
                    Modifier::empty()
                }),
            );
            f.render_widget(p_gain, col_chunks[0]);

            let p_rail = Paragraph::new(rail_lines).alignment(Alignment::Center);
            f.render_widget(p_rail, col_chunks[1]);
        }
    }

    fn render_visuals_tab(&mut self, f: &mut ratatui::Frame, area: Rect, theme: &ThemePalette) {
        let block = Block::default()
            .title(" Audio Player & Live Spectrum ")
            .borders(Borders::ALL)
            .border_type(BorderType::Rounded)
            .border_style(Style::default().fg(theme.primary));
        let inner = block.inner(area);
        f.render_widget(block, area);

        let chunks = Layout::default()
            .direction(Direction::Vertical)
            .constraints([
                Constraint::Length(5), // Track Info & Playback Position Seek Bar
                Constraint::Min(9),    // Real-Time 32-Band FFT Spectrum Analyzer
                Constraint::Length(4), // Composite EQ Response Curve
            ])
            .split(inner);

        // 1. Track Info & Seek Bar
        let loaded_info = self.player.track_info();
        let selected_job = self.queue.jobs.get(self.queue.selected_idx);
        let track_title = loaded_info
            .as_ref()
            .map(|i| i.title.clone())
            .or_else(|| selected_job.map(|j| j.display_name.clone()))
            .unwrap_or_else(|| "No track loaded".to_string());
        let format_label = loaded_info
            .as_ref()
            .map(|i| i.format.clone())
            .or_else(|| selected_job.map(|j| j.quality.label().to_string()))
            .unwrap_or_else(|| "Lossless FLAC / High-Res Audio".to_string());
        let album_nav_hint = if self.active_album_context.is_some() {
            " | [/] Prev/Next"
        } else {
            ""
        };
        let (cur_sec, total_sec) = self.player.position();
        let is_playing = self.player.is_playing();

        let state_span = if is_playing {
            Span::styled(
                " [PLAYING] ",
                Style::default()
                    .fg(theme.success)
                    .add_modifier(Modifier::BOLD),
            )
        } else {
            Span::styled(
                " [PAUSED]  ",
                Style::default()
                    .fg(theme.warning)
                    .add_modifier(Modifier::BOLD),
            )
        };

        let cur_str = format!("{:02}:{:02}", (cur_sec as u64) / 60, (cur_sec as u64) % 60);
        let total_str = format!(
            "{:02}:{:02}",
            (total_sec as u64) / 60,
            (total_sec as u64) % 60
        );
        let ratio = if total_sec > 0.0 {
            (cur_sec / total_sec).clamp(0.0, 1.0)
        } else {
            0.0
        };

        let bar_width = (chunks[0].width as usize).saturating_sub(38).max(10);
        let filled = ((ratio * bar_width as f32).round() as usize).min(bar_width);
        let empty = bar_width.saturating_sub(filled);

        let vol = self.player.volume_pct();
        let vol_gauge = if vol == 0 {
            Span::styled(
                " [VOL: MUTED] ",
                Style::default()
                    .fg(Color::Yellow)
                    .add_modifier(Modifier::BOLD),
            )
        } else {
            Span::styled(
                format!(" [VOL: {:3}%] ", vol),
                Style::default()
                    .fg(theme.primary)
                    .add_modifier(Modifier::BOLD),
            )
        };

        let header_lines = vec![
            Line::from(vec![
                state_span,
                vol_gauge,
                Span::styled(
                    format!("Track: {} ", track_title),
                    Style::default().fg(theme.text).add_modifier(Modifier::BOLD),
                ),
                Span::styled(
                    format!("| Format: {}{}", format_label, album_nav_hint),
                    Style::default().fg(theme.text_dim),
                ),
            ]),
            Line::from(vec![
                Span::styled(" Position: ", Style::default().fg(theme.text_dim)),
                Span::styled(
                    format!("{}/{} ", cur_str, total_str),
                    Style::default()
                        .fg(theme.accent)
                        .add_modifier(Modifier::BOLD),
                ),
                Span::styled("[", Style::default().fg(theme.border)),
                Span::styled("█".repeat(filled), Style::default().fg(theme.primary)),
                Span::styled("░".repeat(empty), Style::default().fg(theme.text_dim)),
                Span::styled(
                    format!("] {:.1}%", ratio * 100.0),
                    Style::default().fg(theme.text),
                ),
            ]),
        ];
        let p_header = Paragraph::new(header_lines).block(
            Block::default()
                .title(" PLAYBACK STATUS & AUDITION TIMELINE ")
                .borders(Borders::ALL)
                .border_style(Style::default().fg(theme.border)),
        );
        let ph_x = chunks[0].x + 1;
        let ph_y = chunks[0].y + 1;
        self.hitboxes.player_state_btn = Rect::new(ph_x, ph_y, 11, 1);
        self.hitboxes.player_vol_btn = Rect::new(ph_x + 11, ph_y, 14, 1);
        let seek_prefix_w =
            (" Position: ".chars().count() + cur_str.len() + 1 + total_str.len() + 2) as u16;
        self.hitboxes.player_seek_bar = Rect::new(
            ph_x + seek_prefix_w,
            ph_y + 1,
            (bar_width as u16).saturating_add(2),
            1,
        );
        f.render_widget(p_header, chunks[0]);

        // 2. Real-Time 32-Band FFT Frequency Spectrum Analyzer (Dynamically scaled across full terminal width)
        let spec_height = (chunks[1].height as usize).saturating_sub(3).max(4);
        let mut spec_lines = Vec::new();
        let inner_w = (chunks[1].width as usize).saturating_sub(2);
        let num_bands = 32;
        let col_width = (inner_w / num_bands).max(3);
        let total_graph_w = col_width * num_bands;
        let excess = inner_w.saturating_sub(total_graph_w);
        let left_pad = excess / 2;
        let bar_w = col_width.saturating_sub(1).max(2);

        // Top to bottom rendering of spectral bars
        for row in (1..=spec_height).rev() {
            let row_thresh = (row as f32) / (spec_height as f32);
            let mut spans = Vec::new();
            if left_pad > 0 {
                spans.push(Span::raw(" ".repeat(left_pad)));
            }

            for &db in &self.live_spectrum {
                // dB ranges from -60.0 dBFS to 0.0 dBFS
                let norm = ((db + 60.0) / 60.0).clamp(0.0, 1.0);
                let prev_thresh = ((row - 1) as f32) / (spec_height as f32);

                let cell_style = if row_thresh > 0.8 {
                    Style::default()
                        .fg(theme.accent)
                        .add_modifier(Modifier::BOLD)
                } else if row_thresh > 0.4 {
                    Style::default().fg(theme.primary)
                } else {
                    Style::default().fg(theme.secondary)
                };

                if norm >= row_thresh {
                    spans.push(Span::styled("█".repeat(bar_w), cell_style));
                } else if norm > prev_thresh {
                    let sub =
                        ((norm - prev_thresh) / (row_thresh - prev_thresh) * 7.0).round() as usize;
                    let blocks = [' ', '▂', '▃', '▄', '▅', '▆', '▇', '█'];
                    let ch = blocks[sub.min(7)];
                    spans.push(Span::styled(ch.to_string().repeat(bar_w), cell_style));
                } else {
                    spans.push(Span::styled(
                        "·".repeat(bar_w),
                        Style::default().fg(theme.border),
                    ));
                }
                spans.push(Span::raw(" "));
            }
            spec_lines.push(Line::from(spans));
        }

        // Add frequency labels along bottom axis dynamically aligned to bar centers
        let markers: &[(&str, usize)] = &[
            ("20Hz", 0),
            ("31Hz", 2),
            ("50Hz", 4),
            ("80Hz", 6),
            ("125Hz", 8),
            ("200Hz", 10),
            ("315Hz", 12),
            ("500Hz", 14),
            ("800Hz", 16),
            ("1k", 17),
            ("1.6k", 19),
            ("2.5k", 21),
            ("4k", 23),
            ("6.3k", 25),
            ("10k", 27),
            ("16k", 29),
            ("20k", 31),
        ];

        let mut axis_chars = vec![' '; inner_w];
        let mut last_end = 0;
        for &(label, band_idx) in markers {
            if band_idx >= num_bands {
                continue;
            }
            let center = left_pad + band_idx * col_width + (bar_w / 2);
            let start = center.saturating_sub(label.len() / 2);
            let end = start + label.len();
            if start >= last_end && end <= inner_w {
                for (ci, c) in label.chars().enumerate() {
                    axis_chars[start + ci] = c;
                }
                last_end = end + 1;
            }
        }
        let axis_labels: String = axis_chars.into_iter().collect();
        spec_lines.push(Line::from(vec![Span::styled(
            axis_labels,
            Style::default().fg(theme.text_dim),
        )]));

        let p_spec = Paragraph::new(spec_lines).block(
            Block::default()
                .title(" LIVE 32-BAND FFT FREQUENCY SPECTRUM ANALYZER ")
                .borders(Borders::ALL)
                .border_style(Style::default().fg(theme.secondary)),
        );
        f.render_widget(p_spec, chunks[1]);

        // 3. Composite EQ Frequency Curve
        let mut curve_spans = Vec::new();
        curve_spans.push(Span::styled("Curve: ", Style::default().fg(theme.text_dim)));
        for (i, &gain) in self.eq.band_gains.iter().enumerate() {
            let label = FREQ_LABELS[i];
            let dot = if self.eq.bypass {
                "---"
            } else if gain > 3.0 {
                "^^^"
            } else if gain > 0.0 {
                "---"
            } else if gain < -3.0 {
                "vvv"
            } else if gain < 0.0 {
                "___"
            } else {
                "---"
            };
            let color = if self.eq.bypass {
                theme.text_dim
            } else if gain > 0.0 {
                theme.accent
            } else if gain < 0.0 {
                theme.secondary
            } else {
                theme.primary
            };
            curve_spans.push(Span::styled(
                format!("{}:{} ", label, dot),
                Style::default().fg(color),
            ));
        }

        let filter_status = Line::from(vec![
            Span::styled("  HPF 30Hz: ", Style::default().fg(theme.text_dim)),
            Span::styled(
                if self.eq.hpf_30hz {
                    "[18dB/oct Sub Cut ACTIVE]"
                } else {
                    "[Bypassed]"
                },
                Style::default().fg(if self.eq.hpf_30hz {
                    theme.primary
                } else {
                    theme.text_dim
                }),
            ),
            Span::styled("  |  Air Boost: ", Style::default().fg(theme.text_dim)),
            Span::styled(
                if self.eq.air_boost {
                    "[+3.0dB @ 16kHz ACTIVE]"
                } else {
                    "[Bypassed]"
                },
                Style::default().fg(if self.eq.air_boost {
                    theme.accent
                } else {
                    theme.text_dim
                }),
            ),
            Span::styled("  |  EQ Status: ", Style::default().fg(theme.text_dim)),
            Span::styled(
                if self.eq.bypass {
                    "[BYPASSED (Flat)]"
                } else {
                    "[ACTIVE AUDITION]"
                },
                Style::default().fg(if self.eq.bypass {
                    theme.warning
                } else {
                    theme.success
                }),
            ),
        ]);

        let p_curve = Paragraph::new(vec![Line::from(curve_spans), filter_status]).block(
            Block::default()
                .title(" EQ Curve & Filters ")
                .borders(Borders::ALL)
                .border_type(BorderType::Rounded)
                .border_style(Style::default().fg(theme.border)),
        );
        f.render_widget(p_curve, chunks[2]);
    }
}
