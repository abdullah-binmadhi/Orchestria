use super::{DownloaderState, EditorPrepUpdate};
use crate::ui::downloader::editor::{ExportSource, ExportUpdate};
use crate::ui::downloader::library::TrackOrigin;
use crate::ui::downloader::types::DownloaderTab;

impl DownloaderState {
    pub fn send_path_to_editor(&mut self, path: &std::path::Path) {
        if !path.exists() {
            self.status_message = format!("Editor: File does not exist: '{}'", path.display());
            return;
        }
        let path_owned = path.to_path_buf();
        let title = path
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("Track")
            .to_string();
        let target_sr = self.player.sample_rate().round() as u32;
        let (tx, rx) = std::sync::mpsc::channel();
        self.editor_prep_rx = Some(rx);
        self.active_tab = DownloaderTab::Editor;
        self.status_message = format!("Editor: Decoding '{}' into editing buffer...", title);
        std::thread::spawn(move || {
            match crate::dsp::player::decode_whole_file(&path_owned, target_sr) {
                Ok((samples, info)) => {
                    let _ = tx.send(EditorPrepUpdate::LoadedTrack {
                        path: path_owned,
                        title,
                        samples,
                        sample_rate: info.sample_rate as f32,
                    });
                }
                Err(e) => {
                    let _ = tx.send(EditorPrepUpdate::Failed(format!(
                        "Editor decode failed: {}",
                        e
                    )));
                }
            }
        });
    }

    pub fn add_path_to_merge_queue(&mut self, path: &std::path::Path) {
        let track = crate::ui::downloader::library::inspect_audio_track(path, None, 0);
        let dur = track.duration_secs.unwrap_or(0.0);
        self.editor
            .add_to_merge_queue(path.to_path_buf(), track.filename(), dur);
        self.status_message = format!(
            "Added '{}' to Editor Merge Queue ({} tracks queued).",
            track.filename(),
            self.editor.merge_queue.len()
        );
    }

    pub fn sync_editor_to_player(&mut self, keep_playing: bool) {
        if !self.editor.has_buffer() {
            return;
        }
        let sr = self.editor.sample_rate as u32;
        let info = crate::dsp::TrackInfo {
            file_path: self
                .editor
                .source_path
                .clone()
                .unwrap_or_else(|| std::path::PathBuf::from("edited_buffer.flac")),
            title: self.editor.track_title.clone(),
            artist: "Orchestria Editor".to_string(),
            duration_secs: self.editor.duration_secs(),
            sample_rate: sr,
            channels: 2,
            format: "PCM".to_string(),
        };
        self.player.load_pcm_buffer_for_session(
            self.editor.samples.clone(),
            info,
            crate::dsp::PlaybackOwner::Editor,
            0,
            0,
        );
        if self.editor.loop_preview {
            if let Some((s, e)) = self.editor.selected_range() {
                self.player.set_loop_region(true, s, e);
            }
        }
        if keep_playing {
            self.player.play();
        }
    }

    pub fn bake_merge_queue(&mut self) {
        if self.editor.merge_queue.len() < 2 {
            self.status_message =
                "Add at least 2 tracks to Merge Queue (press [+] in Library).".to_string();
            return;
        }
        let target_sr = self.player.sample_rate();
        let target_sr_u32 = target_sr.round() as u32;
        let entries: Vec<(std::path::PathBuf, String)> = self
            .editor
            .merge_queue
            .iter()
            .map(|e| (e.path.clone(), e.title.clone()))
            .collect();
        let transition = self.editor.merge_transition;
        let transition_label = transition.label().to_string();
        let count = entries.len();
        let (tx, rx) = std::sync::mpsc::channel();
        self.editor_prep_rx = Some(rx);
        self.status_message = format!("Editor: Decoding & merging {} tracks off-thread...", count);
        std::thread::spawn(move || {
            let mut buffers: Vec<Vec<[f32; 2]>> = Vec::with_capacity(entries.len());
            let mut first_title = String::new();
            for (i, (path, title)) in entries.into_iter().enumerate() {
                match crate::dsp::player::decode_whole_file(&path, target_sr_u32) {
                    Ok((pcm, _)) => {
                        if i == 0 {
                            first_title = title;
                        }
                        buffers.push(pcm);
                    }
                    Err(e) => {
                        let _ = tx.send(EditorPrepUpdate::Failed(format!(
                            "Merge failed decoding '{}': {}",
                            title, e
                        )));
                        return;
                    }
                }
            }
            if buffers.len() < 2 {
                let _ = tx.send(EditorPrepUpdate::Failed(
                    "Merge aborted: fewer than 2 readable tracks.".to_string(),
                ));
                return;
            }
            let merged = crate::dsp::editor_dsp::merge_buffers(&buffers, transition, target_sr);
            let title = format!("{} + {} more (Merged)", first_title, buffers.len() - 1);
            let _ = tx.send(EditorPrepUpdate::MergedTracks {
                title,
                samples: merged,
                sample_rate: target_sr,
                track_count: buffers.len(),
                transition_label,
            });
        });
    }

    pub fn open_export_modal_for_context(&mut self) {
        let root = Self::downloads_directory();
        match self.active_tab {
            DownloaderTab::Editor => {
                if !self.editor.has_buffer() {
                    self.status_message = "Load a track into Editor before exporting.".to_string();
                    return;
                }
                self.export_modal.open_for_editor(
                    &self.editor.track_title,
                    self.editor.source_path.as_deref(),
                    &root,
                );
            }
            DownloaderTab::Library => {
                if let Some(row) = self.library.selected_row_item() {
                    match row {
                        crate::ui::downloader::library::LibraryRow::AlbumHeader(ai) => {
                            if let Some(alb) = self.library.albums.get(ai) {
                                self.export_modal.open_for_album(
                                    ai,
                                    &alb.name,
                                    alb.dir_path.clone(),
                                    alb.tracks.len(),
                                );
                            }
                        }
                        _ => {
                            if let Some(p) = self.library.selected_track_path() {
                                self.active_lab_track = Some(p.clone());
                                self.export_modal.open_for_eq(p, &root);
                            }
                        }
                    }
                }
            }
            _ => {
                let target = self.active_lab_track.clone().or_else(|| {
                    self.queue
                        .jobs
                        .get(self.queue.selected_idx)
                        .and_then(|j| self.find_audio_for_job(j))
                });
                if let Some(p) = target {
                    self.export_modal.open_for_eq(p, &root);
                } else {
                    self.status_message =
                        "Select a downloaded track in [2] Library first to export.".to_string();
                }
            }
        }
    }

    pub fn start_export(&mut self) {
        if self.export_modal.is_exporting {
            return;
        }
        let Some(source) = self.export_modal.source.clone() else {
            return;
        };
        let root = Self::downloads_directory();
        let format = self.export_modal.format;
        let apply_eq = self.export_modal.apply_eq;
        let apply_restoration = self.export_modal.apply_restoration;
        let apply_limiter = self.export_modal.apply_limiter;
        let preserve_tags = self.export_modal.preserve_tags;
        let eq_gains = self.eq.band_gains;
        let hpf_30hz = self.eq.hpf_30hz;
        let air_boost = self.eq.air_boost;
        let save_to_exports = self.export_modal.save_to_exports_dir;
        let sr = self.player.sample_rate();

        let (tx, rx) = std::sync::mpsc::channel::<ExportUpdate>();
        self.export_modal.rx = Some(rx);
        self.export_modal.is_exporting = true;
        self.export_modal.progress_msg = "Rendering audio...".to_string();

        match source {
            ExportSource::EditorBuffer => {
                let samples = self.editor.samples.clone();
                let source_path = self.editor.source_path.clone();
                let out_path = self.export_modal.resolved_output_path(&root);
                std::thread::spawn(move || {
                    let cfg = crate::dsp::editor_dsp::ExportConfig {
                        output_path: out_path,
                        source_path,
                        format,
                        apply_eq,
                        eq_gains,
                        hpf_30hz,
                        air_boost,
                        apply_restoration,
                        apply_limiter,
                        preserve_tags,
                        title_suffix: Some(if apply_eq {
                            "(EQ + Edited)".into()
                        } else {
                            "(Edited)".into()
                        }),
                    };
                    match crate::dsp::editor_dsp::export_processed_audio(&samples, sr, &cfg) {
                        Ok(p) => {
                            let _ = tx.send(ExportUpdate::Completed(p, TrackOrigin::EditorExport));
                        }
                        Err(e) => {
                            let _ = tx.send(ExportUpdate::Failed(e));
                        }
                    }
                });
            }
            ExportSource::EqLabTrack(path) => {
                let out_path = self.export_modal.resolved_output_path(&root);
                std::thread::spawn(move || {
                    let decoder = crate::dsp::TrackPlayer::new(sr);
                    if let Err(e) = decoder.load_file(&path) {
                        let _ = tx.send(ExportUpdate::Failed(format!("Decode failed: {}", e)));
                        return;
                    }
                    let Some((samples, decoded_sr)) = decoder.clone_samples() else {
                        let _ = tx.send(ExportUpdate::Failed("Decoded zero samples.".to_string()));
                        return;
                    };
                    let cfg = crate::dsp::editor_dsp::ExportConfig {
                        output_path: out_path,
                        source_path: Some(path),
                        format,
                        apply_eq,
                        eq_gains,
                        hpf_30hz,
                        air_boost,
                        apply_restoration,
                        apply_limiter,
                        preserve_tags,
                        title_suffix: Some("(EQ)".to_string()),
                    };
                    match crate::dsp::editor_dsp::export_processed_audio(
                        &samples,
                        decoded_sr as f32,
                        &cfg,
                    ) {
                        Ok(p) => {
                            let _ = tx.send(ExportUpdate::Completed(p, TrackOrigin::EqExport));
                        }
                        Err(e) => {
                            let _ = tx.send(ExportUpdate::Failed(e));
                        }
                    }
                });
            }
            ExportSource::AlbumBatch(album_idx) => {
                let Some(album) = self.library.albums.get(album_idx) else {
                    self.export_modal.is_exporting = false;
                    self.status_message = "Album no longer exists in Library.".to_string();
                    return;
                };
                let tracks: Vec<std::path::PathBuf> =
                    album.tracks.iter().map(|t| t.path.clone()).collect();
                let album_name = album.name.clone();
                let out_dir = if save_to_exports {
                    root.join("Orchestria Exports")
                        .join(format!("{} (EQ)", album_name))
                } else {
                    album.dir_path.join("EQ Export")
                };
                std::thread::spawn(move || {
                    let decoder = crate::dsp::TrackPlayer::new(sr);
                    let mut saved = Vec::new();
                    let total = tracks.len();
                    for (i, src) in tracks.into_iter().enumerate() {
                        let stem = src.file_stem().and_then(|s| s.to_str()).unwrap_or("track");
                        let _ = tx.send(ExportUpdate::Progress(format!(
                            "Exporting {}/{}: {}",
                            i + 1,
                            total,
                            stem
                        )));
                        if decoder.load_file(&src).is_err() {
                            continue;
                        }
                        let Some((samples, decoded_sr)) = decoder.clone_samples() else {
                            continue;
                        };
                        let out_path = out_dir.join(format!("{} (EQ).{}", stem, format.ext()));
                        let cfg = crate::dsp::editor_dsp::ExportConfig {
                            output_path: out_path,
                            source_path: Some(src),
                            format,
                            apply_eq,
                            eq_gains,
                            hpf_30hz,
                            air_boost,
                            apply_restoration,
                            apply_limiter,
                            preserve_tags,
                            title_suffix: Some("(EQ)".to_string()),
                        };
                        if let Ok(p) = crate::dsp::editor_dsp::export_processed_audio(
                            &samples,
                            decoded_sr as f32,
                            &cfg,
                        ) {
                            saved.push(p);
                        }
                    }
                    let _ = tx.send(ExportUpdate::BatchCompleted(saved, album_name));
                });
            }
        }
    }
}
