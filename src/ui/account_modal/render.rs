use super::*;

impl AccountSyncModal {
    pub fn render(&mut self, f: &mut ratatui::Frame, area: Rect, theme: &ThemePalette) {
        self.hitboxes = AccountModalHitboxes::default();
        if !self.is_open {
            return;
        }

        let popup_width = 118.min(area.width.saturating_sub(4));
        let popup_height = 32.min(area.height.saturating_sub(2));

        let v_chunks = Layout::default()
            .direction(Direction::Vertical)
            .constraints([
                Constraint::Length((area.height.saturating_sub(popup_height)) / 2),
                Constraint::Length(popup_height),
                Constraint::Min(0),
            ])
            .split(area);

        let h_chunks = Layout::default()
            .direction(Direction::Horizontal)
            .constraints([
                Constraint::Length((area.width.saturating_sub(popup_width)) / 2),
                Constraint::Length(popup_width),
                Constraint::Min(0),
            ])
            .split(v_chunks[1]);

        let modal_area = h_chunks[1];
        self.hitboxes.modal_rect = modal_area;
        f.render_widget(Clear, modal_area);

        let close_lbl = " [ Esc ] ";
        let block = Block::default()
            .title(Span::styled(
                " ♫ Import & Saved Playlists (Zero-App Web Scraper) ",
                Style::default()
                    .fg(theme.accent)
                    .add_modifier(Modifier::BOLD),
            ))
            .title_top(
                Line::from(Span::styled(
                    close_lbl,
                    Style::default()
                        .fg(theme.text_dim)
                        .add_modifier(Modifier::BOLD),
                ))
                .right_aligned(),
            )
            .borders(Borders::ALL)
            .border_type(BorderType::Rounded)
            .border_style(Style::default().fg(theme.primary));

        let close_w = close_lbl.chars().count() as u16;
        if modal_area.width > close_w + 2 {
            self.hitboxes.btn_close = Rect::new(
                modal_area.x + modal_area.width - close_w - 1,
                modal_area.y,
                close_w,
                1,
            );
        }

        let inner = block.inner(modal_area);
        f.render_widget(block, modal_area);

        let sections = Layout::default()
            .direction(Direction::Vertical)
            .constraints([
                Constraint::Length(3), // 0: Universal Paste Link Input + [ + Add & Scrape ]
                Constraint::Length(1), // 1: Services pills + [ Paste: Preview/Auto-Play ] + [ ↻ Sync All ]
                Constraint::Min(10), // 2: 2-Pane Split: Left Saved Playlists (44%), Right Preview Tracks (56%)
                Constraint::Length(2), // 3: Primary Action Buttons + Status line
            ])
            .split(inner);

        let focus_field = self.focused_field;

        // 1. Universal Paste Link Box + Clickable [ + Add & Scrape ]
        let is_paste_focused = focus_field == 8;
        let add_lbl = "[ + Add & Scrape ]";
        let add_w = add_lbl.chars().count() as u16;
        let paste_block = Block::default()
            .borders(Borders::ALL)
            .border_type(BorderType::Rounded)
            .border_style(Style::default().fg(if is_paste_focused {
                theme.accent
            } else {
                theme.border
            }));
        let paste_inner = paste_block.inner(sections[0]);
        f.render_widget(paste_block, sections[0]);

        self.hitboxes.url_input = Rect::new(
            paste_inner.x,
            paste_inner.y,
            paste_inner.width.saturating_sub(add_w + 2),
            1,
        );
        if paste_inner.width > add_w + 1 {
            self.hitboxes.btn_add_scrape = Rect::new(
                paste_inner.x + paste_inner.width - add_w - 1,
                paste_inner.y,
                add_w,
                1,
            );
        }

        let prefix = " Paste Link: ";
        let input_budget = (paste_inner.width as usize)
            .saturating_sub(prefix.chars().count() + add_w as usize + 3)
            .max(12);
        let input_display = if self.paste_url_input.is_empty() {
            if is_paste_focused {
                "Paste Spotify, Apple Music, or YouTube playlist URL..._".to_string()
            } else {
                "Click here to paste any Spotify, Apple Music, or YouTube playlist link..."
                    .to_string()
            }
        } else if is_paste_focused {
            format!(
                "{}_",
                truncate_str(&self.paste_url_input, input_budget.saturating_sub(1))
            )
        } else {
            truncate_str(&self.paste_url_input, input_budget)
        };
        let padded_input = pad_display_str(&input_display, input_budget);
        let input_style = if self.paste_url_input.is_empty() {
            Style::default().fg(theme.text_dim)
        } else if is_paste_focused {
            Style::default()
                .fg(theme.accent)
                .add_modifier(Modifier::BOLD)
        } else {
            Style::default().fg(theme.text)
        };

        let paste_line = Line::from(vec![
            Span::styled(
                prefix,
                Style::default()
                    .fg(theme.accent)
                    .add_modifier(Modifier::BOLD),
            ),
            Span::styled(padded_input, input_style),
            Span::raw("  "),
            Span::styled(
                add_lbl,
                Style::default()
                    .fg(theme.success)
                    .add_modifier(Modifier::BOLD),
            ),
        ]);
        f.render_widget(Paragraph::new(paste_line), paste_inner);

        // 2. Services Pills + [ Paste: Preview/Auto-Play ] + [ ↻ Sync All ]
        let mode_lbl = format!("[ Paste: {} ▾ ]", self.playlist_paste_mode.short_label());
        let sync_all_lbl = "[ ↻ Sync All ]";
        let services_left = " Services: ● Spotify  ● Apple Music  ● YouTube Music  │  ";
        let max_s1_x = sections[1].x.saturating_add(sections[1].width);
        let mut rx = sections[1]
            .x
            .saturating_add(services_left.chars().count() as u16);
        let mode_w = mode_lbl.chars().count() as u16;
        if rx.saturating_add(mode_w) <= max_s1_x {
            self.hitboxes.btn_paste_mode = Rect::new(rx, sections[1].y, mode_w, 1);
        }
        rx = rx.saturating_add(mode_w + 2);
        let sync_w = sync_all_lbl.chars().count() as u16;
        if rx.saturating_add(sync_w) <= max_s1_x {
            self.hitboxes.btn_sync_all = Rect::new(rx, sections[1].y, sync_w, 1);
        }

        let bar_line = Line::from(vec![
            Span::styled(" Services: ", Style::default().fg(theme.text_dim)),
            Span::styled("● Spotify", Style::default().fg(Color::Green)),
            Span::raw("  "),
            Span::styled(
                "● Apple Music",
                Style::default().fg(Color::Rgb(255, 80, 100)),
            ),
            Span::raw("  "),
            Span::styled("● YouTube Music", Style::default().fg(Color::LightRed)),
            Span::styled("  │  ", Style::default().fg(theme.text_dim)),
            Span::styled(
                mode_lbl,
                Style::default()
                    .fg(theme.secondary)
                    .add_modifier(Modifier::BOLD),
            ),
            Span::raw("  "),
            Span::styled(
                sync_all_lbl,
                Style::default()
                    .fg(theme.primary)
                    .add_modifier(Modifier::BOLD),
            ),
        ]);
        f.render_widget(Paragraph::new(bar_line), sections[1]);

        // 3. Middle 2-Pane Layout (Left: Saved Playlists 44% | Right: Track Preview 56%)
        let middle_split = Layout::default()
            .direction(Direction::Horizontal)
            .constraints([Constraint::Percentage(44), Constraint::Percentage(56)])
            .split(sections[2]);

        let (checked_playlists_count, checked_songs_count) = self.checked_collections_summary();
        self.render_playlists(f, middle_split[0], theme, checked_playlists_count);
        self.render_preview(f, middle_split[1], theme);
        self.render_footer(
            f,
            sections[3],
            theme,
            inner.width,
            checked_playlists_count,
            checked_songs_count,
        );

        // 5. Link Bank Overlay Drawer (if open via [B])
        if self.link_bank_modal.is_open {
            self.link_bank_modal.render(f, area, theme);
        }
    }

    fn render_playlists(
        &mut self,
        f: &mut ratatui::Frame,
        area: Rect,
        theme: &ThemePalette,
        checked_playlists_count: usize,
    ) {
        // 3A. Left Pane: Saved Playlists (with multi-select checkboxes!)
        let is_left_focused = self.focused_field == 6;
        let left_title = if self.discovered_collections.is_empty() {
            " Saved Playlists (0) ".to_string()
        } else {
            format!(
                " Saved Playlists ({} of {} selected) ",
                checked_playlists_count,
                self.discovered_collections.len()
            )
        };
        let col_block = Block::default()
            .title(Span::styled(
                left_title,
                Style::default()
                    .fg(if is_left_focused {
                        theme.accent
                    } else {
                        theme.primary
                    })
                    .add_modifier(Modifier::BOLD),
            ))
            .borders(Borders::ALL)
            .border_type(BorderType::Rounded)
            .border_style(Style::default().fg(if is_left_focused {
                theme.accent
            } else {
                theme.border
            }));
        let col_inner = col_block.inner(area);
        f.render_widget(col_block, area);

        let left_chunks = Layout::default()
            .direction(Direction::Vertical)
            .constraints([Constraint::Min(4), Constraint::Length(1)])
            .split(col_inner);
        self.hitboxes.playlist_list_area = left_chunks[0];

        if self.discovered_collections.is_empty() {
            let msg = if self.is_scanning || self.is_syncing {
                "Scraping playlists in background..."
            } else {
                "No saved playlists yet.\nPaste any Spotify, Apple Music,\nor YouTube playlist link above!"
            };
            f.render_widget(
                Paragraph::new(msg)
                    .style(Style::default().fg(theme.text_dim))
                    .alignment(Alignment::Center),
                left_chunks[0],
            );
        } else {
            let visible_h = left_chunks[0].height as usize;
            let items: Vec<ListItem> = self
                .discovered_collections
                .iter()
                .enumerate()
                .map(|(idx, col)| {
                    let is_sel = idx == self.selected_collection_idx;
                    let chk = if col.is_selected { "[✓] " } else { "[ ] " };
                    let (badge, badge_color) = match col.service {
                        StreamingService::YouTubeMusic => ("[YT] ", Color::LightRed),
                        StreamingService::AppleMusic => ("[AM] ", Color::Rgb(255, 80, 100)),
                        StreamingService::Spotify => ("[SP] ", Color::Green),
                        _ => ("[PL] ", theme.text_dim),
                    };
                    let raw_title = col
                        .title
                        .replace("Spotify Target Playlist", "Spotify Playlist")
                        .replace("Spotify Target Album", "Spotify Album")
                        .replace("Spotify Collection: ", "")
                        .replace("YouTube Custom Playlist", "YouTube Playlist")
                        .replace("Apple Music Shared Collection", "Apple Music Playlist")
                        .replace("YT Music: ", "")
                        .replace("Music.app: ", "");
                    let clean_title = raw_title.trim();

                    let is_fetching = self.active_fetches.contains(&col.id);
                    let status_str = if is_fetching {
                        "◌ Scraping..".to_string()
                    } else if col.track_count > 0 {
                        format!("● {} songs", col.track_count)
                    } else {
                        "○ Ready".to_string()
                    };
                    let status_w = status_str.chars().count();
                    // Account for "▸ " (2) + "[✓] " (4) + "[SP] " (5) + " " (1) + status_w
                    let max_name_len = (left_chunks[0].width as usize)
                        .saturating_sub(2 + 4 + 5 + status_w + 2)
                        .max(6);
                    let display_title = pad_display_str(clean_title, max_name_len);

                    let status_style = if is_fetching {
                        Style::default()
                            .fg(theme.secondary)
                            .add_modifier(Modifier::BOLD)
                    } else if col.track_count > 0 {
                        Style::default().fg(Color::Green)
                    } else {
                        Style::default().fg(theme.text_dim)
                    };

                    let line = Line::from(vec![
                        Span::styled(
                            if is_sel { "▸ " } else { "  " },
                            Style::default()
                                .fg(theme.accent)
                                .add_modifier(Modifier::BOLD),
                        ),
                        Span::styled(
                            chk,
                            Style::default()
                                .fg(if col.is_selected {
                                    theme.success
                                } else {
                                    theme.text_dim
                                })
                                .add_modifier(Modifier::BOLD),
                        ),
                        Span::styled(
                            badge,
                            Style::default()
                                .fg(badge_color)
                                .add_modifier(Modifier::BOLD),
                        ),
                        Span::styled(
                            display_title,
                            if is_sel {
                                Style::default()
                                    .fg(theme.accent)
                                    .add_modifier(Modifier::BOLD)
                            } else if col.is_selected {
                                Style::default().fg(theme.text)
                            } else {
                                Style::default().fg(theme.text_dim)
                            },
                        ),
                        Span::raw(" "),
                        Span::styled(status_str, status_style),
                    ]);
                    ListItem::new(line)
                })
                .collect();

            f.render_stateful_widget(
                List::new(items),
                left_chunks[0],
                &mut self.collection_list_state,
            );

            // Record exact hitboxes AFTER render_stateful_widget so ListState::offset() is up-to-date!
            let post_offset = self.collection_list_state.offset();
            let chk_hit_w = 6u16.min(left_chunks[0].width);
            for row_offset in 0..visible_h {
                let real_idx = post_offset + row_offset;
                if real_idx < self.discovered_collections.len() {
                    let row_y = left_chunks[0].y + row_offset as u16;
                    self.hitboxes
                        .playlist_checkbox_rects
                        .push((Rect::new(left_chunks[0].x, row_y, chk_hit_w, 1), real_idx));
                    self.hitboxes.playlist_rows.push((
                        Rect::new(left_chunks[0].x, row_y, left_chunks[0].width, 1),
                        real_idx,
                    ));
                }
            }
        }

        // Left Pane Bottom Mini-Toolbar: [All] [None] [↻ Sync] [✕ Del] [Browser]
        let all_lbl = "[All]";
        let none_lbl = "[None]";
        let resync_lbl = "[↻ Sync]";
        let remove_lbl = "[✕ Del]";
        let browser_lbl = "[Browser]";
        let max_lx = left_chunks[1].x.saturating_add(left_chunks[1].width);
        let mut lx = left_chunks[1].x.saturating_add(1);
        let all_w = all_lbl.chars().count() as u16;
        if lx.saturating_add(all_w) <= max_lx {
            self.hitboxes.btn_playlists_all = Rect::new(lx, left_chunks[1].y, all_w, 1);
        }
        lx = lx.saturating_add(all_w + 1);
        let none_w = none_lbl.chars().count() as u16;
        if lx.saturating_add(none_w) <= max_lx {
            self.hitboxes.btn_playlists_none = Rect::new(lx, left_chunks[1].y, none_w, 1);
        }
        lx = lx.saturating_add(none_w + 1);
        let rw = resync_lbl.chars().count() as u16;
        if lx.saturating_add(rw) <= max_lx {
            self.hitboxes.btn_resync = Rect::new(lx, left_chunks[1].y, rw, 1);
        }
        lx = lx.saturating_add(rw + 1);
        let rmw = remove_lbl.chars().count() as u16;
        if lx.saturating_add(rmw) <= max_lx {
            self.hitboxes.btn_remove = Rect::new(lx, left_chunks[1].y, rmw, 1);
        }
        lx = lx.saturating_add(rmw + 1);
        let bw = browser_lbl.chars().count() as u16;
        if lx.saturating_add(bw) <= max_lx {
            self.hitboxes.btn_browser_sync = Rect::new(lx, left_chunks[1].y, bw, 1);
        }

        let left_toolbar = Line::from(vec![
            Span::raw(" "),
            Span::styled(
                all_lbl,
                Style::default()
                    .fg(theme.success)
                    .add_modifier(Modifier::BOLD),
            ),
            Span::raw(" "),
            Span::styled(none_lbl, Style::default().fg(theme.text_dim)),
            Span::raw(" "),
            Span::styled(
                resync_lbl,
                Style::default()
                    .fg(theme.primary)
                    .add_modifier(Modifier::BOLD),
            ),
            Span::raw(" "),
            Span::styled(
                remove_lbl,
                Style::default()
                    .fg(Color::LightRed)
                    .add_modifier(Modifier::BOLD),
            ),
            Span::raw(" "),
            Span::styled(browser_lbl, Style::default().fg(theme.text_dim)),
        ]);
        f.render_widget(Paragraph::new(left_toolbar), left_chunks[1]);
    }

    fn render_preview(&mut self, f: &mut ratatui::Frame, area: Rect, theme: &ThemePalette) {
        // 3B. Right Pane: Live Playlist Track Preview (Non-Disruptive!)
        let is_right_focused = self.focused_field == 7;
        let selected_track_count = self.current_tracks.iter().filter(|t| t.is_selected).count();
        let active_name = self
            .discovered_collections
            .get(self.selected_collection_idx)
            .map(|c| truncate_str(&c.title, 26))
            .unwrap_or_else(|| "Select a Playlist".to_string());
        let right_title = if self.current_tracks.is_empty() {
            format!(" Preview: {} ", active_name)
        } else {
            format!(
                " Preview: {} ({}/{} selected) ",
                active_name,
                selected_track_count,
                self.current_tracks.len()
            )
        };

        let track_block = Block::default()
            .title(Span::styled(
                right_title,
                Style::default()
                    .fg(if is_right_focused {
                        theme.accent
                    } else {
                        theme.secondary
                    })
                    .add_modifier(Modifier::BOLD),
            ))
            .borders(Borders::ALL)
            .border_type(BorderType::Rounded)
            .border_style(Style::default().fg(if is_right_focused {
                theme.accent
            } else {
                theme.border
            }));
        let track_inner = track_block.inner(area);
        f.render_widget(track_block, area);

        let right_chunks = Layout::default()
            .direction(Direction::Vertical)
            .constraints([Constraint::Min(4), Constraint::Length(1)])
            .split(track_inner);
        self.hitboxes.track_list_area = right_chunks[0];

        let is_current_fetching = self
            .discovered_collections
            .get(self.selected_collection_idx)
            .map(|c| self.active_fetches.contains(&c.id))
            .unwrap_or(false);

        if (self.is_loading_tracks && self.current_tracks.is_empty()) || is_current_fetching {
            let loading_lines = vec![
                Line::from(""),
                Line::from(Span::styled(
                    "◌ Scraping songs from the web...",
                    Style::default()
                        .fg(theme.accent)
                        .add_modifier(Modifier::BOLD),
                )),
                Line::from(Span::styled(
                    "No streaming app or login needed — tracks will appear here automatically.",
                    Style::default().fg(theme.text_dim),
                )),
            ];
            f.render_widget(
                Paragraph::new(loading_lines).alignment(Alignment::Center),
                right_chunks[0],
            );
        } else if self.current_tracks.is_empty() {
            let msg = if self.discovered_collections.is_empty() {
                "Paste any playlist URL above to scrape & preview its songs."
            } else {
                "No songs scraped yet. Click [ ↻ Re-Sync ] or check that the playlist is Public / Unlisted."
            };
            f.render_widget(
                Paragraph::new(msg)
                    .style(Style::default().fg(theme.text_dim))
                    .alignment(Alignment::Center),
                right_chunks[0],
            );
        } else {
            let total_w = right_chunks[0].width as usize;
            let fixed_w = 15; // "▸ [✓] " (6) + "  " (2) + "  04:12" (7)
            let rem_w = total_w.saturating_sub(fixed_w);
            let title_w = if rem_w >= 16 {
                (rem_w * 58) / 100
            } else {
                rem_w / 2
            };
            let artist_w = rem_w.saturating_sub(title_w);

            let visible_h = right_chunks[0].height as usize;

            let track_items: Vec<ListItem> = self
                .current_tracks
                .iter()
                .enumerate()
                .map(|(idx, t)| {
                    let is_sel = idx == self.selected_track_idx;
                    let chk = if t.is_selected { "[✓]" } else { "[ ]" };
                    let dur_str = t
                        .duration_secs
                        .map(|d| format!("{:02}:{:02}", d / 60, d % 60))
                        .unwrap_or_else(|| "--:--".to_string());
                    let disp_title = pad_display_str(&t.title, title_w);
                    let disp_artist = pad_display_str(&t.artist, artist_w);

                    let line = Line::from(vec![
                        Span::styled(
                            if is_sel { "▸ " } else { "  " },
                            Style::default().fg(theme.accent),
                        ),
                        Span::styled(
                            format!("{} ", chk),
                            Style::default()
                                .fg(if t.is_selected {
                                    theme.success
                                } else {
                                    theme.text_dim
                                })
                                .add_modifier(Modifier::BOLD),
                        ),
                        Span::styled(
                            disp_title,
                            if is_sel && is_right_focused {
                                Style::default()
                                    .fg(theme.accent)
                                    .add_modifier(Modifier::BOLD)
                            } else {
                                Style::default().fg(theme.text)
                            },
                        ),
                        Span::raw("  "),
                        Span::styled(disp_artist, Style::default().fg(theme.text_dim)),
                        Span::raw("  "),
                        Span::styled(dur_str, Style::default().fg(theme.primary)),
                    ]);
                    ListItem::new(line)
                })
                .collect();

            f.render_stateful_widget(
                List::new(track_items),
                right_chunks[0],
                &mut self.track_list_state,
            );

            // Record exact track row hitboxes AFTER render_stateful_widget so offset() matches painted rows!
            let post_track_offset = self.track_list_state.offset();
            for row_offset in 0..visible_h {
                let real_idx = post_track_offset + row_offset;
                if real_idx < self.current_tracks.len() {
                    self.hitboxes.track_rows.push((
                        Rect::new(
                            right_chunks[0].x,
                            right_chunks[0].y + row_offset as u16,
                            right_chunks[0].width,
                            1,
                        ),
                        real_idx,
                    ));
                }
            }
        }

        // Right Pane Bottom Mini-Toolbar: [ Select All ]  [ Clear ]  [ Sort: ... ▾ ]
        let sel_all_lbl = "[ Select All ]";
        let clear_lbl = "[ Clear ]";
        let sort_lbl = format!("[ Sort: {} ▾ ]", self.sort_mode.short_label());
        let max_tx = right_chunks[1].x.saturating_add(right_chunks[1].width);
        let mut tx = right_chunks[1].x + 1;
        let saw = sel_all_lbl.chars().count() as u16;
        if tx.saturating_add(saw) <= max_tx {
            self.hitboxes.btn_select_all = Rect::new(tx, right_chunks[1].y, saw, 1);
        }
        tx = tx.saturating_add(saw + 2);
        let cw = clear_lbl.chars().count() as u16;
        if tx.saturating_add(cw) <= max_tx {
            self.hitboxes.btn_clear_sel = Rect::new(tx, right_chunks[1].y, cw, 1);
        }
        tx = tx.saturating_add(cw + 2);
        let sw = sort_lbl.chars().count() as u16;
        if tx.saturating_add(sw) <= max_tx {
            self.hitboxes.btn_sort = Rect::new(tx, right_chunks[1].y, sw, 1);
        }

        let right_toolbar = Line::from(vec![
            Span::raw(" "),
            Span::styled(
                sel_all_lbl,
                Style::default()
                    .fg(theme.success)
                    .add_modifier(Modifier::BOLD),
            ),
            Span::raw("  "),
            Span::styled(clear_lbl, Style::default().fg(theme.text_dim)),
            Span::raw("  "),
            Span::styled(
                sort_lbl,
                Style::default()
                    .fg(theme.secondary)
                    .add_modifier(Modifier::BOLD),
            ),
        ]);
        f.render_widget(Paragraph::new(right_toolbar), right_chunks[1]);
    }

    fn render_footer(
        &mut self,
        f: &mut ratatui::Frame,
        area: Rect,
        theme: &ThemePalette,
        inner_width: u16,
        checked_playlists_count: usize,
        checked_songs_count: usize,
    ) {
        // 4. Footer: Dynamic [ ▶ Play N Playlists (X songs) ]  [ + Add N Playlists ]  + Status Line
        let (play_lbl, queue_lbl) = if checked_playlists_count > 1 {
            (
                format!(
                    "[ ▶ Play {} Playlists ({} songs) ]",
                    checked_playlists_count, checked_songs_count
                ),
                format!("[ + Add {} Playlists ]", checked_playlists_count),
            )
        } else if checked_playlists_count == 1 {
            let p_lbl = if checked_songs_count > 0 {
                format!("[ ▶ Play Playlist ({} songs) ]", checked_songs_count)
            } else {
                "[ ▶ Play This Playlist ]".to_string()
            };
            (p_lbl, "[ + Add to Queue ]".to_string())
        } else {
            (
                "[ ▶ Play Preview ]".to_string(),
                "[ + Add Preview ]".to_string(),
            )
        };
        let is_saved = self.is_selected_playlist_saved();
        let save_lbl = if is_saved { "[ Saved ]" } else { "[ Save ]" };
        let save_style = if is_saved {
            Style::default().fg(theme.text_dim)
        } else {
            Style::default()
                .fg(theme.primary)
                .add_modifier(Modifier::BOLD)
        };
        let max_fx = area.x.saturating_add(area.width);
        let mut fx = area.x + 1;
        let pw = play_lbl.chars().count() as u16;
        if fx < max_fx {
            self.hitboxes.btn_play_selected =
                Rect::new(fx, area.y, pw.min(max_fx.saturating_sub(fx)), 1);
        }
        fx = fx.saturating_add(pw + 2);
        let qw = queue_lbl.chars().count() as u16;
        if fx < max_fx {
            self.hitboxes.btn_add_queue =
                Rect::new(fx, area.y, qw.min(max_fx.saturating_sub(fx)), 1);
        }
        fx = fx.saturating_add(qw + 2);
        let svw = save_lbl.chars().count() as u16;
        if fx < max_fx {
            self.hitboxes.btn_save_playlist =
                Rect::new(fx, area.y, svw.min(max_fx.saturating_sub(fx)), 1);
        }

        let max_status_len = (inner_width as usize).saturating_sub(12).max(20);
        let status_disp = truncate_str(&self.status_message, max_status_len);
        let footer_lines = vec![
            Line::from(vec![
                Span::raw(" "),
                Span::styled(
                    play_lbl,
                    Style::default()
                        .fg(theme.success)
                        .add_modifier(Modifier::BOLD),
                ),
                Span::raw("  "),
                Span::styled(
                    queue_lbl,
                    Style::default()
                        .fg(theme.accent)
                        .add_modifier(Modifier::BOLD),
                ),
                Span::raw("  "),
                Span::styled(save_lbl, save_style),
                Span::styled(
                    "   [S] Save · Click [✓] to mix playlists",
                    Style::default().fg(theme.text_dim),
                ),
            ]),
            Line::from(vec![
                Span::styled(
                    " Status: ",
                    Style::default()
                        .fg(theme.primary)
                        .add_modifier(Modifier::BOLD),
                ),
                Span::styled(status_disp, Style::default().fg(theme.text)),
            ]),
        ];
        f.render_widget(Paragraph::new(footer_lines), area);
    }
}
