use crate::dsp::player::{
    build_track_info, PlaybackErrorKind, TrackInfo, TrackPlayer, STREAM_PREFILL_WATERMARK,
};
use std::io::Read;
use std::path::Path;
use std::process::Child;
use std::process::{Command, Stdio};
use std::sync::atomic::Ordering;
use std::sync::Mutex;

impl TrackPlayer {
    #[allow(clippy::too_many_arguments)]
    pub(super) fn stream_with_ffmpeg(
        gen: u64,
        ffmpeg_bin: &std::ffi::OsStr,
        path: &Path,
        target_sr: u32,
        start_secs: f32,
        duration_hint_secs: Option<f32>,
        push_chunk: &impl Fn(&[[f32; 2]]) -> Option<usize>,
        is_cancelled: &impl Fn() -> bool,
        mark_eof: &impl Fn(),
        on_ready: &mut impl FnMut(&TrackInfo),
        active_children: &Mutex<Vec<(u64, Child)>>,
    ) -> Result<TrackInfo, (PlaybackErrorKind, String)> {
        let probed_dur = crate::harvest::stream_resolver::probe_media(path)
            .and_then(|m| m.duration_secs)
            .map(|d| d as f32)
            .unwrap_or(0.0);
        let initial_dur = if probed_dur > 0.01 {
            probed_dur
        } else {
            duration_hint_secs
                .filter(|d| d.is_finite() && *d > 0.0)
                .unwrap_or(0.0)
        };
        let mut info = build_track_info(path, initial_dur, target_sr);

        let sr_str = format!("{}", target_sr);
        let mut cmd = Command::new(ffmpeg_bin);
        cmd.args(["-nostdin", "-v", "error"]);
        if start_secs > 0.05 {
            cmd.args(["-ss", &format!("{:.3}", start_secs)]);
        }
        cmd.args([
            "-i",
            path.to_str()
                .ok_or((PlaybackErrorKind::DecoderFailed, "Invalid path".to_string()))?,
            "-f",
            "f32le",
            "-acodec",
            "pcm_f32le",
            "-ar",
            &sr_str,
            "-ac",
            "2",
            "pipe:1",
        ])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());

        let mut child = cmd.spawn().map_err(|e| {
            let kind = if e.kind() == std::io::ErrorKind::NotFound {
                PlaybackErrorKind::MissingDecoder
            } else {
                PlaybackErrorKind::DecoderFailed
            };
            (kind, format!("Failed to spawn ffmpeg decoder: {}", e))
        })?;
        let mut stdout = match child.stdout.take() {
            Some(s) => s,
            None => {
                let _ = child.kill();
                let _ = child.wait();
                return Err((
                    PlaybackErrorKind::DecoderFailed,
                    "Failed to capture ffmpeg stdout".to_string(),
                ));
            }
        };

        // Register child so cancellation on the UI thread can hand it to the off-UI reaper.
        if is_cancelled() {
            drop(stdout);
            let _ = child.kill();
            let _ = child.wait();
            return Ok(info);
        }
        if let Ok(mut children) = active_children.lock() {
            children.push((gen, child));
        }
        // Re-check after registration to close the cancellation TOCTOU window.
        let take_child = || -> Option<Child> {
            let mut children = active_children.lock().ok()?;
            let pos = children.iter().position(|(g, _)| *g == gen)?;
            Some(children.swap_remove(pos).1)
        };
        if is_cancelled() {
            drop(stdout);
            if let Some(mut c) = take_child() {
                let _ = c.kill();
                let _ = c.wait();
            }
            return Ok(info);
        }

        let mut byte_buf = [0u8; 8192]; // 1024 stereo frames per read
        let mut frames = Vec::with_capacity(1024);
        let mut carry = [0u8; 8];
        let mut carry_len = 0usize;
        let mut total_out_frames: u64 = 0;

        loop {
            if is_cancelled() {
                drop(stdout);
                if let Some(mut c) = take_child() {
                    let _ = c.kill();
                    let _ = c.wait();
                }
                return Ok(info);
            }
            match stdout.read(&mut byte_buf) {
                Ok(0) => break,
                Ok(n) => {
                    frames.clear();
                    let mut offset = 0usize;
                    if carry_len > 0 {
                        let need = 8 - carry_len;
                        if n < need {
                            carry[carry_len..carry_len + n].copy_from_slice(&byte_buf[..n]);
                            carry_len += n;
                            continue;
                        }
                        carry[carry_len..8].copy_from_slice(&byte_buf[..need]);
                        let l = f32::from_le_bytes([carry[0], carry[1], carry[2], carry[3]]);
                        let r = f32::from_le_bytes([carry[4], carry[5], carry[6], carry[7]]);
                        frames.push([l, r]);
                        offset = need;
                        carry_len = 0;
                    }
                    let rem = n - offset;
                    for chunk in byte_buf[offset..offset + (rem / 8) * 8].chunks_exact(8) {
                        let l = f32::from_le_bytes([chunk[0], chunk[1], chunk[2], chunk[3]]);
                        let r = f32::from_le_bytes([chunk[4], chunk[5], chunk[6], chunk[7]]);
                        frames.push([l, r]);
                    }
                    let tail = rem % 8;
                    if tail > 0 {
                        carry[..tail].copy_from_slice(&byte_buf[n - tail..n]);
                        carry_len = tail;
                    }
                    if !frames.is_empty() {
                        total_out_frames += frames.len() as u64;
                        if !Self::push_blocking_cancellable(push_chunk, &frames, is_cancelled) {
                            drop(stdout);
                            if let Some(mut c) = take_child() {
                                let _ = c.kill();
                                let _ = c.wait();
                            }
                            return Ok(info);
                        }
                        if total_out_frames >= STREAM_PREFILL_WATERMARK as u64 {
                            on_ready(&info);
                        }
                    }
                }
                Err(ref e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
                Err(_) => break,
            }
        }

        drop(stdout);
        if is_cancelled() {
            if let Some(mut c) = take_child() {
                let _ = c.kill();
                let _ = c.wait();
            }
            return Ok(info);
        }
        let Some(mut child) = take_child() else {
            return Ok(info);
        };
        let status = child.wait().map_err(|e| {
            (
                PlaybackErrorKind::DecoderFailed,
                format!("ffmpeg decoder failed to exit: {}", e),
            )
        })?;
        if !status.success() || total_out_frames == 0 {
            return Err((
                PlaybackErrorKind::DecoderFailed,
                "ffmpeg decoding returned empty or error exit status".to_string(),
            ));
        }
        if start_secs <= 0.05 && total_out_frames > 0 {
            let actual_dur = total_out_frames as f32 / (target_sr.max(1) as f32);
            if info.duration_secs <= 0.01 || (actual_dur - info.duration_secs).abs() > 1.0 {
                info.duration_secs = actual_dur;
            }
        }
        mark_eof();
        on_ready(&info);
        Ok(info)
    }

    /// Decodes an audio file using ffmpeg fallback (seamlessly decodes WebM, Opus, AAC, M4A, ALAC, etc.).
    pub fn decode_with_ffmpeg(&self, path: &Path) -> Result<(Vec<[f32; 2]>, u32), String> {
        let target_sr = self.target_sample_rate.load(Ordering::Relaxed).max(8000);
        let sr_str = format!("{}", target_sr);
        let mut decode_proc = Command::new("ffmpeg")
            .args([
                "-nostdin",
                "-v",
                "error",
                "-i",
                path.to_str().ok_or("Invalid path")?,
                "-f",
                "f32le",
                "-acodec",
                "pcm_f32le",
                "-ar",
                &sr_str,
                "-ac",
                "2",
                "pipe:1",
            ])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|e| format!("Failed to spawn ffmpeg decoder: {}", e))?;

        let mut raw_bytes = Vec::new();
        if let Some(mut stdout) = decode_proc.stdout.take() {
            let _ = stdout.read_to_end(&mut raw_bytes);
        }

        let status = decode_proc
            .wait()
            .map_err(|e| format!("ffmpeg decoder failed to exit: {}", e))?;
        if !status.success() || raw_bytes.len() < 8 {
            return Err("ffmpeg decoding returned empty or error exit status".to_string());
        }

        let total_frames = (raw_bytes.len() / 4) / 2;
        let mut buffer: Vec<[f32; 2]> = Vec::with_capacity(total_frames);
        for chunk in raw_bytes.chunks_exact(8) {
            let left = f32::from_le_bytes([chunk[0], chunk[1], chunk[2], chunk[3]]);
            let right = f32::from_le_bytes([chunk[4], chunk[5], chunk[6], chunk[7]]);
            buffer.push([left, right]);
        }

        Ok((buffer, target_sr))
    }
}
