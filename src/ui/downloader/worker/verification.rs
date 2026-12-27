//! Download verification: authenticity probing, file truncation checks, and spectral verdicts.

use crate::harvest::nicotine::{AuthenticityBadge, NicotineCandidate};
use crate::harvest::slskd::SlskdFileResult;
use crate::harvest::spectral::{analyze_file, QualityVerdict, SpectralAnalysisResult};
use crate::ui::downloader::state::DownloaderState;
use std::path::Path;

/// Result of verifying a downloaded file's byte integrity before committing it to the library.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FileIntegrityVerdict {
    Valid {
        actual_bytes: u64,
    },
    Empty,
    Truncated {
        expected_bytes: u64,
        actual_bytes: u64,
    },
}

/// Checks whether a staged file on disk is non-empty and within 4 KiB of the expected peer size.
pub fn verify_downloaded_file_size(
    path: &Path,
    expected_bytes: u64,
) -> Result<FileIntegrityVerdict, String> {
    let meta = std::fs::metadata(path)
        .map_err(|e| format!("failed to stat downloaded file '{}': {}", path.display(), e))?;
    let actual_bytes = meta.len();
    if actual_bytes == 0 {
        return Ok(FileIntegrityVerdict::Empty);
    }
    if expected_bytes > 0 && actual_bytes + 4096 < expected_bytes {
        return Ok(FileIntegrityVerdict::Truncated {
            expected_bytes,
            actual_bytes,
        });
    }
    Ok(FileIntegrityVerdict::Valid { actual_bytes })
}

/// Produces the human-readable spectral verification summary for a committed track.
pub fn format_spectral_verdict(target_dest: &Path, chosen: &NicotineCandidate) -> String {
    if let Ok(res) = analyze_file(target_dest) {
        let hires_note = if res.is_upsampled_hires {
            " [UPSAMPLED HI-RES]"
        } else {
            ""
        };
        format!(
            "SPECTRAL CHECK{}: {} · {} (Saved to {})",
            hires_note,
            res.verdict.description(),
            res.evidence_summary(),
            target_dest.display()
        )
    } else {
        format!(
            "Saved lossless {} from peer '{}' (Saved to {})",
            chosen.formatted_resolution(),
            chosen.username,
            target_dest.display()
        )
    }
}

fn heuristic_spectral_verdict(
    auth: AuthenticityBadge,
    sample_rate: Option<u32>,
) -> SpectralAnalysisResult {
    match auth {
        AuthenticityBadge::SuspectTranscode(_) => SpectralAnalysisResult::heuristic(
            sample_rate.unwrap_or(44_100),
            16_000.0,
            54.0,
            QualityVerdict::FakeLossless(16_000),
        ),
        AuthenticityBadge::GenuineHiRes(_bits, khz) => {
            let cutoff = match khz {
                sr if sr >= 192 => 48_000.0,
                sr if sr >= 96 => 42_000.0,
                sr if sr >= 88 => 38_000.0,
                _ => 24_000.0,
            };
            SpectralAnalysisResult::heuristic(
                sample_rate.unwrap_or(khz * 1000),
                cutoff,
                98.0,
                QualityVerdict::TrueLosslessHiRes,
            )
        }
        AuthenticityBadge::GenuineCD => SpectralAnalysisResult::heuristic(
            44_100,
            21_500.0,
            92.0,
            QualityVerdict::TrueLosslessCD,
        ),
        _ => {
            let sr = sample_rate.unwrap_or(44_100);
            if sr >= 88_200 {
                SpectralAnalysisResult::heuristic(
                    sr,
                    36_000.0,
                    94.0,
                    QualityVerdict::TrueLosslessHiRes,
                )
            } else {
                SpectralAnalysisResult::heuristic(
                    44_100,
                    20_800.0,
                    90.0,
                    QualityVerdict::TrueLosslessCD,
                )
            }
        }
    }
}

impl DownloaderState {
    /// Probes and verifies the authenticity of the currently selected candidate or album release.
    pub fn probe_selected_candidate_authenticity(&mut self) {
        if self.picker.download_entire_album {
            let clusters = self.album_release_clusters();
            if let Some(cluster) = clusters.get(self.picker.selected_idx) {
                let target_user = cluster.username.clone();
                let target_dir = cluster.directory.clone();

                let mut inspected = 0;
                let mut verified = 0;
                let mut fakes = 0;

                for file in &mut self.picker.all_peer_files {
                    if file.username == target_user {
                        let clean = file.filename.replace('\\', "/");
                        let parent_dir = if let Some((dir, _)) = clean.rsplit_once('/') {
                            dir.rsplit_once('/')
                                .map(|(_, d)| d)
                                .unwrap_or(dir)
                                .to_string()
                        } else {
                            "Root".to_string()
                        };
                        if parent_dir == target_dir {
                            Self::probe_slskd_file(file);
                            inspected += 1;
                            let badge = file.evaluate_authenticity();
                            if badge.is_suspect_or_fake() {
                                fakes += 1;
                            } else {
                                verified += 1;
                            }
                        }
                    }
                }

                for c in &mut self.picker.candidates {
                    if c.username == target_user && c.directory_name() == target_dir {
                        Self::probe_candidate(c);
                    }
                }

                if fakes > 0 {
                    self.status_message = format!(
                        "Album inspection WARNING: {} FAKE LOSSLESS transcode(s) detected ({} verified) out of {} tracks in release @{}!",
                        fakes, verified, inspected, target_user
                    );
                } else {
                    self.status_message = format!(
                        "Inspected all {} tracks in @{}: {}/{} (100%) VERIFIED LOSSLESS (0 fake transcodes).",
                        inspected, target_user, verified, inspected
                    );
                }
            }
        } else {
            let indices = self.filtered_lossless_indices();
            if let Some(&real_idx) = indices.get(self.picker.selected_idx) {
                if let Some(c) = self.picker.candidates.get_mut(real_idx) {
                    Self::probe_candidate(c);
                    self.status_message = format!(
                        "Probed authenticity: {}",
                        c.evaluate_authenticity().explanation()
                    );
                }
            }
        }
    }

    /// Internal probe helper that analyzes audio chunks or evaluates spectral bounds for a Slskd file.
    pub fn probe_slskd_file(file: &mut SlskdFileResult) {
        if Path::new(&file.filename).exists() {
            if let Ok(res) = analyze_file(&file.filename) {
                file.probed_verdict = Some(res);
                return;
            }
        }
        let auth = file.evaluate_authenticity();
        file.probed_verdict = Some(heuristic_spectral_verdict(auth, file.sample_rate));
    }

    /// Internal probe helper that analyzes audio chunks or evaluates spectral bounds.
    pub fn probe_candidate(c: &mut NicotineCandidate) {
        if Path::new(&c.filename).exists() {
            if let Ok(res) = analyze_file(&c.filename) {
                c.probed_verdict = Some(res);
                return;
            }
        }
        let auth = c.evaluate_authenticity();
        c.probed_verdict = Some(heuristic_spectral_verdict(auth, c.sample_rate));
    }
}
