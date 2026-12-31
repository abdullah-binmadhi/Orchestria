//! Release picker layout, selection and overlay order.

mod albums;
mod controls;
mod overlays;
mod tracks;

use super::state::DownloaderState;
use crate::ui::preset_modal::centered_rect;
use crate::ui::theme::ThemePalette;
use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, BorderType, Borders, Clear};

impl DownloaderState {
    pub(super) fn render_lossless_selector_modal(
        &mut self,
        f: &mut ratatui::Frame,
        area: Rect,
        theme: &ThemePalette,
    ) {
        let popup_area = centered_rect(98, 94, area);
        f.render_widget(Clear, popup_area);

        // Album mode uses clusters directly. Computing
        // filtered_lossless_indices in that mode would cluster the same files twice.
        let (clusters, filtered_indices) = if self.picker.download_entire_album {
            (self.album_release_clusters(), Vec::new())
        } else {
            (Vec::new(), self.filtered_lossless_indices())
        };
        let total_count = if self.picker.download_entire_album {
            clusters.len()
        } else {
            self.picker.candidates.len()
        };
        let matching_count = if self.picker.download_entire_album {
            clusters.len()
        } else {
            filtered_indices.len()
        };

        if matching_count > 0 {
            self.picker.selected_idx = self.picker.selected_idx.min(matching_count - 1);
            self.picker
                .list_state
                .select(Some(self.picker.selected_idx));
        } else {
            self.picker.list_state.select(None);
        }

        let mut title_text = if self.picker.download_entire_album {
            if !self.picker.filter_text.is_empty() {
                format!(
                    " Pick an Album ({} of {} · Filter: '{}') ",
                    matching_count, total_count, self.picker.filter_text
                )
            } else {
                format!(" Pick an Album ({} found) ", total_count)
            }
        } else if !self.picker.filter_text.is_empty() {
            format!(
                " Pick a Download ({} of {} · Filter: '{}') ",
                matching_count, total_count, self.picker.filter_text
            )
        } else {
            format!(" Pick a Download ({} found) ", total_count)
        };

        if let Some(job) = self.picker.pending_job_id.and_then(|id| self.queue.job(id)) {
            title_text = format!(
                " #{} · {} · Soulseek · {} results ",
                job.id, job.display_name, matching_count
            );
        }
        let keybinds_label = " [ Keybinds ] ";
        let modal_block = Block::default()
            .title(Span::styled(
                title_text,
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

        self.hitboxes.picker_modal_rect = popup_area;
        let kb_w = keybinds_label.chars().count() as u16;
        if popup_area.width > kb_w + 2 {
            self.hitboxes.picker_keybinds_btn = Rect::new(
                popup_area.x + popup_area.width - kb_w - 1,
                popup_area.y,
                kb_w,
                1,
            );
        }

        let inner_area = modal_block.inner(popup_area);
        f.render_widget(modal_block, popup_area);

        // Clear dynamic picker hitboxes before painting
        self.hitboxes.picker_scope_single = Rect::default();
        self.hitboxes.picker_scope_album = Rect::default();
        self.hitboxes.picker_sort_btn = Rect::default();
        self.hitboxes.picker_filter_btn = Rect::default();
        self.hitboxes.picker_check_quality_btn = Rect::default();
        self.hitboxes.picker_view_album_btn = Rect::default();
        self.hitboxes.picker_swarm_dropdown_btn = Rect::default();
        self.hitboxes.picker_search_more_btn = Rect::default();
        self.hitboxes.picker_stop_search_btn = Rect::default();
        self.hitboxes.picker_swarm_dropdown_rect = Rect::default();
        self.hitboxes.picker_swarm_option_rects = [Rect::default(); 5];
        self.hitboxes.picker_album_track_rows.clear();

        let (list, footer) = self.render_picker_controls(f, theme, inner_area);
        if self.picker.download_entire_album {
            self.render_picker_albums(f, theme, list, &clusters);
        } else {
            self.render_picker_tracks(f, theme, list, &filtered_indices);
        }
        self.render_picker_actions(f, theme, footer);
        if self.picker.show_swarm_dropdown {
            self.render_swarm_dropdown(f, theme, popup_area, inner_area);
        }
        if self.picker.show_manual_entry_modal {
            self.render_manual_entry(f, theme, area);
        }
    }
}
