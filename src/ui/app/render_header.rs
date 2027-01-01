//! Top header bar, workspace navigation pills, sub-tabs, and bottom status bar.

use std::time::Duration;

use ratatui::layout::{Alignment, Rect};
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, BorderType, Borders, Paragraph};

use crate::ui::mode_modal::WorkstationMode;

use super::{App, HeaderHitboxes, SystemEqHitboxes};

impl App {
    pub(super) fn render_header(
        &mut self,
        f: &mut ratatui::Frame,
        area: Rect,
        workstation: WorkstationMode,
    ) {
        self.header_mode_hitboxes.clear();
        self.header_hitboxes = HeaderHitboxes::default();

        let snap = self.streamer.telemetry_snapshot();
        let clipping = snap.peak_left_db >= -0.01 || snap.peak_right_db >= -0.01;
        let bypass = self
            .streamer
            .pipeline
            .lock()
            .map(|pipe| pipe.bypass)
            .unwrap_or(false);

        // Top border: ORCHESTRIA + clickable workspace pills (transparent colored text only)
        let mut title_spans: Vec<Span> = Vec::new();
        title_spans.push(Span::styled(
            " ORCHESTRIA ",
            Style::default()
                .fg(self.theme.primary)
                .add_modifier(Modifier::BOLD),
        ));
        title_spans.push(Span::styled("── ", Style::default().fg(self.theme.border)));

        let mut tx = area.x + 1 + " ORCHESTRIA ── ".chars().count() as u16;
        let modes = [
            (WorkstationMode::Downloader, "Downloads"),
            (WorkstationMode::SystemEq, "EQ & Sound"),
            (WorkstationMode::StreamingHub, "Stream"),
        ];
        for (mode, label) in modes {
            let active = workstation == mode;
            let pill = if active {
                format!("[▸ {}]", label)
            } else {
                format!(" {} ", label)
            };
            let w = pill.chars().count() as u16;
            if tx + w < area.x + area.width.saturating_sub(1) {
                self.header_mode_hitboxes
                    .push((Rect::new(tx, area.y, w, 1), mode));
                let style = if active {
                    Style::default()
                        .fg(self.theme.accent)
                        .add_modifier(Modifier::BOLD)
                } else {
                    Style::default().fg(self.theme.text_dim)
                };
                title_spans.push(Span::styled(pill, style));
                title_spans.push(Span::raw("  "));
                tx = tx.saturating_add(w + 2);
            }
        }

        // Inside line: clickable status controls (transparent colored text only, exact hitbox tracking)
        let row_y = area.y.saturating_add(1);
        let max_x = area.x.saturating_add(area.width.saturating_sub(1));
        let mut cx = area.x.saturating_add(2); // left border + leading space

        let health = self.streamer.health_state();
        let (sound_text, sound_style) = if self.streamer.is_input_capture_enabled() {
            match health {
                crate::dsp::AudioHealthState::Smooth => (
                    "[● Sound: Smooth]".to_string(),
                    Style::default()
                        .fg(self.theme.success)
                        .add_modifier(Modifier::BOLD),
                ),
                crate::dsp::AudioHealthState::SmoothExtraCushion => (
                    "[● Sound: Smooth (Auto)]".to_string(),
                    Style::default()
                        .fg(self.theme.success)
                        .add_modifier(Modifier::BOLD),
                ),
                crate::dsp::AudioHealthState::JitterAtCeiling => (
                    "[▲ Sound: Jitter]".to_string(),
                    Style::default()
                        .fg(self.theme.warning)
                        .add_modifier(Modifier::BOLD),
                ),
                crate::dsp::AudioHealthState::Connecting => (
                    "[◌ Sound: Connecting...]".to_string(),
                    Style::default()
                        .fg(self.theme.accent)
                        .add_modifier(Modifier::BOLD),
                ),
                crate::dsp::AudioHealthState::Reconnecting => (
                    "[◌ Sound: Recovering...]".to_string(),
                    Style::default()
                        .fg(self.theme.warning)
                        .add_modifier(Modifier::BOLD),
                ),
                crate::dsp::AudioHealthState::AppOnlyFallback(_) => (
                    "[○ Sound: App-Only EQ]".to_string(),
                    Style::default()
                        .fg(self.theme.secondary)
                        .add_modifier(Modifier::BOLD),
                ),
                crate::dsp::AudioHealthState::Unavailable(_) => (
                    "[✕ Sound: Unavailable]".to_string(),
                    Style::default()
                        .fg(self.theme.error)
                        .add_modifier(Modifier::BOLD),
                ),
            }
        } else {
            (
                "[○ Sound: App-Only EQ]".to_string(),
                Style::default()
                    .fg(self.theme.secondary)
                    .add_modifier(Modifier::BOLD),
            )
        };
        let sound_w = sound_text.chars().count() as u16;
        if cx + sound_w <= max_x {
            self.header_hitboxes.btn_sound_engine = Rect::new(cx, row_y, sound_w, 1);
        }
        cx = cx.saturating_add(sound_w);

        let sep = "  ·  ";
        let sep_w = sep.chars().count() as u16;
        cx = cx.saturating_add(sep_w);

        let cur_dac = self.streamer.current_dac_flavor();
        let dac_text = format!("[DAC: {}]", cur_dac.short_label());
        let dac_w = dac_text.chars().count() as u16;
        if cx + dac_w <= max_x {
            self.header_hitboxes.btn_dac = Rect::new(cx, row_y, dac_w, 1);
        }
        cx = cx.saturating_add(dac_w + sep_w);

        let theme_text = format!("[Theme: {}]", self.theme.name);
        let theme_w = theme_text.chars().count() as u16;
        if cx + theme_w <= max_x {
            self.header_hitboxes.btn_theme = Rect::new(cx, row_y, theme_w, 1);
        }
        cx = cx.saturating_add(theme_w + sep_w);

        let (dsp_text, dsp_style) = if bypass {
            (
                "[Bypass]".to_string(),
                Style::default()
                    .fg(self.theme.warning)
                    .add_modifier(Modifier::BOLD),
            )
        } else if clipping {
            (
                "[Clipping!]".to_string(),
                Style::default()
                    .fg(self.theme.error)
                    .add_modifier(Modifier::BOLD),
            )
        } else {
            (
                "[Clean]".to_string(),
                Style::default()
                    .fg(self.theme.success)
                    .add_modifier(Modifier::BOLD),
            )
        };
        let dsp_w = dsp_text.chars().count() as u16;
        if cx + dsp_w <= max_x {
            self.header_hitboxes.btn_dsp_status = Rect::new(cx, row_y, dsp_w, 1);
        }
        cx = cx.saturating_add(dsp_w);

        let mut spans = vec![
            Span::raw(" "),
            Span::styled(sound_text, sound_style),
            Span::styled(sep, Style::default().fg(self.theme.text_dim)),
            Span::styled(
                dac_text,
                Style::default()
                    .fg(self.theme.primary)
                    .add_modifier(Modifier::BOLD),
            ),
            Span::styled(sep, Style::default().fg(self.theme.text_dim)),
            Span::styled(
                theme_text,
                Style::default()
                    .fg(self.theme.accent)
                    .add_modifier(Modifier::BOLD),
            ),
            Span::styled(sep, Style::default().fg(self.theme.text_dim)),
            Span::styled(dsp_text, dsp_style),
        ];

        {
            let has_pending = self.update_modal.has_pending_badge();
            let upd_text = self.update_modal.header_badge_label();
            let upd_w = upd_text.chars().count() as u16;
            let right_end = max_x.saturating_sub(1);
            let style = if has_pending {
                Style::default()
                    .fg(self.theme.success)
                    .add_modifier(Modifier::BOLD)
            } else {
                Style::default().fg(self.theme.text_dim)
            };
            if cx.saturating_add(2 + upd_w) <= right_end {
                let pad = right_end.saturating_sub(cx).saturating_sub(upd_w);
                spans.push(Span::raw(" ".repeat(pad as usize)));
                let upd_x = cx.saturating_add(pad);
                self.header_hitboxes.btn_update = Rect::new(upd_x, row_y, upd_w, 1);
                spans.push(Span::styled(upd_text, style));
            } else if has_pending || cx.saturating_add(1 + upd_w) <= max_x {
                spans.push(Span::raw(" "));
                let upd_x = cx.saturating_add(1);
                if upd_x + upd_w <= max_x {
                    self.header_hitboxes.btn_update = Rect::new(upd_x, row_y, upd_w, 1);
                }
                spans.push(Span::styled(upd_text, style));
            }
        }

        let block = Block::default()
            .title(Line::from(title_spans))
            .borders(Borders::ALL)
            .border_type(BorderType::Rounded)
            .border_style(Style::default().fg(self.theme.border));
        let p = Paragraph::new(Line::from(spans))
            .block(block)
            .alignment(Alignment::Left);
        f.render_widget(p, area);
    }

    pub(super) fn render_tabs(&mut self, f: &mut ratatui::Frame, area: Rect, tab: usize) {
        self.system_eq_hitboxes = SystemEqHitboxes::default();
        let compact = area.width < 102;
        let labels = if compact {
            [
                "[1] EQ",
                "[2] Enhancer",
                "[3] Output",
                "[4] Presets",
                "[5] Visuals",
            ]
        } else {
            [
                "[1] 10-Band EQ",
                "[2] Sound Enhancer",
                "[3] Audio Output",
                "[4] Presets & Gear",
                "[5] Visuals",
            ]
        };

        let block = Block::default()
            .borders(Borders::ALL)
            .border_type(BorderType::Rounded)
            .border_style(Style::default().fg(self.theme.border));
        let inner = block.inner(area);
        f.render_widget(block, area);

        let mut spans: Vec<Span> = Vec::new();
        spans.push(Span::raw(" "));
        let mut x = inner.x.saturating_add(1);
        let max_x = inner.x.saturating_add(inner.width);
        let sep = if compact { " │ " } else { "  │  " };
        let sep_w = sep.chars().count() as u16;

        for (i, label) in labels.iter().enumerate() {
            let active = i == tab;
            let text = if active {
                format!("▸ {}", label)
            } else {
                format!("  {}", label)
            };
            let w = text.chars().count() as u16;
            if x + w <= max_x {
                self.system_eq_hitboxes.tabs[i] = Rect::new(x, inner.y, w, 1);
            }
            let style = if active {
                Style::default()
                    .fg(self.theme.accent)
                    .add_modifier(Modifier::BOLD)
            } else {
                Style::default().fg(self.theme.text_dim)
            };
            spans.push(Span::styled(text, style));
            x = x.saturating_add(w);
            if i + 1 < labels.len() {
                spans.push(Span::styled(sep, Style::default().fg(self.theme.border)));
                x = x.saturating_add(sep_w);
            }
        }

        f.render_widget(Paragraph::new(Line::from(spans)), inner);
    }

    pub(super) fn render_bottom_bar(&mut self, f: &mut ratatui::Frame, area: Rect) {
        self.keybinds_btn_rect = Rect::default();
        self.settings_btn_rect = Rect::default();

        if self.command_bar.is_open {
            let cmd_text = format!(" :{}█   [Enter] Run · [Esc] Cancel", self.command_bar.input);
            let p = Paragraph::new(cmd_text).style(
                Style::default()
                    .fg(self.theme.warning)
                    .add_modifier(Modifier::BOLD),
            );
            f.render_widget(p, area);
            return;
        }

        // Show the most relevant live status message (workspace-specific or global)
        let status_src = match self.active_mode {
            WorkstationMode::Downloader if self.status_time.elapsed() > Duration::from_secs(6) => {
                self.downloader.status_message.as_str()
            }
            WorkstationMode::StreamingHub
                if self.status_time.elapsed() > Duration::from_secs(6) =>
            {
                self.streaming_hub.status_message.as_str()
            }
            _ => self.status_message.as_str(),
        };

        let keybinds_btn = " [ Keybinds ] ";
        let kb_w = keybinds_btn.chars().count() as u16;
        let show_settings_btn = area.width >= 58;
        let settings_btn = if show_settings_btn {
            " [ \\ Settings ] "
        } else {
            ""
        };
        let set_w = settings_btn.chars().count() as u16;
        let right_w = kb_w + set_w;
        let hint = " · Right-click for actions";

        let total_w = area.width as usize;
        let avail_left = total_w.saturating_sub(right_w as usize + 2);
        let full_left = if avail_left > hint.len() + 18 {
            let status_budget = avail_left.saturating_sub(hint.len() + 1);
            format!(" {}{}", truncate_text(status_src, status_budget), hint)
        } else {
            format!(
                " {}",
                truncate_text(status_src, avail_left.saturating_sub(1))
            )
        };

        let left_chars = full_left.chars().count();
        let gap = total_w.saturating_sub(left_chars + right_w as usize + 1);

        if area.width > kb_w + 1 {
            let kb_x = area.x + area.width - kb_w - 1;
            self.keybinds_btn_rect = Rect::new(kb_x, area.y, kb_w, 1);
            if show_settings_btn && kb_x >= area.x + set_w {
                self.settings_btn_rect = Rect::new(kb_x - set_w, area.y, set_w, 1);
            }
        }

        let mut spans = vec![
            Span::styled(full_left, Style::default().fg(self.theme.accent)),
            Span::raw(" ".repeat(gap)),
        ];
        if show_settings_btn {
            spans.push(Span::styled(
                settings_btn,
                Style::default()
                    .fg(self.theme.primary)
                    .add_modifier(Modifier::BOLD),
            ));
        }
        spans.push(Span::styled(
            keybinds_btn,
            Style::default()
                .fg(self.theme.secondary)
                .add_modifier(Modifier::BOLD),
        ));
        spans.push(Span::raw(" "));
        let line = Line::from(spans);

        f.render_widget(Paragraph::new(line), area);
    }
}

pub(super) fn truncate_text(s: &str, max_chars: usize) -> String {
    let count = s.chars().count();
    if count <= max_chars {
        s.to_string()
    } else if max_chars > 1 {
        let mut out: String = s.chars().take(max_chars - 1).collect();
        out.push('…');
        out
    } else {
        "…".to_string()
    }
}

pub(crate) fn friendly_device_name(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return "Default Output".to_string();
    }
    match trimmed.to_lowercase().as_str() {
        "pipewire" => "PipeWire System Output".to_string(),
        "pulse" => "PulseAudio System Output".to_string(),
        "default" => "System Default Output".to_string(),
        _ => {
            // Format verbose PipeWire ALSA sink IDs into clean hardware names while keeping
            // raw IDs intact for exact matching and per-device calibration storage.
            if let Some(rest) = trimmed.strip_prefix("alsa_output.") {
                let (card_part, profile_part) = rest.split_once('.').unwrap_or((rest, ""));
                let mut clean = card_part
                    .strip_prefix("usb-")
                    .or_else(|| card_part.strip_prefix("pci-"))
                    .unwrap_or(card_part)
                    .to_string();
                if let Some(idx) = clean.rfind("-00") {
                    clean.truncate(idx);
                }
                // Strip trailing serial hex token (e.g. `_00006B46`).
                if let Some((head, tail)) = clean.rsplit_once('_') {
                    if tail.len() >= 6 && tail.chars().all(|c| c.is_ascii_hexdigit()) {
                        clean = head.to_string();
                    }
                }
                let readable = clean.replace('_', " ");
                if !readable.is_empty() && !readable.starts_with("platform-") {
                    return if profile_part.starts_with("pro-output") {
                        format!("{} (Pro Audio)", readable)
                    } else {
                        readable
                    };
                }
            }
            trimmed.to_string()
        }
    }
}
