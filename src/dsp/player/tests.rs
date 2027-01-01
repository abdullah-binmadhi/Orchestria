use super::*;
use std::time::Duration;

#[test]
fn partial_final_block_silences_tail_and_completes_session_once() {
    let player = TrackPlayer::new(48_000.0);
    player.load_test_samples(vec![[0.25, -0.5]; 67]);
    player.set_volume_pct(100);
    player.play();
    let session = player.current_session();
    let mut block = [[1.0; 2]; 64];
    assert_eq!(player.read_frames(&mut block), 64);
    assert_eq!(player.consume_completion(), None);
    assert_eq!(player.read_frames(&mut block), 3);
    assert_eq!(block[..3], [[0.25, -0.5]; 3]);
    assert_eq!(block[3..], [[0.0; 2]; 61]);
    assert_eq!(
        player.consume_completion(),
        Some(TrackCompletion { session })
    );
    assert_eq!(player.read_frames(&mut block), 0);
    assert_eq!(player.consume_completion(), None);
}

#[test]
fn test_track_player_initial_state() {
    let player = TrackPlayer::new(48000.0);
    assert!(!player.is_playing());
    assert!(!player.has_track());
    assert_eq!(player.progress(), (0.0, 0.0));
}

#[test]
fn test_track_player_toggle_and_seek() {
    let player = TrackPlayer::new(48000.0);
    player.load_test_samples(vec![[0.5, -0.5]; 48000 * 10]); // 10 seconds of audio
    assert!(!player.is_playing());
    assert!(player.toggle());
    assert!(player.is_playing());
    assert!(!player.toggle());
    assert!(!player.is_playing());

    // Seek forward 3 seconds
    player.seek_by(3.0);
    assert_eq!(player.position.load(Ordering::SeqCst), 48000 * 3);

    // Read 100 frames with full volume
    let mut buf = [[0.0f32; 2]; 100];
    player.set_volume(1.0);
    player.play();
    let read = player.read_frames(&mut buf);
    assert_eq!(read, 100);
    assert_eq!(buf[0], [0.5, -0.5]);
}

#[test]
fn test_track_player_volume_adjustment() {
    let player = TrackPlayer::new(48000.0);
    player.set_volume(1.0);
    assert_eq!(player.volume(), 1.0);

    // Adjust volume down by 20%
    let v = player.adjust_volume(-0.2);
    assert!((v - 0.8).abs() < 1e-4);
    assert!((player.volume() - 0.8).abs() < 1e-4);

    // Read frames with volume scaling applied
    player.load_test_samples(vec![[1.0, 1.0]; 100]);
    player.play();
    let mut buf = [[0.0f32; 2]; 10];
    let read = player.read_frames(&mut buf);
    assert_eq!(read, 10);
    assert!((buf[0][0] - 0.8).abs() < 1e-4);
    assert!((buf[0][1] - 0.8).abs() < 1e-4);

    // Mute
    player.set_volume(0.0);
    assert_eq!(player.volume(), 0.0);
    let mut mute_buf = [[0.0f32; 2]; 10];
    player.seek_by(-1.0);
    player.read_frames(&mut mute_buf);
    assert_eq!(mute_buf[0], [0.0, 0.0]);

    // Restore audible volume so filtered test runs do not inherit 0.0 from temp volume.json.
    player.set_volume(1.0);
}

#[test]
fn test_track_player_finished_detection() {
    let player = TrackPlayer::new(48000.0);
    assert!(!player.is_finished());

    player.load_test_samples(vec![[0.1, 0.1]; 50]);

    player.play();
    assert!(!player.is_finished());

    // Read all 50 frames
    let mut buf = [[0.0f32; 2]; 50];
    let read = player.read_frames(&mut buf);
    assert_eq!(read, 50);

    // Next read will trigger auto-pause and mark finished
    let mut extra_buf = [[0.0f32; 2]; 10];
    let extra_read = player.read_frames(&mut extra_buf);
    assert_eq!(extra_read, 0);
    assert!(!player.is_playing());
    assert!(player.is_finished());

    // Test atomic consumption
    assert!(player.consume_finished());
    assert!(!player.is_finished());
    assert!(!player.consume_finished());

    // Stopping resets finished flag
    player.stop();
    assert!(!player.is_finished());
}

#[test]
fn test_sinc_resampler_treble_linearity() {
    let in_rate = 44100.0f64;
    let out_rate = 48000.0f64;
    let n_in = 2048;
    let freq = 12000.0f64;
    let mut input_audio = Vec::with_capacity(n_in);
    for i in 0..n_in {
        let s = (2.0 * std::f64::consts::PI * freq * (i as f64) / in_rate).sin() as f32 * 0.70;
        input_audio.push([s, s]);
    }

    let ratio = in_rate / out_rate;
    let out_len = ((input_audio.len() as f64) / ratio) as usize;
    let mut resampled = Vec::with_capacity(out_len);
    let mut history = [[0.0f32; 2]; 16];
    let n_samples = input_audio.len();

    for i in 0..out_len {
        let src_pos = i as f64 * ratio;
        let center_idx = src_pos.floor() as isize;
        let frac = (src_pos - center_idx as f64) as f32;

        for k in 0..16 {
            let sample_idx = (center_idx - 7 + k as isize)
                .clamp(0, n_samples.saturating_sub(1) as isize)
                as usize;
            history[k] = input_audio[sample_idx];
        }
        resampled.push(crate::dsp::servo::sinc_interp_16(&history, frac));
    }

    let interior_peak = resampled[200..resampled.len() - 200]
        .iter()
        .map(|f| f[0].abs())
        .fold(0.0f32, f32::max);

    assert!(
        (interior_peak - 0.70).abs() < 0.035,
        "12kHz treble tone amplitude must be preserved by sinc resampler: got {}, expected ~0.70",
        interior_peak
    );
}

#[test]
fn test_probe_real_files() {
    let player = TrackPlayer::new(48000.0);
    let webm_path = std::env::temp_dir()
        .join("orchestria_stream_BriCie - 【BriCie】 White Silence (English Cover).webm");
    if webm_path.exists() {
        let res_webm = player.load_file(&webm_path);
        assert!(
            res_webm.is_ok(),
            "BriCie webm should decode successfully via ffmpeg fallback"
        );
        let info = res_webm.unwrap();
        assert!(info.duration_secs > 400.0);
        assert_eq!(info.channels, 2);
    }
}

#[test]
fn test_v1_2_1_empty_player_cannot_fake_play_or_toggle() {
    let player = TrackPlayer::new(48000.0);
    assert!(!player.has_loaded_audio());
    assert!(!player.is_playing());

    player.play();
    assert!(
        !player.is_playing(),
        "Empty TrackPlayer::play() must not fake-play"
    );

    let toggled = player.toggle();
    assert!(!toggled, "Empty TrackPlayer::toggle() must return false");
    assert!(
        !player.is_playing(),
        "Empty TrackPlayer::toggle() must keep is_playing=false"
    );
}

#[test]
fn test_track_player_load_pcm_and_ab_loop() {
    let player = TrackPlayer::new(1000.0);
    let data: Vec<[f32; 2]> = (0..100).map(|i| [i as f32, -(i as f32)]).collect();
    let info = TrackInfo {
        file_path: PathBuf::from("mem.wav"),
        title: "Mem".to_string(),
        artist: "Test".to_string(),
        duration_secs: 0.1,
        sample_rate: 1000,
        channels: 2,
        format: "WAV".to_string(),
    };
    player.load_pcm_buffer(data, info);
    player.set_volume(1.0);
    assert!(player.has_loaded_audio());

    player.set_loop_region(true, 10, 20);
    assert!(player.is_loop_enabled());
    player.play();

    let mut buf = [[0.0f32; 2]; 25];
    let read = player.read_frames(&mut buf);
    assert_eq!(read, 25);
    assert_eq!(buf[0][0], 10.0);
    assert_eq!(buf[9][0], 19.0);
    assert_eq!(buf[10][0], 10.0);
    assert_eq!(buf[24][0], 14.0);
    assert!(player.is_playing());
    assert!(!player.is_finished());

    player.seek_to_secs(0.05);
    assert_eq!(player.position.load(Ordering::SeqCst), 50);
}

#[test]
fn test_track_player_set_target_sample_rate_preserves_duration_and_position() {
    let player = TrackPlayer::new(44100.0);
    let one_sec_44k = vec![[0.5, -0.5]; 44100];
    let info = TrackInfo {
        file_path: PathBuf::from("tone.wav"),
        title: "Tone".to_string(),
        artist: "Test".to_string(),
        duration_secs: 1.0,
        sample_rate: 44100,
        channels: 2,
        format: "WAV".to_string(),
    };
    player.load_pcm_buffer(one_sec_44k, info);
    player.seek_to_secs(0.5);
    player.set_loop_region(true, 11025, 33075);

    player.set_target_sample_rate(48000);
    assert_eq!(player.sample_rate() as u32, 48000);
    let (cur_s, total_s) = player.progress();
    assert!(
        (total_s - 1.0).abs() < 0.01,
        "Expected ~1.0s duration, got {}",
        total_s
    );
    assert!(
        (cur_s - 0.5).abs() < 0.01,
        "Expected ~0.5s position, got {}",
        cur_s
    );
    let (cur_f, total_f) = player.position_frame();
    assert_eq!(total_f, 48000);
    assert!((cur_f as isize - 24000).abs() <= 2);
    assert_eq!(player.track_info().unwrap().sample_rate, 48000);

    player.set_target_sample_rate(44100);
    assert_eq!(player.sample_rate() as u32, 44100);
    let (cur_s2, total_s2) = player.progress();
    assert!(
        (total_s2 - 1.0).abs() < 0.01,
        "Expected ~1.0s duration, got {}",
        total_s2
    );
    assert!(
        (cur_s2 - 0.5).abs() < 0.01,
        "Expected ~0.5s position, got {}",
        cur_s2
    );
}

#[test]
fn test_track_player_repeated_rate_switches_preserve_source_fidelity_playhead_and_loop() {
    let player = TrackPlayer::new(96000.0);
    let orig_sr = 96_000u32;
    let orig_samples: Vec<[f32; 2]> = (0..orig_sr as usize)
        .map(|i| {
            let t = i as f64 / orig_sr as f64;
            let s = (0.4 * (2.0 * std::f64::consts::PI * 1_000.0 * t).sin()
                + 0.4 * (2.0 * std::f64::consts::PI * 28_000.0 * t).sin())
                as f32;
            [s, s]
        })
        .collect();

    let info = TrackInfo {
        file_path: PathBuf::from("hires96.flac"),
        title: "HiRes".to_string(),
        artist: "Test".to_string(),
        duration_secs: 1.0,
        sample_rate: orig_sr,
        channels: 2,
        format: "FLAC".to_string(),
    };
    player.load_pcm_buffer(orig_samples.clone(), info);
    player.seek_to_frame(48_000);
    player.set_loop_region(true, 24_000, 72_000);

    for &rate in &[44_100u32, 48_000, 96_000, 44_100, 48_000, 96_000] {
        player.set_target_sample_rate(rate);
        let (cur_s, total_s) = player.progress();
        assert!(
            (total_s - 1.0).abs() < 1e-3,
            "Duration drifted at {} Hz: {}",
            rate,
            total_s
        );
        assert!(
            (cur_s - 0.5).abs() < 1e-3,
            "Playhead drifted at {} Hz: {}",
            rate,
            cur_s
        );
        let ls = player.loop_start_frame.load(Ordering::SeqCst) as f64 / rate as f64;
        let le = player.loop_end_frame.load(Ordering::SeqCst) as f64 / rate as f64;
        assert!(
            (ls - 0.25).abs() < 1e-3,
            "Loop start drifted at {} Hz: {}",
            rate,
            ls
        );
        assert!(
            (le - 0.75).abs() < 1e-3,
            "Loop end drifted at {} Hz: {}",
            rate,
            le
        );
    }

    let (final_buf, final_sr) = player.clone_samples().expect("samples loaded");
    assert_eq!(final_sr, 96_000);
    assert_eq!(final_buf.len(), orig_samples.len());
    assert_eq!(
        final_buf, orig_samples,
        "Returning to source rate must preserve original samples verbatim"
    );
    assert_eq!(player.position_frame().0, 48_000);
    assert_eq!(player.loop_start_frame.load(Ordering::SeqCst), 24_000);
    assert_eq!(player.loop_end_frame.load(Ordering::SeqCst), 72_000);
}

#[test]
fn test_streaming_ring_starvation_recovery_and_eof() {
    let player = TrackPlayer::new(48_000.0);
    player.set_volume(1.0);
    player
        .playback_mode
        .store(MODE_STREAMING_RING, Ordering::Release);
    player.stream_ring.clear();
    // Prefill above watermark
    let prefill = vec![[0.6f32, -0.6f32]; STREAM_PREFILL_WATERMARK + 64];
    assert_eq!(player.stream_ring.push_chunk(&prefill), prefill.len());
    TrackPlayer::set_playing_for_gen(
        &player.session_play_state,
        player.current_generation(),
        true,
    );

    let start_pos = player.position.load(Ordering::Relaxed);
    // Drain past available frames while eof == false -> triggers smooth starvation recovery
    let mut out = vec![[0.0f32; 2]; 256];
    let mut total_blocks = 0;
    while player.starvation_events() == 0 && total_blocks < 20 {
        let n = player.read_frames(&mut out);
        assert_eq!(n, 256);
        total_blocks += 1;
    }
    assert_eq!(
        player.starvation_events(),
        1,
        "Must record starvation event on mid-stream underrun"
    );
    assert!(
        player.is_playing(),
        "Starvation must not prematurely terminate playback"
    );

    // Both the partial block and subsequent silence must leave the cursor
    // exactly at the end of the decoded source frames.
    assert_eq!(player.read_frames(&mut out), out.len());
    assert_eq!(
        player.position.load(Ordering::Relaxed),
        start_pos + prefill.len()
    );

    // Refill ring above recovery watermark + mark EOF -> recovers smoothly and finishes cleanly
    let refill = vec![[0.5f32, 0.5f32]; STREAM_PREFILL_WATERMARK + 128];
    player.stream_ring.push_chunk(&refill);
    player.stream_ring.mark_eof();

    let n1 = player.read_frames(&mut out);
    assert_eq!(n1, 256);
    assert!(
        out[0][0].abs() < out[127][0].abs(),
        "Recovery must fade in smoothly"
    );

    // Drain to EOF
    let mut safety = 0;
    while player.is_playing() && safety < 32 {
        let _ = player.read_frames(&mut out);
        safety += 1;
    }
    assert!(
        player.is_finished(),
        "Must mark finished cleanly once streaming ring hits EOF"
    );
}

#[test]
fn test_cancellable_streaming_worker_and_async_wav_decode() {
    let tmp = std::env::temp_dir().join(format!(
        "orchestria_stream_worker_test_{}.wav",
        std::process::id()
    ));
    // Write a tiny valid 44.1 kHz stereo 16-bit PCM WAV (~0.25s = 11,025 frames)
    let samples: Vec<i16> = (0..11_025)
        .map(|i| {
            ((2.0 * std::f64::consts::PI * 440.0 * i as f64 / 44_100.0).sin() * 16_000.0) as i16
        })
        .collect();
    test_support::write_wav(&tmp, 44_100, &samples);

    let player = TrackPlayer::new(48_000.0);
    let gen = player.start_streaming_file(tmp.clone(), true);

    let deadline = std::time::Instant::now() + Duration::from_secs(10);
    let mut loaded = None;
    while std::time::Instant::now() < deadline {
        if let Some(res) = player.poll_async_load() {
            loaded = Some(res);
            break;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    let res = loaded.expect("streaming worker must deliver AsyncLoadResult");
    assert_eq!(res.generation, gen);
    assert!(res.result.is_ok());
    assert!(player.is_playing());
    assert!(player.streaming_buffered_frames() > 0);

    let mut block = [[0.0f32; 2]; 256];
    let got = player.read_frames(&mut block);
    assert_eq!(got, 256);
    assert!(block.iter().any(|f| f[0].abs() > 0.05));

    // Cancel decode cleanly
    let next_gen = player.cancel_decode();
    assert!(next_gen > gen);
    test_support::wait_for_workers_idle(&player);
    let _ = std::fs::remove_file(&tmp);
}

#[test]
fn b2_stale_play_state_cas_cannot_pause_restarted_session() {
    let player = TrackPlayer::new(48_000.0);
    player.load_test_samples(vec![[0.25, 0.25]; 512]);
    player.play();
    let old_gen = player.current_generation();
    player.restart();
    let new_gen = player.current_generation();
    assert!(new_gen > old_gen);
    assert!(player.is_playing());

    // Simulate a preempted audio callback attempting to mark EOF for `old_gen`.
    let stale_expected = TrackPlayer::encode_play_state(old_gen, true);
    let stale_cleared = TrackPlayer::encode_play_state(old_gen, false);
    assert!(player
        .session_play_state
        .compare_exchange(
            stale_expected,
            stale_cleared,
            Ordering::SeqCst,
            Ordering::Acquire,
        )
        .is_err());
    assert!(player.is_playing());
    assert!(!player.is_finished());
}

#[test]
fn b2_in_memory_seek_preserves_playing_and_post_eof_toggle_resumes() {
    let player = TrackPlayer::new(48_000.0);
    player.load_test_samples(vec![[0.5, -0.5]; 48_000]);
    player.play();
    assert!(player.is_playing());

    let mut buf = [[0.0f32; 2]; 256];
    player.seek_by(0.25);
    assert!(player.is_playing(), "seek_by must preserve active playback");
    assert_eq!(player.read_frames(&mut buf), 256);

    player.seek_to_secs(0.5);
    assert!(
        player.is_playing(),
        "seek_to_secs must preserve active playback"
    );
    assert_eq!(player.read_frames(&mut buf), 256);

    player.seek_to_frame(47_900);
    assert!(
        player.is_playing(),
        "seek_to_frame must preserve active playback"
    );
    let tail = player.read_frames(&mut buf);
    assert_eq!(tail, 100);
    assert!(!player.is_playing(), "natural EOF must stop playback");
    assert!(player.is_finished());

    // Seeking back and pressing toggle() once after EOF must resume immediately.
    player.seek_to_frame(0);
    assert!(
        !player.is_playing(),
        "seeking while paused/EOF must stay paused"
    );
    assert!(
        player.toggle(),
        "first toggle() after EOF must resume playback"
    );
    assert!(player.is_playing());
    assert_eq!(player.read_frames(&mut buf), 256);
}

#[test]
fn test_native_format_decode_failure_without_ffmpeg_reports_decoder_failed() {
    let dir = std::env::temp_dir().join(format!(
        "orchestria_native_decode_err_{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();

    let corrupt_flac = dir.join("corrupt.flac");
    let trunc_wav = dir.join("truncated.wav");
    let opus_file = dir.join("external.opus");
    std::fs::write(&corrupt_flac, b"NOT_A_REAL_FLAC_HEADER_BYTES").unwrap();
    std::fs::write(&trunc_wav, b"RIFF\x10\x00\x00\x00WAVEfmt ").unwrap();
    std::fs::write(&opus_file, b"OggS\x00\x02fake_opus_payload").unwrap();

    let player = TrackPlayer::new(48_000.0);
    *player.ffmpeg_bin_override.lock().unwrap() = Some(std::ffi::OsString::from(
        "orchestria-nonexistent-ffmpeg-bin",
    ));

    let wait_err = |path: PathBuf| -> Option<PlaybackErrorKind> {
        let gen = player.start_streaming_file(path, true);
        let deadline = std::time::Instant::now() + Duration::from_secs(10);
        while std::time::Instant::now() < deadline {
            if let Some(res) = player.poll_async_load() {
                if res.generation == gen {
                    return res.error_kind;
                }
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        panic!("timed out waiting for decode result for gen {gen}");
    };

    assert_eq!(
        wait_err(corrupt_flac),
        Some(PlaybackErrorKind::DecoderFailed),
        "corrupt native FLAC must report DecoderFailed even when ffmpeg is missing"
    );
    assert_eq!(
        wait_err(trunc_wav),
        Some(PlaybackErrorKind::DecoderFailed),
        "truncated native WAV must report DecoderFailed even when ffmpeg is missing"
    );
    assert_eq!(
        wait_err(opus_file),
        Some(PlaybackErrorKind::MissingDecoder),
        "external-decoder format (.opus) must still report MissingDecoder when ffmpeg is missing"
    );

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn test_cancel_decode_streaming_reopens_cleanly_on_play() {
    let tmp = std::env::temp_dir().join(format!(
        "orchestria_cancel_reopen_test_{}.wav",
        std::process::id()
    ));
    let samples: Vec<i16> = (0..24_000)
        .map(|i| {
            ((2.0 * std::f64::consts::PI * 440.0 * i as f64 / 48_000.0).sin() * 14_000.0) as i16
        })
        .collect();
    test_support::write_wav(&tmp, 48_000, &samples);

    let player = TrackPlayer::new(48_000.0);
    player.set_volume(1.0);
    let gen1 = player.start_streaming_file(tmp.clone(), true);
    let deadline = std::time::Instant::now() + Duration::from_secs(10);
    loop {
        if let Some(res) = player.poll_async_load() {
            if res.generation == gen1 {
                assert!(res.result.is_ok());
                break;
            }
        }
        assert!(
            std::time::Instant::now() < deadline,
            "timed out waiting for gen1"
        );
        std::thread::sleep(Duration::from_millis(5));
    }

    let _ = player.cancel_decode();
    assert!(!player.is_playing());

    // Resuming after cancel_decode() must reopen the streaming decoder cleanly.
    player.play();
    let gen2 = player.current_generation();
    assert!(gen2 > gen1, "play() after cancel_decode must reopen stream");
    let deadline2 = std::time::Instant::now() + Duration::from_secs(10);
    loop {
        if let Some(res) = player.poll_async_load() {
            if res.generation == gen2 {
                assert!(res.result.is_ok());
                break;
            }
        }
        assert!(
            std::time::Instant::now() < deadline2,
            "timed out waiting for gen2"
        );
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(player.is_playing());
    let mut block = [[0.0f32; 2]; 256];
    assert_eq!(player.read_frames(&mut block), 256);
    assert!(block.iter().any(|f| f[0].abs() > 0.05));

    let _ = player.cancel_decode();
    test_support::wait_for_workers_idle(&player);
    let _ = std::fs::remove_file(&tmp);
}

#[test]
fn test_streaming_duration_hint_and_progress_never_underreport_total() {
    let tmp = std::env::temp_dir().join(format!(
        "orchestria_dur_hint_test_{}.wav",
        std::process::id()
    ));
    // 0.5s WAV fixture to verify streaming progress clamping when position exceeds total_frames_hint.
    let samples: Vec<i16> = (0..24_000)
        .map(|i| {
            ((2.0 * std::f64::consts::PI * 440.0 * i as f64 / 48_000.0).sin() * 12_000.0) as i16
        })
        .collect();
    test_support::write_wav(&tmp, 48_000, &samples);

    let player = TrackPlayer::new(48_000.0);
    // Gate decode worker so we can verify immediate duration hint pre-seeding before prefill.
    let (entered_tx, entered_rx) = std::sync::mpsc::sync_channel(1);
    let (resume_tx, resume_rx) = std::sync::mpsc::channel();
    *player.async_gate.lock().unwrap() = Some(test_support::DecodeGate {
        entered: entered_tx,
        resume: resume_rx,
    });
    let gen = player.start_streaming_session_with_duration_hint(
        tmp.clone(),
        0.0,
        false,
        PlaybackOwner::StreamingHub,
        7,
        1,
        Some(215.0),
    );
    let _ = entered_rx
        .recv_timeout(Duration::from_secs(5))
        .expect("decode worker must enter gate");
    let (_, pre_total) = player.progress();
    assert!(
        (pre_total - 215.0).abs() < 0.2,
        "duration hint must be visible immediately while loading (got {})",
        pre_total
    );

    // Simulate a streaming clock advancing past a tiny total_frames_hint: total must never be < cur.
    player.stream_ring.set_total_frames_hint(48_000 * 4);
    player.position.store(48_000 * 12, Ordering::SeqCst);
    let (cur, total) = player.progress();
    assert!(
        total >= cur && cur >= 11.9,
        "streaming progress must never report total < cur (got cur={}, total={})",
        cur,
        total
    );
    let (cur_f, total_f) = player.position_frame();
    assert_eq!(cur_f, 48_000 * 12);
    assert_eq!(total_f, 48_000 * 12);

    let _ = resume_tx.send(());
    let deadline = std::time::Instant::now() + Duration::from_secs(10);
    loop {
        if let Some(res) = player.poll_async_load() {
            if res.generation == gen {
                assert!(res.result.is_ok());
                break;
            }
        }
        assert!(std::time::Instant::now() < deadline);
        std::thread::sleep(Duration::from_millis(5));
    }

    let _ = player.cancel_decode();
    test_support::wait_for_workers_idle(&player);
    let _ = std::fs::remove_file(&tmp);
}

#[test]
fn test_streaming_webm_opus_reports_full_duration_immediately_and_survives_seek() {
    let has_ffmpeg = std::process::Command::new("ffmpeg")
        .arg("-version")
        .output()
        .map(|o| o.status.success())
        .unwrap_or(false);
    if !has_ffmpeg {
        return;
    }

    let tmp = std::env::temp_dir().join(format!(
        "orchestria_stream_webm_dur_test_{}.webm",
        std::process::id()
    ));
    let st = std::process::Command::new("ffmpeg")
        .args([
            "-y",
            "-v",
            "error",
            "-f",
            "lavfi",
            "-i",
            "sine=frequency=440:sample_rate=48000:duration=200",
            "-ac",
            "2",
            "-c:a",
            "libopus",
            "-b:a",
            "32k",
        ])
        .arg(&tmp)
        .status()
        .expect("ffmpeg create webm");
    if !st.success() {
        return;
    }

    let player = TrackPlayer::new(48_000.0);
    let gen = player.start_streaming_session_with_duration_hint(
        tmp.clone(),
        0.0,
        true,
        PlaybackOwner::StreamingHub,
        1,
        1,
        None,
    );
    let deadline = std::time::Instant::now() + Duration::from_secs(10);
    let info = loop {
        if let Some(res) = player.poll_async_load() {
            if res.generation == gen {
                break res.result.expect("webm stream must load");
            }
        }
        assert!(std::time::Instant::now() < deadline);
        std::thread::sleep(Duration::from_millis(5));
    };

    assert!(
        (info.duration_secs - 200.0).abs() <= 2.0,
        "WebM/Opus TrackInfo duration must be ~200s immediately on ready (got {}s)",
        info.duration_secs
    );
    let (_, total_before_seek) = player.progress();
    assert!(
        (total_before_seek - 200.0).abs() <= 2.0,
        "WebM/Opus player.progress() total must be ~200s (got {}s)",
        total_before_seek
    );

    // Seeking mid-track must preserve the full ~200s total duration and position near 90s.
    player.seek_to_secs(90.0);
    let seek_gen = player.current_generation();
    let deadline2 = std::time::Instant::now() + Duration::from_secs(10);
    loop {
        if let Some(res) = player.poll_async_load() {
            if res.generation == seek_gen {
                assert!(res.result.is_ok());
                break;
            }
        }
        assert!(std::time::Instant::now() < deadline2);
        std::thread::sleep(Duration::from_millis(5));
    }
    let (cur_after_seek, total_after_seek) = player.progress();
    assert!(
        (cur_after_seek - 90.0).abs() <= 1.0,
        "seek position must be ~90s (got {}s)",
        cur_after_seek
    );
    assert!(
        (total_after_seek - 200.0).abs() <= 2.0,
        "total duration after seek must remain ~200s (got {}s)",
        total_after_seek
    );

    let _ = player.cancel_decode();
    test_support::wait_for_workers_idle(&player);
    let _ = std::fs::remove_file(&tmp);
}
