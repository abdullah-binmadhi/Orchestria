use super::DownloaderState;
use crate::harvest::nicotine::NicotineCandidate;
use crate::ui::downloader::types::{AlbumReleaseCluster, AlbumSortMode};

impl DownloaderState {
    /// Groups search results into album release clusters by (peer, parent directory).
    pub fn album_release_clusters(&self) -> Vec<AlbumReleaseCluster> {
        use std::collections::BTreeMap;
        let mut groups: BTreeMap<
            (String, String),
            (
                Vec<crate::harvest::slskd::SlskdFileResult>,
                Vec<crate::harvest::slskd::SlskdFileResult>,
            ),
        > = BTreeMap::new();

        for file in &self.picker.all_peer_files {
            let clean = file.filename.replace('\\', "/");
            let parent_dir = if let Some((dir, _)) = clean.rsplit_once('/') {
                let leaf = dir.rsplit_once('/').map(|(_, d)| d).unwrap_or(dir);
                let leaf_lower = leaf.to_lowercase();
                let is_subfolder = leaf_lower.starts_with("cd")
                    || leaf_lower.starts_with("disc")
                    || leaf_lower.starts_with("disk")
                    || leaf_lower == "flac"
                    || leaf_lower == "wav"
                    || leaf_lower == "vinyl"
                    || leaf_lower == "scans"
                    || leaf_lower == "artwork";
                if is_subfolder && dir.contains('/') {
                    if let Some((grandparent, _)) = dir.rsplit_once('/') {
                        grandparent
                            .rsplit_once('/')
                            .map(|(_, d)| d)
                            .unwrap_or(grandparent)
                            .to_string()
                    } else {
                        leaf.to_string()
                    }
                } else {
                    leaf.to_string()
                }
            } else {
                "Root".to_string()
            };

            let entry = groups
                .entry((file.username.clone(), parent_dir))
                .or_insert_with(|| (Vec::new(), Vec::new()));
            let lower = clean.to_lowercase();
            if lower.ends_with(".flac") || lower.ends_with(".wav") {
                entry.0.push(file.clone());
            } else if lower.ends_with(".jpg") || lower.ends_with(".jpeg") || lower.ends_with(".png")
            {
                entry.1.push(file.clone());
            }
        }

        let target_lower = self.picker.target_title.trim().to_lowercase();

        let mut clusters: Vec<AlbumReleaseCluster> = groups
            .into_iter()
            .filter(|(_, (audio_tracks, _))| !audio_tracks.is_empty())
            .map(|((username, directory), (mut tracks, companion_images))| {
                tracks.sort_by(|a, b| a.filename.cmp(&b.filename));

                let total_size_bytes: u64 = tracks.iter().map(|t| t.size).sum::<u64>()
                    + companion_images.iter().map(|img| img.size).sum::<u64>();

                let peer_match = self
                    .picker
                    .candidates
                    .iter()
                    .find(|c| c.username == username);
                let speed_kbps = peer_match.and_then(|c| c.speed_kbps).or_else(|| {
                    tracks
                        .iter()
                        .find_map(|t| t.upload_speed.map(|s| (s as f32) / 1024.0))
                });
                let in_queue = peer_match.map(|c| c.in_queue).unwrap_or_else(|| {
                    tracks
                        .iter()
                        .map(|t| t.queue_length as usize)
                        .max()
                        .unwrap_or(0)
                });

                let target_track_idx = if !target_lower.is_empty() {
                    tracks.iter().position(|t| {
                        let fn_clean = t.filename.replace('\\', "/").to_lowercase();
                        fn_clean.contains(&target_lower)
                    })
                } else {
                    None
                };

                let artist = tracks.iter().find_map(|t| {
                    NicotineCandidate {
                        filename: t.filename.clone(),
                        ..Default::default()
                    }
                    .inferred_artist()
                });

                AlbumReleaseCluster {
                    username,
                    artist,
                    directory,
                    tracks,
                    companion_images,
                    total_size_bytes,
                    speed_kbps,
                    in_queue,
                    target_track_idx,
                }
            })
            .collect();

        // Filter out loose single-track scraps from unrelated peers in Album mode unless it contains the target song or matches relevance
        clusters.retain(|c| {
            c.tracks.len() >= 2
                || c.target_track_idx.is_some()
                || c.relevance_score(&self.picker.target_artist, &self.picker.target_title)
                    >= 50_000
        });

        // Sort dynamically based on active AlbumSortMode
        match self.picker.album_sort_mode {
            AlbumSortMode::FastestPeer => {
                clusters.sort_by(|a, b| {
                    let rel_a =
                        a.relevance_score(&self.picker.target_artist, &self.picker.target_title);
                    let rel_b =
                        b.relevance_score(&self.picker.target_artist, &self.picker.target_title);
                    let sp_a = a.speed_kbps.unwrap_or(0.0);
                    let sp_b = b.speed_kbps.unwrap_or(0.0);
                    rel_b
                        .cmp(&rel_a)
                        .then_with(|| sp_b.partial_cmp(&sp_a).unwrap_or(std::cmp::Ordering::Equal))
                        .then_with(|| a.in_queue.cmp(&b.in_queue))
                        .then_with(|| {
                            b.target_track_idx
                                .is_some()
                                .cmp(&a.target_track_idx.is_some())
                        })
                        .then_with(|| b.tracks.len().cmp(&a.tracks.len()))
                        .then_with(|| a.directory.cmp(&b.directory))
                        .then_with(|| a.username.cmp(&b.username))
                });
            }
            AlbumSortMode::TargetAndTrackCount => {
                clusters.sort_by(|a, b| {
                    let rel_a =
                        a.relevance_score(&self.picker.target_artist, &self.picker.target_title);
                    let rel_b =
                        b.relevance_score(&self.picker.target_artist, &self.picker.target_title);
                    rel_b
                        .cmp(&rel_a)
                        .then_with(|| {
                            b.target_track_idx
                                .is_some()
                                .cmp(&a.target_track_idx.is_some())
                        })
                        .then_with(|| b.tracks.len().cmp(&a.tracks.len()))
                        .then_with(|| a.in_queue.cmp(&b.in_queue))
                        .then_with(|| {
                            let sp_a = a.speed_kbps.unwrap_or(0.0);
                            let sp_b = b.speed_kbps.unwrap_or(0.0);
                            sp_b.partial_cmp(&sp_a).unwrap_or(std::cmp::Ordering::Equal)
                        })
                        .then_with(|| a.directory.cmp(&b.directory))
                        .then_with(|| a.username.cmp(&b.username))
                });
            }
            AlbumSortMode::ShortestQueue => {
                clusters.sort_by(|a, b| {
                    let rel_a =
                        a.relevance_score(&self.picker.target_artist, &self.picker.target_title);
                    let rel_b =
                        b.relevance_score(&self.picker.target_artist, &self.picker.target_title);
                    rel_b
                        .cmp(&rel_a)
                        .then_with(|| a.in_queue.cmp(&b.in_queue))
                        .then_with(|| {
                            let sp_a = a.speed_kbps.unwrap_or(0.0);
                            let sp_b = b.speed_kbps.unwrap_or(0.0);
                            sp_b.partial_cmp(&sp_a).unwrap_or(std::cmp::Ordering::Equal)
                        })
                        .then_with(|| {
                            b.target_track_idx
                                .is_some()
                                .cmp(&a.target_track_idx.is_some())
                        })
                        .then_with(|| b.tracks.len().cmp(&a.tracks.len()))
                        .then_with(|| a.directory.cmp(&b.directory))
                        .then_with(|| a.username.cmp(&b.username))
                });
            }
            AlbumSortMode::HighestQuality => {
                clusters.sort_by(|a, b| {
                    let rel_a =
                        a.relevance_score(&self.picker.target_artist, &self.picker.target_title);
                    let rel_b =
                        b.relevance_score(&self.picker.target_artist, &self.picker.target_title);
                    rel_b
                        .cmp(&rel_a)
                        .then_with(|| {
                            b.max_bit_depth()
                                .unwrap_or(0)
                                .cmp(&a.max_bit_depth().unwrap_or(0))
                        })
                        .then_with(|| {
                            b.max_sample_rate()
                                .unwrap_or(0)
                                .cmp(&a.max_sample_rate().unwrap_or(0))
                        })
                        .then_with(|| {
                            b.max_bitrate()
                                .unwrap_or(0)
                                .cmp(&a.max_bitrate().unwrap_or(0))
                        })
                        .then_with(|| {
                            let sp_a = a.speed_kbps.unwrap_or(0.0);
                            let sp_b = b.speed_kbps.unwrap_or(0.0);
                            sp_b.partial_cmp(&sp_a).unwrap_or(std::cmp::Ordering::Equal)
                        })
                        .then_with(|| a.in_queue.cmp(&b.in_queue))
                        .then_with(|| a.directory.cmp(&b.directory))
                        .then_with(|| a.username.cmp(&b.username))
                });
            }
            AlbumSortMode::ReleaseTitle => {
                clusters.sort_by(|a, b| {
                    let rel_a =
                        a.relevance_score(&self.picker.target_artist, &self.picker.target_title);
                    let rel_b =
                        b.relevance_score(&self.picker.target_artist, &self.picker.target_title);
                    rel_b
                        .cmp(&rel_a)
                        .then_with(|| a.directory.to_lowercase().cmp(&b.directory.to_lowercase()))
                        .then_with(|| a.username.cmp(&b.username))
                });
            }
        }

        // Filter if active (Full-context search across album directory, username, and all track paths)
        let filter = self.picker.filter_text.trim().to_lowercase();
        if !filter.is_empty() {
            let tokens: Vec<&str> = filter.split_whitespace().collect();
            clusters.retain(|c| {
                let mut combined = format!("{} {} ", c.directory, c.username).to_lowercase();
                for t in &c.tracks {
                    combined.push_str(&t.filename.to_lowercase());
                    combined.push(' ');
                }
                let clean_combined: String = combined
                    .chars()
                    .map(|ch| {
                        if ch.is_alphanumeric() || ch.is_whitespace() {
                            ch
                        } else {
                            ' '
                        }
                    })
                    .collect();
                tokens.iter().all(|tok| {
                    let clean_tok: String = tok.chars().filter(|ch| ch.is_alphanumeric()).collect();
                    (!clean_tok.is_empty() && clean_combined.contains(&clean_tok))
                        || combined.contains(tok)
                })
            });
        }

        clusters
    }

    /// Calculates audio quality score for a candidate to enable deterministic sorting.
    pub fn audio_candidate_quality_score(c: &NicotineCandidate) -> u64 {
        let mut score = 0u64;

        let lower = c.filename.to_lowercase();
        if lower.ends_with(".flac") || lower.ends_with(".wav") {
            score += 50_000;
        } else if lower.ends_with(".aiff") || lower.ends_with(".aif") || lower.ends_with(".alac") {
            score += 45_000;
        } else if lower.ends_with(".ape") {
            score += 40_000;
        } else if lower.ends_with(".mp3") {
            score += 10_000;
        } else {
            score += 20_000;
        }

        let bit_depth = c.bit_depth.unwrap_or(16) as u64;
        score += bit_depth * 1_000;

        let sample_rate = c.sample_rate.unwrap_or(44100) as u64;
        score += (sample_rate / 1000) * 100;

        let br = c.bitrate_kbps.unwrap_or(0) as u64;
        score += br.min(9999);

        match c.evaluate_authenticity() {
            crate::harvest::nicotine::AuthenticityBadge::ProbedAuthentic(khz) => {
                score += 100_000 + (khz as u64 * 1_000);
            }
            crate::harvest::nicotine::AuthenticityBadge::GenuineHiRes(_, _) => {
                score += 80_000;
            }
            crate::harvest::nicotine::AuthenticityBadge::GenuineCD => {
                score += 40_000;
            }
            crate::harvest::nicotine::AuthenticityBadge::PlausibleLossless => {
                score += 30_000;
            }
            crate::harvest::nicotine::AuthenticityBadge::SuspectTranscode(_) => {
                score = score.saturating_sub(50_000);
            }
            crate::harvest::nicotine::AuthenticityBadge::ProbedFake(_) => {
                score = score.saturating_sub(100_000);
            }
        }

        score
    }

    /// Returns the indices of candidates/clusters that match the active filter query, sorted by active sort mode.
    pub fn filtered_lossless_indices(&self) -> Vec<usize> {
        if self.picker.download_entire_album {
            return (0..self.album_release_clusters().len()).collect();
        }

        let filter = self.picker.filter_text.trim().to_lowercase();
        let mut indices: Vec<usize> = if filter.is_empty() {
            (0..self.picker.candidates.len()).collect()
        } else {
            let tokens: Vec<&str> = filter.split_whitespace().collect();
            self.picker
                .candidates
                .iter()
                .enumerate()
                .filter(|(_, c)| {
                    let combined = format!(
                        "{} {} {} {} {}",
                        c.filename,
                        c.directory_name(),
                        c.inferred_artist().unwrap_or_default(),
                        c.folder_context(),
                        c.username
                    )
                    .to_lowercase();
                    let clean_combined: String = combined
                        .chars()
                        .map(|ch| {
                            if ch.is_alphanumeric() || ch.is_whitespace() {
                                ch
                            } else {
                                ' '
                            }
                        })
                        .collect();
                    tokens.iter().all(|t| {
                        let clean_t: String = t.chars().filter(|ch| ch.is_alphanumeric()).collect();
                        (!clean_t.is_empty() && clean_combined.contains(&clean_t))
                            || combined.contains(t)
                    })
                })
                .map(|(idx, _)| idx)
                .collect()
        };

        match self.picker.album_sort_mode {
            AlbumSortMode::FastestPeer => {
                indices.sort_by(|&a, &b| {
                    let ca = &self.picker.candidates[a];
                    let cb = &self.picker.candidates[b];
                    let rel_a =
                        ca.relevance_score(&self.picker.target_artist, &self.picker.target_title);
                    let rel_b =
                        cb.relevance_score(&self.picker.target_artist, &self.picker.target_title);
                    let speed_a = ca.speed_kbps.unwrap_or(0.0);
                    let speed_b = cb.speed_kbps.unwrap_or(0.0);
                    rel_b
                        .cmp(&rel_a)
                        .then_with(|| {
                            speed_b
                                .partial_cmp(&speed_a)
                                .unwrap_or(std::cmp::Ordering::Equal)
                        })
                        .then_with(|| ca.in_queue.cmp(&cb.in_queue))
                });
            }
            AlbumSortMode::HighestQuality => {
                indices.sort_by(|&a, &b| {
                    let ca = &self.picker.candidates[a];
                    let cb = &self.picker.candidates[b];
                    let rel_a =
                        ca.relevance_score(&self.picker.target_artist, &self.picker.target_title);
                    let rel_b =
                        cb.relevance_score(&self.picker.target_artist, &self.picker.target_title);
                    rel_b.cmp(&rel_a).then_with(|| {
                        Self::audio_candidate_quality_score(cb)
                            .cmp(&Self::audio_candidate_quality_score(ca))
                    })
                });
            }
            AlbumSortMode::ShortestQueue => {
                indices.sort_by(|&a, &b| {
                    let ca = &self.picker.candidates[a];
                    let cb = &self.picker.candidates[b];
                    let rel_a =
                        ca.relevance_score(&self.picker.target_artist, &self.picker.target_title);
                    let rel_b =
                        cb.relevance_score(&self.picker.target_artist, &self.picker.target_title);
                    rel_b
                        .cmp(&rel_a)
                        .then_with(|| ca.in_queue.cmp(&cb.in_queue))
                        .then_with(|| {
                            let speed_a = ca.speed_kbps.unwrap_or(0.0);
                            let speed_b = cb.speed_kbps.unwrap_or(0.0);
                            speed_b
                                .partial_cmp(&speed_a)
                                .unwrap_or(std::cmp::Ordering::Equal)
                        })
                });
            }
            AlbumSortMode::TargetAndTrackCount => {
                indices.sort_by(|&a, &b| {
                    let ca = &self.picker.candidates[a];
                    let cb = &self.picker.candidates[b];
                    let rel_a =
                        ca.relevance_score(&self.picker.target_artist, &self.picker.target_title);
                    let rel_b =
                        cb.relevance_score(&self.picker.target_artist, &self.picker.target_title);
                    rel_b
                        .cmp(&rel_a)
                        .then_with(|| {
                            cb.score
                                .partial_cmp(&ca.score)
                                .unwrap_or(std::cmp::Ordering::Equal)
                        })
                        .then_with(|| ca.filename.len().cmp(&cb.filename.len()))
                });
            }
            AlbumSortMode::ReleaseTitle => {
                indices.sort_by(|&a, &b| {
                    let ca = &self.picker.candidates[a];
                    let cb = &self.picker.candidates[b];
                    let rel_a =
                        ca.relevance_score(&self.picker.target_artist, &self.picker.target_title);
                    let rel_b =
                        cb.relevance_score(&self.picker.target_artist, &self.picker.target_title);
                    rel_b
                        .cmp(&rel_a)
                        .then_with(|| ca.filename.to_lowercase().cmp(&cb.filename.to_lowercase()))
                });
            }
        }

        indices
    }
}
