use crate::dsp::player::{build_track_info, TrackInfo, TrackPlayer, STREAM_PREFILL_WATERMARK};
use crate::dsp::resampler::FixedRateConverter;
use std::path::Path;
use symphonia::core::audio::SampleBuffer;
use symphonia::core::codecs::DecoderOptions;
use symphonia::core::errors::Error;
use symphonia::core::formats::{FormatOptions, SeekMode, SeekTo};
use symphonia::core::io::MediaSourceStream;
use symphonia::core::meta::MetadataOptions;
use symphonia::core::probe::Hint;
use symphonia::core::units::Time;

impl TrackPlayer {
    #[allow(clippy::too_many_arguments)]
    pub(super) fn stream_with_symphonia(
        path: &Path,
        target_sr: u32,
        start_secs: f32,
        duration_hint_secs: Option<f32>,
        push_chunk: &impl Fn(&[[f32; 2]]) -> Option<usize>,
        is_cancelled: &impl Fn() -> bool,
        mark_eof: &impl Fn(),
        on_ready: &mut impl FnMut(&TrackInfo),
    ) -> Result<TrackInfo, String> {
        let file = std::fs::File::open(path).map_err(|e| format!("Failed to open file: {}", e))?;
        let mss = MediaSourceStream::new(Box::new(file), Default::default());

        let mut hint = Hint::new();
        if let Some(ext) = path.extension().and_then(|e| e.to_str()) {
            hint.with_extension(ext);
        }

        let probed = symphonia::default::get_probe()
            .format(
                &hint,
                mss,
                &FormatOptions::default(),
                &MetadataOptions::default(),
            )
            .map_err(|e| format!("Failed to probe audio format: {}", e))?;

        let mut format = probed.format;
        let track = format
            .tracks()
            .iter()
            .find(|t| t.codec_params.codec != symphonia::core::codecs::CODEC_TYPE_NULL)
            .ok_or_else(|| "No supported audio track found in file".to_string())?;

        let track_id = track.id;
        let codec_params = track.codec_params.clone();
        let mut original_rate = codec_params.sample_rate.unwrap_or(44_100).max(8_000);
        let expected_duration_secs =
            crate::harvest::stream_resolver::symphonia_duration_secs(&codec_params);
        let channels = codec_params.channels.map(|c| c.count() as u32).unwrap_or(2);

        let mut est_duration = expected_duration_secs.map(|d| d as f32).unwrap_or(0.0);
        if est_duration <= 0.01 || est_duration < 15.0 {
            if let Some(probed_dur) = crate::harvest::stream_resolver::probe_media(path)
                .and_then(|m| m.duration_secs)
                .map(|d| d as f32)
            {
                if probed_dur > 0.01
                    && (est_duration <= 0.01
                        || (est_duration < 15.0 && probed_dur >= est_duration * 2.0))
                {
                    est_duration = probed_dur;
                }
            }
        }
        if est_duration <= 0.01 {
            if let Some(hint) = duration_hint_secs.filter(|d| d.is_finite() && *d > 0.0) {
                est_duration = hint;
            }
        }

        if start_secs > 0.05 {
            let secs = start_secs.floor() as u64;
            let frac = (start_secs as f64) - (secs as f64);
            let _ = format.seek(
                SeekMode::Coarse,
                SeekTo::Time {
                    time: Time::new(secs, frac.clamp(0.0, 0.999999)),
                    track_id: Some(track_id),
                },
            );
        }

        let mut decoder = symphonia::default::get_codecs()
            .make(&codec_params, &DecoderOptions::default())
            .map_err(|e| format!("Failed to create audio decoder: {}", e))?;

        let mut info = build_track_info(path, est_duration, target_sr);
        let mut converter: Option<FixedRateConverter> = if original_rate != target_sr {
            Some(FixedRateConverter::new(original_rate, target_sr))
        } else {
            None
        };
        let mut chunk_stereo: Vec<[f32; 2]> = Vec::with_capacity(4096);
        let mut resampled_buf: Vec<[f32; 2]> = Vec::with_capacity(4096);
        let mut total_src_frames: u64 = 0;
        let mut total_out_frames: u64 = 0;

        loop {
            if is_cancelled() {
                return Ok(info);
            }
            let packet = match format.next_packet() {
                Ok(p) => p,
                Err(Error::IoError(e)) if e.kind() == std::io::ErrorKind::UnexpectedEof => break,
                Err(Error::ResetRequired) => continue,
                Err(_) => break,
            };

            if packet.track_id() != track_id {
                continue;
            }

            match decoder.decode(&packet) {
                Ok(audio_buf) => {
                    let spec = *audio_buf.spec();
                    if spec.rate > 0 && spec.rate != original_rate {
                        original_rate = spec.rate;
                        converter = if original_rate != target_sr {
                            Some(FixedRateConverter::new(original_rate, target_sr))
                        } else {
                            None
                        };
                    }
                    let buf_channels = spec.channels.count().max(1);
                    let mut sample_buf =
                        SampleBuffer::<f32>::new(audio_buf.capacity() as u64, spec);
                    sample_buf.copy_interleaved_ref(audio_buf);
                    let raw = sample_buf.samples();

                    chunk_stereo.clear();
                    if buf_channels >= 2 {
                        for c in raw.chunks_exact(buf_channels) {
                            chunk_stereo.push([c[0], c[1]]);
                        }
                    } else if channels == 1 || buf_channels == 1 {
                        for &s in raw {
                            chunk_stereo.push([s, s]);
                        }
                    }
                    if chunk_stereo.is_empty() {
                        continue;
                    }
                    total_src_frames += chunk_stereo.len() as u64;

                    let to_push: &[[f32; 2]] = if let Some(conv) = converter.as_mut() {
                        resampled_buf.clear();
                        conv.process_block(&chunk_stereo, &mut resampled_buf);
                        &resampled_buf
                    } else {
                        &chunk_stereo
                    };

                    if !to_push.is_empty() {
                        total_out_frames += to_push.len() as u64;
                        if !Self::push_blocking_cancellable(push_chunk, to_push, is_cancelled) {
                            return Ok(info);
                        }
                        if total_out_frames >= STREAM_PREFILL_WATERMARK as u64 {
                            on_ready(&info);
                        }
                    }
                }
                Err(Error::DecodeError(_)) => continue,
                Err(Error::ResetRequired) => {
                    decoder.reset();
                    continue;
                }
                Err(_) => break,
            }
        }

        if let Some(conv) = converter.as_mut() {
            resampled_buf.clear();
            conv.flush(&mut resampled_buf);
            if !resampled_buf.is_empty() {
                let _ = Self::push_blocking_cancellable(push_chunk, &resampled_buf, is_cancelled);
            }
        }

        if total_src_frames == 0 {
            return Err("Decoded zero audio samples from track".to_string());
        }

        if start_secs <= 0.05 {
            let decoded_dur = total_src_frames as f64 / (original_rate.max(1) as f64);
            if let Some(expected_dur) = expected_duration_secs {
                if expected_dur > 0.0 && decoded_dur < expected_dur * 0.95 {
                    return Err(format!(
                        "Symphonia decoded incomplete stream ({:.2}s of {:.2}s)",
                        decoded_dur, expected_dur
                    ));
                }
            }
            info.duration_secs = decoded_dur as f32;
        }
        // Mark EOF before publishing ready so short tracks (< STREAM_PREFILL_WATERMARK) drain cleanly.
        mark_eof();
        on_ready(&info);
        Ok(info)
    }

    /// Decodes an audio file using Symphonia (native pure-Rust for MP3, FLAC, WAV, OGG).
    pub fn decode_with_symphonia(&self, path: &Path) -> Result<(Vec<[f32; 2]>, u32), String> {
        let file = std::fs::File::open(path).map_err(|e| format!("Failed to open file: {}", e))?;
        let mss = MediaSourceStream::new(Box::new(file), Default::default());

        let mut hint = Hint::new();
        if let Some(ext) = path.extension().and_then(|e| e.to_str()) {
            hint.with_extension(ext);
        }

        let format_opts = FormatOptions::default();
        let metadata_opts = MetadataOptions::default();
        let probed = symphonia::default::get_probe()
            .format(&hint, mss, &format_opts, &metadata_opts)
            .map_err(|e| format!("Failed to probe audio format: {}", e))?;

        let mut format = probed.format;
        let track = format
            .tracks()
            .iter()
            .find(|t| t.codec_params.codec != symphonia::core::codecs::CODEC_TYPE_NULL)
            .ok_or_else(|| "No supported audio track found in file".to_string())?;

        let track_id = track.id;
        let mut original_rate = track.codec_params.sample_rate.unwrap_or(44100);
        let expected_duration_secs =
            crate::harvest::stream_resolver::symphonia_duration_secs(&track.codec_params);
        let channels = track
            .codec_params
            .channels
            .map(|c| c.count() as u32)
            .unwrap_or(2);

        let decoder_opts = DecoderOptions::default();
        let mut decoder = symphonia::default::get_codecs()
            .make(&track.codec_params, &decoder_opts)
            .map_err(|e| format!("Failed to create audio decoder: {}", e))?;

        let mut decoded_stereo: Vec<[f32; 2]> = Vec::new();

        loop {
            let packet = match format.next_packet() {
                Ok(p) => p,
                Err(Error::IoError(e)) if e.kind() == std::io::ErrorKind::UnexpectedEof => break,
                Err(Error::ResetRequired) => continue,
                Err(_) => break,
            };

            if packet.track_id() != track_id {
                continue;
            }

            match decoder.decode(&packet) {
                Ok(audio_buf) => {
                    let spec = *audio_buf.spec();
                    if spec.rate > 0 {
                        original_rate = spec.rate;
                    }
                    let buf_channels = spec.channels.count().max(1);
                    let mut sample_buf =
                        SampleBuffer::<f32>::new(audio_buf.capacity() as u64, spec);
                    sample_buf.copy_interleaved_ref(audio_buf);
                    let raw_samples = sample_buf.samples();

                    if buf_channels >= 2 {
                        for chunk in raw_samples.chunks_exact(buf_channels) {
                            decoded_stereo.push([chunk[0], chunk[1]]);
                        }
                    } else if channels == 1 || buf_channels == 1 {
                        for &s in raw_samples {
                            decoded_stereo.push([s, s]);
                        }
                    }
                }
                Err(Error::DecodeError(_)) => continue,
                Err(Error::ResetRequired) => {
                    decoder.reset();
                    continue;
                }
                Err(_) => break,
            }
        }

        if decoded_stereo.is_empty() {
            return Err("Decoded zero audio samples from track".to_string());
        }

        if let Some(expected_dur) = expected_duration_secs {
            let decoded_dur = decoded_stereo.len() as f64 / (original_rate.max(1) as f64);
            if expected_dur > 0.0 && decoded_dur < expected_dur * 0.95 {
                return Err(format!(
                    "Symphonia decoded incomplete stream ({:.2}s of {:.2}s)",
                    decoded_dur, expected_dur
                ));
            }
        }

        Ok((decoded_stereo, original_rate))
    }
}
