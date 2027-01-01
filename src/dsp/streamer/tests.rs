use super::types::{now_epoch_ms, score_output_device_name};
use super::*;
use crate::dsp::{PipelineParams, ServoReader, TrackPlayer};

static LIVE_AUDIO_TEST_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

fn lock_audio_hw() -> std::sync::MutexGuard<'static, ()> {
    LIVE_AUDIO_TEST_LOCK
        .lock()
        .unwrap_or_else(|e| e.into_inner())
}

#[test]
#[cfg(target_os = "macos")]
fn test_input_capture_toggle_and_mic_control() {
    let _audio_guard = lock_audio_hw();
    let pipe = AudioPipeline::new(48000.0);
    let mut streamer = AudioStreamer::new(pipe);

    streamer.set_input_capture(false);
    assert!(!streamer.is_input_capture_enabled());
    assert_eq!(streamer.saved_physical_output_id, None);

    let (enabled, msg) = streamer.toggle_input_capture();
    assert!(enabled);
    assert!(streamer.is_input_capture_enabled());
    assert!(msg.contains("[ON]"));
    assert_eq!(
        streamer.saved_physical_output_id, None,
        "Toggle ON when stopped must not alter saved_physical_output_id"
    );

    let (enabled_off, msg_off) = streamer.toggle_input_capture();
    assert!(!enabled_off);
    assert!(!streamer.is_input_capture_enabled());
    assert!(msg_off.contains("[OFF]"));
    assert_eq!(
        streamer.saved_physical_output_id, None,
        "Toggle OFF when stopped must not alter saved_physical_output_id"
    );

    let (st, _) = streamer.set_input_capture(true);
    assert!(st);
    assert_eq!(streamer.saved_physical_output_id, None);
    let (st2, _) = streamer.set_input_capture(false);
    assert!(!st2);
    assert_eq!(streamer.saved_physical_output_id, None);
}

#[test]
fn test_device_discovery() {
    let _audio_guard = lock_audio_hw();
    let pipe = AudioPipeline::new(48000.0);
    let mut streamer = AudioStreamer::new(pipe);

    let inputs = AudioStreamer::available_input_names();
    let outputs = AudioStreamer::available_output_names();
    println!("Available Inputs: {:?}", inputs);
    println!("Available Outputs: {:?}", outputs);

    let in_name = streamer.active_input_name();
    let out_name = streamer.active_output_name();
    println!("Active Input: {}", in_name);
    println!("Active Output: {}", out_name);

    assert!(
        !out_name.to_lowercase().contains("blackhole"),
        "Output must not be BlackHole loopback"
    );
    assert!(
        !out_name.to_lowercase().contains("orchestria"),
        "Output must not be Orchestria Stream virtual"
    );

    for inp in &inputs {
        assert!(
            !inp.to_lowercase().contains("mic"),
            "Inputs must never contain microphones: {}",
            inp
        );
    }

    let cycled = streamer.cycle_output_device();
    println!("Cycled Output: {}", cycled);
}

#[test]
fn test_output_scoring_prioritizes_dacs_and_allows_airpods_and_display() {
    let _audio_guard = lock_audio_hw();
    assert!(
        score_output_device_name("iBasso DC03 Pro")
            < score_output_device_name("External Headphones")
    );
    assert!(
        score_output_device_name("External Headphones") < score_output_device_name("AirPods Pro")
    );
    assert!(
        score_output_device_name("AirPods Pro") < score_output_device_name("MacBook Pro Speakers")
    );
    assert!(
        score_output_device_name("MacBook Pro Speakers") < score_output_device_name("LG ULTRAGEAR")
    );
    #[cfg(target_os = "linux")]
    {
        assert!(score_output_device_name("pipewire") < score_output_device_name("default"));
        assert!(
            score_output_device_name("default")
                < score_output_device_name("sysdefault:CARD=AppleJ413")
        );
        assert!(
            score_output_device_name("pipewire")
                < score_output_device_name("sysdefault:CARD=iBassoDC03Pro")
        );
        assert!(
            score_output_device_name("default")
                < score_output_device_name("front:CARD=iBassoDC03Pro,DEV=0")
        );
        let outputs = AudioStreamer::available_output_names();
        assert!(
            !outputs.iter().any(|o| o.eq_ignore_ascii_case("null")),
            "ALSA 'null' black-hole PCM must never appear in output devices: {:?}",
            outputs
        );
    }
}

#[test]
fn test_transducer_priority_and_dynamic_resolution() {
    let _audio_guard = lock_audio_hw();
    let pipe = AudioPipeline::new(48000.0);
    let _streamer = AudioStreamer::new(pipe);

    let outputs = AudioStreamer::available_output_names();
    if !outputs.is_empty() {
        let first = &outputs[0].to_lowercase();
        let has_dac = outputs.iter().any(|o| {
            let n = o.to_lowercase();
            n.contains("ibasso") || n.contains("dac") || n.contains("fiio")
        });
        if has_dac {
            assert!(
                first.contains("ibasso") || first.contains("dac") || first.contains("fiio"),
                "Top priority must be external DAC: {}",
                first
            );
        }
    }
}

#[test]
#[cfg(unix)]
fn test_pure_rust_ipc_stream_and_telemetry() {
    let _audio_guard = lock_audio_hw();
    use super::super::transport::IpcAudioClient;

    let pipe = AudioPipeline::new(48000.0);
    let mut streamer = AudioStreamer::new(pipe);

    if streamer.start().is_ok() {
        let socket_path = std::path::Path::new(super::super::transport::ORCHESTRIA_SOCKET_PATH);
        let mut bound = false;
        for _ in 0..200 {
            if socket_path.exists() {
                bound = true;
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        assert!(
            bound,
            "Unix domain socket must be created after streamer.start()"
        );

        let (writer, _reader) = crate::dsp::servo::create_servo_ring_buffer(4096, 256);
        let competing = super::super::transport::IpcAudioServer::new(writer);
        assert!(competing.start().is_err());
        assert!(
            competing.start().is_err(),
            "failed starts must be retryable"
        );
        drop(competing);
        assert!(std::os::unix::net::UnixStream::connect(socket_path).is_ok());

        let mut client_opt = None;
        for _ in 0..100 {
            if let Ok(c) = IpcAudioClient::connect() {
                client_opt = Some(c);
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }

        if let Some(mut client) = client_opt {
            let test_frames = vec![[0.1f32, 0.1f32]; 512];
            assert!(client.send_frames(&test_frames).is_ok());

            let mut telem_ok = false;
            for _ in 0..300 {
                let (telem, _) = streamer.telemetry();
                if telem.total_frames >= 512 || telem.total_packets >= 1 {
                    telem_ok = true;
                    break;
                }
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
            assert!(
                telem_ok,
                "Telemetry must reflect received frames within timeout"
            );

            let (_, pll) = streamer.telemetry();
            assert!(pll.is_some());
        }

        streamer.stop();
        assert!(!streamer.is_running.load(Ordering::SeqCst));
    }
}

#[test]
fn test_streamer_pause_and_heal_routing() {
    let _audio_guard = lock_audio_hw();
    let pipe = AudioPipeline::new(48000.0);
    let mut streamer = AudioStreamer::new(pipe);

    assert!(!streamer.is_paused());
    let paused = streamer.toggle_pause();
    assert!(paused);
    assert!(streamer.is_paused());

    let resumed = streamer.toggle_pause();
    assert!(!resumed);
    assert!(!streamer.is_paused());

    streamer.toggle_pause();
    assert!(streamer.is_paused());
    streamer.heal_routing();
    assert!(streamer.is_paused());
}

#[test]
fn test_poll_health_rebuild_and_stall_detection() {
    let _audio_guard = lock_audio_hw();
    let pipe = AudioPipeline::new(48000.0);
    let mut streamer = AudioStreamer::new(pipe);

    assert!(!streamer.poll_health());

    streamer.is_running.store(true, Ordering::SeqCst);
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_millis() as u64;
    streamer.last_callback_epoch_ms.store(now, Ordering::SeqCst);
    assert!(!streamer.poll_health());

    streamer.needs_rebuild.store(true, Ordering::SeqCst);
    let healed = streamer.poll_health();
    assert!(healed);
    assert!(!streamer.needs_rebuild.load(Ordering::SeqCst));

    // Reset recovery state so the legacy wall-clock stall path is exercised deterministically
    // even on headless CI runners where `restart()` above enters `Recovering` with no audio hardware.
    streamer.stop();
    streamer.is_running.store(true, Ordering::SeqCst);
    // Simulate a stalled stream with no callbacks for 5s on the active generation.
    streamer.active_liveness = None;
    streamer
        .last_callback_epoch_ms
        .store(now.saturating_sub(5000), Ordering::SeqCst);
    streamer.last_retry_ms = 0;
    let healed_stall = streamer.poll_health();
    assert!(healed_stall);
    streamer.stop();
}

#[test]
fn test_is_external_usb_dac_name_excludes_pro_speakers_and_airpods() {
    assert!(!is_external_usb_dac_name("AirPods Pro"));
    assert!(!is_external_usb_dac_name("MacBook Pro Speakers"));
    assert!(!is_external_usb_dac_name("Built-in Output"));
    assert!(!is_external_usb_dac_name("Studio Display Speakers"));
    assert!(!is_external_usb_dac_name(""));
    assert!(is_external_usb_dac_name("iBasso DC04 Pro"));
    assert!(is_external_usb_dac_name("Schiit Modi DAC"));
    assert!(is_external_usb_dac_name("FiiO K7"));
    assert!(is_external_usb_dac_name("USB Audio Device"));
}

#[test]
fn test_poll_health_detects_never_started_stall() {
    let _audio_guard = lock_audio_hw();
    let pipe = AudioPipeline::new(48000.0);
    let mut streamer = AudioStreamer::new(pipe);
    streamer.is_running.store(true, Ordering::SeqCst);
    streamer.want_running.store(true, Ordering::SeqCst);
    streamer.last_callback_epoch_ms.store(0, Ordering::SeqCst);
    // Without started_at_epoch_ms set (legacy unit test setup), do not trip immediately.
    streamer.started_at_epoch_ms = 0;
    assert!(!streamer.poll_health());

    // When started > 1500ms ago with zero callbacks, recovery must fire.
    let now = now_epoch_ms();
    streamer.started_at_epoch_ms = now.saturating_sub(2500);
    streamer.last_retry_ms = now.saturating_sub(1000);
    assert!(streamer.poll_health());
    streamer.stop();
}

#[test]
fn test_unpause_does_not_trigger_false_never_started_stall() {
    let _audio_guard = lock_audio_hw();
    let pipe = AudioPipeline::new(48000.0);
    let mut streamer = AudioStreamer::new(pipe);
    let now = now_epoch_ms();
    streamer.is_running.store(true, Ordering::SeqCst);
    streamer.want_running.store(true, Ordering::SeqCst);
    streamer.started_at_epoch_ms = now.saturating_sub(5000);
    streamer.last_callback_epoch_ms.store(now, Ordering::SeqCst);

    assert!(streamer.toggle_pause());
    assert!(!streamer.toggle_pause());
    assert!(!streamer.poll_health());
}

#[test]
fn test_large_buffer_chunk_loop_no_silent_tail() {
    let mut pipe = AudioPipeline::new(48000.0);
    let (mut writer, mut reader) = create_servo_ring_buffer(16_384, 512);
    let input: Vec<[f32; 2]> = (0..6000)
        .map(|i| {
            let s = 0.4 * (2.0 * std::f32::consts::PI * 440.0 * i as f32 / 48000.0).sin();
            [s, s]
        })
        .collect();
    writer.write(&input);

    let total_frames = 4096usize;
    let mut data = vec![0.0f32; total_frames * 2];
    let mut scratch = vec![[0.0f32; 2]; 2048];
    let mut offset = 0usize;
    while offset < total_frames {
        let chunk = (total_frames - offset).min(2048);
        let slice = &mut scratch[..chunk];
        reader.read(slice);
        pipe.process(slice);
        for i in 0..chunk {
            data[(offset + i) * 2] = slice[i][0];
            data[(offset + i) * 2 + 1] = slice[i][1];
        }
        offset += chunk;
    }

    let tail_peak = data[2048 * 2..]
        .iter()
        .fold(0.0f32, |acc, &x| acc.max(x.abs()));
    assert!(
        tail_peak > 0.1,
        "Expected non-silent tail past 2048 frames, got peak {}",
        tail_peak
    );
}

#[test]
fn test_lock_free_param_ring_zero_glitch_stress() {
    let (mut writer, mut reader) = create_servo_ring_buffer(16_384, 512);
    let ctrl = reader.control();
    let (mut tx, mut rx) = rtrb::RingBuffer::<PipelineParams>::new(32);
    let mut live_pipe = AudioPipeline::new(48000.0);

    let input: Vec<[f32; 2]> = (0..12_000)
        .map(|i| {
            let s = 0.35 * (2.0 * std::f32::consts::PI * 440.0 * i as f32 / 48000.0).sin();
            [s, s]
        })
        .collect();
    writer.write(&input);

    let producer = std::thread::spawn(move || {
        let mut shadow = AudioPipeline::new(48000.0);
        let flavors = [
            crate::dsp::enhancer::DacHardwareFlavor::StockOemPlus,
            crate::dsp::enhancer::DacHardwareFlavor::IfiZenDac,
            crate::dsp::enhancer::DacHardwareFlavor::IbassoDcPro,
            crate::dsp::enhancer::DacHardwareFlavor::ChordMojo2,
            crate::dsp::enhancer::DacHardwareFlavor::SchiitMultibit,
        ];
        for i in 0..200usize {
            shadow.set_dac_flavor(flavors[i % flavors.len()]);
            shadow.bypass = i % 17 == 0;
            shadow.preamp_db = if i % 2 == 0 { -1.0 } else { 0.0 };
            let eq = vec![crate::dsp::biquad::BiquadFilter::new(
                crate::dsp::biquad::BiquadFilterType::Peaking,
                1000.0,
                ((i % 5) as f32) - 2.0,
                1.0,
                48000.0,
            )];
            shadow.crossfader.update_filters(&eq, 48000.0);
            let _ = tx.push(shadow.snapshot_params());
            // Toggle target between 512 and 640 so the concurrent producer exercises atomic
            // cushion updates without triggering backlog trim below 32 * 256 frames.
            ctrl.set_target_frames(if i % 3 == 0 { 512 } else { 640 });
        }
    });

    let mut block = vec![[0.0f32; 2]; 256];
    let mut total_read = 0usize;
    for _ in 0..24 {
        // Keep producer fed slightly ahead of consumer just like a live capture thread.
        let extra = [[0.25f32, 0.25f32]; 256];
        writer.write(&extra);
        let mut latest = None;
        while let Ok(p) = rx.pop() {
            latest = Some(p);
        }
        if let Some(p) = latest {
            live_pipe.apply_params(&p);
        }
        let n = reader.read(&mut block);
        assert_eq!(n, 256);
        total_read += n;
        live_pipe.process(&mut block);
        for frame in &block {
            assert!(frame[0].is_finite() && frame[1].is_finite());
        }
    }
    assert_eq!(total_read, 24 * 256);
    let _ = producer.join();
}

#[test]
#[cfg(target_os = "macos")]
fn test_macos_orchestria_loopback_discovery() {
    let _audio_guard = lock_audio_hw();
    let orchestria_id = get_macos_device_id_by_keyword("orchestria");
    println!("Discovered Orchestria Audio Device ID: {:?}", orchestria_id);
    if orchestria_id.is_none() {
        println!(
            "Skipping on headless CI: Orchestria Audio driver not installed in runner environment"
        );
        return;
    }

    let default_id = get_macos_default_output_id();
    assert!(
        default_id.is_some(),
        "Default output device must be queryable"
    );

    if let (Some(target_id), Some(orig_id)) = (orchestria_id, default_id) {
        let alt_id = if orig_id != target_id {
            orig_id
        } else {
            crate::driver::first_physical_output_device_id().unwrap_or(orig_id)
        };

        let _ = set_macos_system_output_to_device_id(target_id);
        let switched = get_macos_default_output_id();
        let _ = set_macos_system_output_to_device_id(alt_id);
        let restored = get_macos_default_output_id();
        let _ = set_macos_system_output_to_device_id(orig_id);
        assert_eq!(
            switched,
            Some(target_id),
            "macOS default output must switch to Orchestria Audio"
        );
        assert_eq!(
            restored,
            Some(alt_id),
            "macOS default output must switch to alt device"
        );
    }
}

#[test]
#[cfg(target_os = "macos")]
fn test_streamer_live_device_resolution() {
    let _audio_guard = lock_audio_hw();
    let pipe = AudioPipeline::new(48000.0);
    let streamer = AudioStreamer::new(pipe);

    let (in_dev, out_dev) = streamer.find_devices();
    let out_name = out_dev.as_ref().and_then(|d| d.name().ok());
    println!(
        "Resolved in_dev: {:?}, out_dev: {:?}",
        in_dev.as_ref().and_then(|d| d.name().ok()),
        out_name
    );
    if out_dev.is_none() {
        println!("Skipping on headless CI: audio hardware devices unavailable");
        return;
    }
    assert!(out_dev.is_some(), "Must resolve output playback device");
}

#[test]
#[cfg(target_os = "macos")]
fn test_streamer_full_start_and_stop() {
    let _audio_guard = lock_audio_hw();
    let pipe = AudioPipeline::new(48000.0);
    let mut streamer = AudioStreamer::new(pipe);
    let original_output = get_macos_default_output_id();

    let start_res = streamer.start();
    println!("streamer.start() result: {:?}", start_res);
    if start_res.is_err() || streamer.output_stream.is_none() {
        println!("Skipping on headless CI: audio hardware output unavailable");
        return;
    }

    assert!(streamer.is_running.load(Ordering::SeqCst));
    assert!(streamer.output_stream.is_some());
    // Startup default has capture OFF so start() must NOT open an input stream or light the orange dot.
    assert!(!streamer.is_input_capture_enabled());
    assert!(streamer.input_stream.is_none());

    let has_capture_driver = crate::driver::get_device_id_by_name("Orchestria Audio").is_some()
        || crate::driver::get_device_id_by_name("BlackHole").is_some();
    let (enabled, _) = streamer.set_input_capture(true);
    assert_eq!(
        enabled, has_capture_driver,
        "Capture enables iff a virtual driver is installed"
    );
    if enabled && crate::driver::installed_driver_version().unwrap_or(0) >= 2 {
        assert_eq!(
            streamer.active_capture_backend(),
            CaptureBackendKind::MacOsShmV2
        );
        assert!(
            streamer.input_stream.is_none(),
            "Zero-Dot SHM v2 must NOT open CoreAudio input stream"
        );
    }

    let (disabled, _) = streamer.set_input_capture(false);
    assert!(!disabled);
    assert_eq!(streamer.engine_type, AudioEngineType::DirectHardware);
    assert!(streamer.input_stream.is_none());
    assert!(streamer.shm_capture.is_none());
    assert_eq!(streamer.active_capture_backend(), CaptureBackendKind::None);

    // Verify [E] cycle_engine_mode() switches back and forth bidirectionally
    let (eng_on, _) = streamer.cycle_engine_mode();
    if has_capture_driver {
        assert_eq!(eng_on, AudioEngineType::PureRustIpc);
        assert!(streamer.is_input_capture_enabled());
    }
    let (eng_off, _) = streamer.cycle_engine_mode();
    assert_eq!(eng_off, AudioEngineType::DirectHardware);
    assert!(!streamer.is_input_capture_enabled());

    streamer.terminate();
    if let Some(id) = original_output {
        let _ = set_macos_system_output_to_device_id(id);
    }
}

#[test]
fn test_sync_mode_specs_match_labels_and_resamplers() {
    assert_eq!(SyncMode::Extreme.target_frames(), 256);
    assert_eq!(SyncMode::Ultra.target_frames(), 512);
    assert_eq!(SyncMode::Balanced.target_frames(), 1024);
    assert_eq!(SyncMode::Stable.target_frames(), 2048);

    // Hardware buffer negotiation is OS-managed (`BufferSize::Default`) across all modes.
    assert_eq!(SyncMode::Extreme.hardware_buffer_frames(), None);
    assert_eq!(SyncMode::Ultra.hardware_buffer_frames(), None);
    assert_eq!(SyncMode::Balanced.hardware_buffer_frames(), None);
    assert_eq!(SyncMode::Stable.hardware_buffer_frames(), None);

    assert_eq!(
        SyncMode::Extreme.recommended_resampler(),
        crate::dsp::servo::ResamplingMode::FastHermite
    );
    assert_eq!(
        SyncMode::Ultra.recommended_resampler(),
        crate::dsp::servo::ResamplingMode::AudiophileSinc
    );
}

#[test]
fn test_hotplug_rescan_and_disconnected_device_fallback() {
    let _audio_guard = lock_audio_hw();
    let pipe = AudioPipeline::new(48000.0);
    let mut streamer = AudioStreamer::new(pipe);

    // If `selected_output_name` points to an unplugged USB DAC, `active_output_name()` and
    // `rescan_output_devices()` must cleanly fall back when real physical devices exist.
    streamer.selected_output_name = Some("Disconnected Imaginary USB DAC".to_string());
    streamer.user_pinned_output = true;
    let live_outputs = AudioStreamer::available_output_names();
    let (resolved, _) = streamer.rescan_output_devices(false);
    if !live_outputs.is_empty() {
        assert_ne!(resolved, "Disconnected Imaginary USB DAC");
        assert_eq!(streamer.active_output_name(), live_outputs[0]);
    }
    streamer.terminate();
}

#[test]
#[cfg(target_os = "macos")]
fn test_hardware_volume_synchronization_parity() {
    let _audio_guard = lock_audio_hw();
    let pipe = AudioPipeline::new(48000.0);
    let mut streamer = AudioStreamer::new(pipe);
    let phys_id = streamer.physical_output_device_id();
    println!("physical_output_device_id: {:?}", phys_id);
    if phys_id.is_none() {
        println!("Skipping on headless CI: no physical audio output device found");
        return;
    }

    let ran = streamer.poll_health();
    let vol_bits = streamer.system_volume_bits.load(Ordering::Relaxed);
    let vol = f32::from_bits(vol_bits);
    println!("poll_health ran: {}, synced volume: {}", ran, vol);
    assert!(
        vol >= 0.0 && vol <= 1.0,
        "Volume must be in valid scalar range [0.0, 1.0]"
    );
}

#[test]
fn test_sync_mode_monotonic_buffers_and_persistence() {
    let modes = [
        SyncMode::Extreme,
        SyncMode::Ultra,
        SyncMode::Balanced,
        SyncMode::Stable,
    ];
    for pair in modes.windows(2) {
        let fast = pair[0];
        let slow = pair[1];
        assert!(fast.target_frames() < slow.target_frames());
        assert_eq!(fast.next_smoother(), Some(slow));
    }
    assert_eq!(SyncMode::Stable.next_smoother(), None);

    // Persistence round-trip (isolated temp dir in #[cfg(test)])
    for mode in modes {
        crate::dsp::volume_storage::save_sync_mode_setting(mode);
        assert_eq!(crate::dsp::volume_storage::load_sync_mode_setting(), mode);
    }
}

#[test]
fn test_underrun_sliding_window_decays_and_resets() {
    let pipe = AudioPipeline::new(48000.0);
    let mut streamer = AudioStreamer::new(pipe);
    assert_eq!(streamer.recent_underruns_10s(), 0);

    // Record 4 underruns at t = 1000ms
    streamer.record_underrun_window(1_000, 4);
    assert_eq!(streamer.recent_underruns_10s(), 4);

    // At t = 5000ms still within 10s window
    streamer.record_underrun_window(5_000, 1);
    assert_eq!(streamer.recent_underruns_10s(), 5);

    // At t = 13_000ms the first bucket aged out (>10s)
    streamer.record_underrun_window(13_000, 0);
    assert_eq!(streamer.recent_underruns_10s(), 1);

    // Explicit reset clears immediately
    streamer.reset_underrun_window();
    assert_eq!(streamer.recent_underruns_10s(), 0);
}

#[test]
fn test_underrun_window_fast_clears_after_two_clean_windows() {
    let pipe = AudioPipeline::new(48000.0);
    let mut streamer = AudioStreamer::new(pipe);

    streamer.record_underrun_window(2_000, 4);
    assert_eq!(streamer.recent_underruns_10s(), 4);

    // First clean 2s window keeps recent count visible briefly
    streamer.record_underrun_window(4_000, 0);
    assert_eq!(streamer.recent_underruns_10s(), 4);

    // Second consecutive clean 2s window (4s smooth playback) clears stale hiccup warning
    streamer.record_underrun_window(6_000, 0);
    assert_eq!(streamer.recent_underruns_10s(), 0);
}

#[test]
fn a1_latency_uses_input_rate_for_both_cushion_targets() {
    let _audio_guard = lock_audio_hw();
    let mut streamer = AudioStreamer::new(AudioPipeline::new(48_000.0));
    let (_, mut reader) = create_servo_ring_buffer(4096, 256);
    reader.set_nominal_ratio(2.0);
    assert_eq!(reader.read(&mut [[0.0; 2]; 256]), 0);
    streamer.servo_control = Some(reader.control());
    let diag = streamer.diagnostic_snapshot();
    assert_eq!(diag.servo_target_frames, 533);
    assert!((diag.latency.ring_buffer_requested_ms - 256.0 / 96.0).abs() < 0.001);
    assert!((diag.latency.ring_buffer_target_ms - 533.0 / 96.0).abs() < 0.001);
    assert!((diag.latency.hw_buffer_target_ms - 512.0 / 48.0).abs() < 0.001);
    assert!((diag.latency.total_buffer_target_ms - (512.0 / 48.0 + 533.0 / 96.0)).abs() < 0.001);
}

#[test]
fn test_force_resync_sets_grace_window_and_clears_hiccups() {
    let pipe = AudioPipeline::new(48000.0);
    let mut streamer = AudioStreamer::new(pipe);
    let (_writer, reader) = create_servo_ring_buffer(4096, 1024);
    let ctrl = reader.control();
    streamer.servo_control = Some(ctrl.clone());
    streamer.is_running.store(true, Ordering::SeqCst);

    streamer.record_underrun_window(now_epoch_ms(), 5);
    assert_eq!(streamer.recent_underruns_10s(), 5);

    streamer.force_resync();
    assert_eq!(streamer.recent_underruns_10s(), 0);
    assert!(
        ctrl.is_in_grace_window(monotonic_ms()),
        "force_resync must activate a grace window so re-sync never triggers immediate hiccups"
    );
    assert_eq!(streamer.health_state(), AudioHealthState::Smooth);
}

#[test]
fn test_grace_window_suppresses_transition_underruns_in_poll_health() {
    let _audio_guard = lock_audio_hw();
    let pipe = AudioPipeline::new(48000.0);
    let mut streamer = AudioStreamer::new(pipe);
    let (mut writer, mut reader) = create_servo_ring_buffer(4096, 256);
    let ctrl = reader.control();
    streamer.servo_control = Some(ctrl.clone());
    streamer.is_running.store(true, Ordering::SeqCst);
    let now_wall = now_epoch_ms();
    let now_mono = monotonic_ms();
    streamer.last_callback_epoch_ms.store(now_wall, Ordering::SeqCst);

    // Activate grace window and induce 4 audible underruns during transition
    ctrl.start_grace_window(now_mono, 5_000);
    let sine: Vec<[f32; 2]> = (0..300)
        .map(|i| {
            let s = 0.5 * (2.0 * std::f32::consts::PI * 440.0 * (i as f32 / 48000.0)).sin();
            [s, s]
        })
        .collect();
    let mut out = vec![[0.0f32; 2]; 512];
    for _ in 0..4 {
        writer.write(&sine);
        assert_eq!(reader.read(&mut out[..128]), 128);
        reader.read(&mut out);
    }
    assert!(ctrl.underrun_count() >= 4);

    // Simulate a 2-second poll tick while still inside grace window -> must NOT record hiccups
    streamer.last_underrun_sample = (now_mono.saturating_sub(2_500), 0);
    streamer.poll_health();
    assert_eq!(
        streamer.recent_underruns_10s(),
        0,
        "Underruns inside the transition grace window must not trigger the UI hiccup banner"
    );
}

#[test]
fn test_sync_mode_restart_policy_is_glitch_free_on_all_platforms() {
    let modes = [
        SyncMode::Extreme,
        SyncMode::Ultra,
        SyncMode::Balanced,
        SyncMode::Stable,
    ];
    for prev in modes {
        for next in modes {
            assert!(
                !platform::requires_restart_on_sync_mode_change(prev, next),
                "Buffering change {:?} -> {:?} must NEVER require a hardware stream restart",
                prev,
                next
            );
        }
    }
}

#[test]
fn audio_buffering_all_12_legacy_transitions_and_1000_rapid_edits_zero_restarts() {
    let pipe = AudioPipeline::new(48_000.0);
    let mut streamer = AudioStreamer::new(pipe);
    let (_writer, reader) = create_servo_ring_buffer(32_768, 1024);
    streamer.install_test_servo(reader.control());
    streamer.is_running.store(true, Ordering::SeqCst);
    let initial_gen = streamer.route_generation();

    let modes = [
        SyncMode::Extreme,
        SyncMode::Ultra,
        SyncMode::Balanced,
        SyncMode::Stable,
    ];
    // Exercise Extra Smooth -> Balanced first, then all 12 directed pairs.
    streamer.set_sync_mode(SyncMode::Stable);
    streamer.set_sync_mode(SyncMode::Balanced);
    assert_eq!(streamer.route_generation(), initial_gen);

    for from in modes {
        for to in modes {
            if from != to {
                streamer.set_sync_mode(from);
                streamer.set_sync_mode(to);
                assert_eq!(
                    streamer.route_generation(),
                    initial_gen,
                    "Transition {:?} -> {:?} must keep stream generation continuous",
                    from,
                    to
                );
            }
        }
    }

    // 1,000 rapid policy edits interleaved with Game Mode toggles.
    let prefs = [
        BufferingPreference::LowLatency,
        BufferingPreference::Balanced,
        BufferingPreference::Stability,
    ];
    for i in 0..1000usize {
        if i % 97 == 0 {
            streamer.toggle_game_mode();
        }
        let policy = BufferingPolicy {
            version: buffering::BUFFERING_SCHEMA_VERSION,
            mode: if i % 4 == 0 {
                BufferingMode::Manual
            } else {
                BufferingMode::Automatic
            },
            preference: prefs[i % prefs.len()],
            manual_frames: [256, 512, 1024, 2048][i % 4],
            resampling: if i % 5 == 0 {
                crate::dsp::servo::ResamplingMode::FastHermite
            } else {
                crate::dsp::servo::ResamplingMode::AudiophileSinc
            },
        };
        streamer.apply_buffering_policy(policy, false).unwrap();
    }
    streamer.set_game_mode(false);
    let final_policy = BufferingPolicy {
        version: buffering::BUFFERING_SCHEMA_VERSION,
        mode: BufferingMode::Automatic,
        preference: BufferingPreference::Stability,
        manual_frames: 2048,
        resampling: crate::dsp::servo::ResamplingMode::AudiophileSinc,
    };
    streamer.apply_buffering_policy(final_policy, false).unwrap();
    assert_eq!(streamer.buffering_policy(), final_policy);
    assert_eq!(streamer.route_generation(), initial_gen);
    assert!(streamer.is_running.load(Ordering::SeqCst));
}

#[test]
fn audio_recovery_paused_callback_still_ticks_generation_liveness() {
    let pipe = AudioPipeline::new(48_000.0);
    let initial_bank = pipe.prepare_param_bank(0);
    let (_ptx, prx) = crate::dsp::create_param_slot_channel(8, initial_bank);
    let (ttx, _trx) = crate::dsp::create_snapshot_channel(TelemetrySnapshot::default());
    let is_paused = Arc::new(AtomicBool::new(true));
    let liveness = Arc::new(CallbackLiveness::new(7));

    let factory = super::callback::OutputCallbackFactory {
        reader_handoff: Arc::new(Mutex::new(None)),
        pipe_handoff: Arc::new(Mutex::new(Some(pipe))),
        param_rx_handoff: Arc::new(Mutex::new(Some(prx))),
        analysis_tx_handoff: Arc::new(Mutex::new(None)),
        servo_control: None,
        telemetry_tx_handoff: Arc::new(Mutex::new(Some(ttx))),
        callback_metrics: Arc::new(crate::dsp::CallbackMetrics::new()),
        test_active: Arc::new(AtomicBool::new(false)),
        test_mode_atomic: Arc::new(AtomicU8::new(TestToneMode::AcousticHarmonics.to_u8())),
        is_paused_out: Arc::clone(&is_paused),
        player_arc: Arc::new(TrackPlayer::new(48_000.0)),
        last_cb_arc: Arc::new(AtomicU64::new(0)),
        dsp_load_arc: Arc::new(AtomicU32::new(0)),
        hw_buf_arc: Arc::new(AtomicUsize::new(0)),
        rendered_frames_arc: Arc::new(AtomicU64::new(0)),
        sys_vol_arc: Arc::new(AtomicU32::new(1.0f32.to_bits())),
        out_is_external_dac: false,
        callback_sr: 48_000.0,
        promote_rt_thread: false,
    };

    let mut cb = factory.build_cb_with_liveness(Arc::clone(&liveness));
    let mut out = vec![0.5f32; 256 * 2];
    cb(&mut out);

    // Output must be silenced while paused, yet liveness MUST advance for generation 7!
    assert!(out.iter().all(|&s| s == 0.0));
    assert_eq!(liveness.generation, 7);
    assert_eq!(liveness.seq(), 1);
    assert!(liveness.last_mono_ms() > 0);
}

fn build_test_output_callback(
    pipe: AudioPipeline,
    player: Arc<TrackPlayer>,
    reader: Option<ServoReader>,
) -> impl FnMut(&mut [f32]) + Send + 'static {
    let initial_bank = pipe.prepare_param_bank(0);
    let (_param_tx, param_rx) = crate::dsp::create_param_slot_channel(8, initial_bank);
    let (telemetry_tx, _telemetry_rx) =
        crate::dsp::create_snapshot_channel(TelemetrySnapshot::default());
    let servo_control = reader.as_ref().map(|r| r.control());
    let factory = super::callback::OutputCallbackFactory {
        reader_handoff: Arc::new(Mutex::new(reader)),
        pipe_handoff: Arc::new(Mutex::new(Some(pipe))),
        param_rx_handoff: Arc::new(Mutex::new(Some(param_rx))),
        analysis_tx_handoff: Arc::new(Mutex::new(None)),
        servo_control,
        telemetry_tx_handoff: Arc::new(Mutex::new(Some(telemetry_tx))),
        callback_metrics: Arc::new(crate::dsp::CallbackMetrics::new()),
        test_active: Arc::new(AtomicBool::new(false)),
        test_mode_atomic: Arc::new(std::sync::atomic::AtomicU8::new(
            TestToneMode::AcousticHarmonics.to_u8(),
        )),
        is_paused_out: Arc::new(AtomicBool::new(false)),
        player_arc: player,
        last_cb_arc: Arc::new(AtomicU64::new(0)),
        dsp_load_arc: Arc::new(AtomicU32::new(0)),
        hw_buf_arc: Arc::new(AtomicUsize::new(0)),
        rendered_frames_arc: Arc::new(AtomicU64::new(0)),
        sys_vol_arc: Arc::new(AtomicU32::new(1.0f32.to_bits())),
        out_is_external_dac: false,
        callback_sr: 48000.0,
        promote_rt_thread: false,
    };
    factory.build_cb()
}

#[test]
fn a3_callback_factory_refuses_duplicate_writer_handoff() {
    let mut pipe = AudioPipeline::new(48_000.0);
    pipe.bypass = true;
    let initial_bank = pipe.prepare_param_bank(0);
    let (_param_tx, param_rx) = crate::dsp::create_param_slot_channel(8, initial_bank);
    let (telemetry_tx, telemetry_rx) =
        crate::dsp::create_snapshot_channel(TelemetrySnapshot::default());
    let factory = super::callback::OutputCallbackFactory {
        reader_handoff: Arc::new(Mutex::new(None)),
        pipe_handoff: Arc::new(Mutex::new(Some(pipe))),
        param_rx_handoff: Arc::new(Mutex::new(Some(param_rx))),
        analysis_tx_handoff: Arc::new(Mutex::new(None)),
        servo_control: None,
        telemetry_tx_handoff: Arc::new(Mutex::new(Some(telemetry_tx))),
        callback_metrics: Arc::new(crate::dsp::CallbackMetrics::new()),
        test_active: Arc::new(AtomicBool::new(false)),
        test_mode_atomic: Arc::new(std::sync::atomic::AtomicU8::new(
            TestToneMode::AcousticHarmonics.to_u8(),
        )),
        is_paused_out: Arc::new(AtomicBool::new(false)),
        player_arc: Arc::new(TrackPlayer::new(48_000.0)),
        last_cb_arc: Arc::new(AtomicU64::new(0)),
        dsp_load_arc: Arc::new(AtomicU32::new(0)),
        hw_buf_arc: Arc::new(AtomicUsize::new(0)),
        rendered_frames_arc: Arc::new(AtomicU64::new(0)),
        sys_vol_arc: Arc::new(AtomicU32::new(1.0f32.to_bits())),
        out_is_external_dac: false,
        callback_sr: 48_000.0,
        promote_rt_thread: false,
    };

    // An unused callback dropped before callback #0 (e.g., Fixed -> Default buffer retry)
    // returns the unique SnapshotWriter to the factory.
    {
        let _cb_failed = factory.build_cb();
    }
    let mut cb1 = factory.build_cb();
    assert!(
        factory.telemetry_tx_handoff.lock().unwrap().is_none(),
        "live callback must hold the sole SnapshotWriter"
    );
    // A second callback built while cb1 is live receives no writer and cannot alias cb1.
    let mut cb2 = factory.build_cb();
    let mut buf = vec![0.0f32; 128 * 2];
    cb1(&mut buf);
    assert_eq!(telemetry_rx.load().monotonic_seq, 1);
    cb2(&mut buf);
    assert_eq!(
        telemetry_rx.load().monotonic_seq,
        1,
        "secondary callback must not share or publish to cb1's SnapshotWriter"
    );
    cb1(&mut buf);
    assert_eq!(telemetry_rx.load().monotonic_seq, 2);

    // Dropping an already-active callback retires its writer permanently rather than
    // handing it to another stream closure.
    drop(cb1);
    assert!(factory.telemetry_tx_handoff.lock().unwrap().is_none());
}

#[test]
fn test_output_callback_131_frame_track_never_replays_stale_frames() {
    // 1. Bypass mode: distinct first 128 frames vs final 3 frames
    let mut pipe = AudioPipeline::new(48000.0);
    pipe.bypass = true;
    let player = Arc::new(TrackPlayer::new(48000.0));
    player.set_volume(1.0);

    let mut track = Vec::with_capacity(131);
    for _ in 0..128 {
        track.push([0.25f32, -0.25f32]);
    }
    for _ in 0..3 {
        track.push([0.75f32, -0.75f32]);
    }
    player.load_test_samples(track);
    player.play();

    let (mut writer, reader) = create_servo_ring_buffer(4096, 128);
    writer.write(&vec![[0.125f32, -0.125f32]; 512]);
    let mut cb = build_test_output_callback(pipe, Arc::clone(&player), Some(reader));

    // Block 1 (128 frames): exact first 128 frames
    let mut block1 = vec![99.0f32; 128 * 2];
    cb(&mut block1);
    for i in 0..128 {
        assert_eq!(block1[i * 2], 0.25, "block1 L mismatch at frame {}", i);
        assert_eq!(block1[i * 2 + 1], -0.25, "block1 R mismatch at frame {}", i);
    }

    // Block 2 (128 frames): 3 final frames followed by 125 silent frames (NEVER stale 0.25/-0.25!)
    let mut block2 = vec![99.0f32; 128 * 2];
    cb(&mut block2);
    for i in 0..3 {
        assert_eq!(block2[i * 2], 0.75, "block2 tail L mismatch at frame {}", i);
        assert_eq!(
            block2[i * 2 + 1],
            -0.75,
            "block2 tail R mismatch at frame {}",
            i
        );
    }
    for i in 3..128 {
        assert_eq!(
            block2[i * 2],
            0.0,
            "stale frame leaked on L at frame {}: {}",
            i,
            block2[i * 2]
        );
        assert_eq!(
            block2[i * 2 + 1],
            0.0,
            "stale frame leaked on R at frame {}: {}",
            i,
            block2[i * 2 + 1]
        );
    }
    assert!(
        player.is_finished(),
        "player should be marked finished after partial tail block"
    );
    assert!(
        !player.is_playing(),
        "player should auto-pause after partial tail block"
    );

    // Block 3 (128 frames): after player ends, control hands back cleanly to system capture
    let mut block3 = vec![99.0f32; 128 * 2];
    cb(&mut block3);
    for i in 0..128 {
        assert!(
            (block3[i * 2] - 0.125).abs() < 1e-3 && (block3[i * 2 + 1] + 0.125).abs() < 1e-3,
            "expected system capture handback at frame {}, got [{}, {}]",
            i,
            block3[i * 2],
            block3[i * 2 + 1]
        );
    }

    // 2. Active DSP filter: legitimate IIR filter tail must ring out into the zero-filled tail
    // and match an offline reference pipeline fed exact silence past frame 131 bit-for-bit.
    let mut dsp_pipe = AudioPipeline::new(48000.0);
    dsp_pipe.bypass = false;
    dsp_pipe.limiter.enabled = false;
    let lpf = crate::dsp::BiquadFilter::new(
        crate::dsp::BiquadFilterType::LowPass,
        2000.0,
        0.707,
        0.0,
        48000.0,
    );
    dsp_pipe.crossfader.update_filters(&[lpf], 48000.0);
    // Warm past the crossfade ramp so filter is 100% steady-state
    let mut warm = vec![[0.0f32; 2]; 1024];
    dsp_pipe.process(&mut warm);
    let mut ref_pipe = dsp_pipe.clone();

    let dsp_player = Arc::new(TrackPlayer::new(48000.0));
    dsp_player.set_volume(1.0);
    let mut impulse_track = vec![[0.5f32, 0.5f32]; 131];
    for frame in &mut impulse_track[128..131] {
        *frame = [0.8, 0.8];
    }
    dsp_player.load_test_samples(impulse_track.clone());
    dsp_player.play();

    let mut ref_b1 = impulse_track[0..128].to_vec();
    ref_pipe.process(&mut ref_b1);
    let mut ref_b2 = vec![[0.0f32; 2]; 128];
    ref_b2[0..3].copy_from_slice(&impulse_track[128..131]);
    ref_pipe.process(&mut ref_b2);

    let mut dsp_cb = build_test_output_callback(dsp_pipe, Arc::clone(&dsp_player), None);
    let mut d1 = vec![0.0f32; 128 * 2];
    dsp_cb(&mut d1);
    let mut d2 = vec![0.0f32; 128 * 2];
    dsp_cb(&mut d2);
    // Frame 3 (first zero-input frame after the 3-frame track end) must carry the decaying filter tail
    assert!(
        d2[3 * 2].abs() > 0.05,
        "legitimate IIR filter tail must be preserved, got {}",
        d2[3 * 2]
    );
    // Every sample in block 2 (including the 125 tail frames) must match the reference DSP tail bit-for-bit
    for i in 0..128 {
        assert!(
            (d2[i * 2] - ref_b2[i][0]).abs() < 1e-6 && (d2[i * 2 + 1] - ref_b2[i][1]).abs() < 1e-6,
            "DSP tail mismatch at frame {}: got [{}, {}], expected [{}, {}]",
            i,
            d2[i * 2],
            d2[i * 2 + 1],
            ref_b2[i][0],
            ref_b2[i][1]
        );
    }
}

#[test]
fn test_output_callback_bypass_exact_samples_across_lengths_and_transitions() {
    const N: usize = 128;
    let test_lengths = [0usize, 1, N - 1, N, N + 1, 2048 + 3, 2048 * 2 + 17];

    for &len in &test_lengths {
        let mut pipe = AudioPipeline::new(48000.0);
        pipe.bypass = true;
        let player = Arc::new(TrackPlayer::new(48000.0));
        player.set_volume(1.0);

        let samples: Vec<[f32; 2]> = (0..len)
            .map(|i| {
                let l = ((i + 1) as f32) * 1e-4;
                let r = -(((i + 1) as f32) * 1e-4);
                [l, r]
            })
            .collect();
        player.load_test_samples(samples.clone());
        player.play();

        let mut cb = build_test_output_callback(pipe, Arc::clone(&player), None);

        // Drive using a block size that also exercises >2,048-frame chunking when len > 2048
        let block_frames = if len > 2048 { len + 73 } else { N };
        let total_blocks = if len == 0 {
            1
        } else {
            (len / block_frames) + 2
        };

        let mut produced = Vec::new();
        for _ in 0..total_blocks {
            let mut out = vec![-7.0f32; block_frames * 2];
            cb(&mut out);
            for f in out.chunks_exact(2) {
                produced.push([f[0], f[1]]);
            }
        }

        for i in 0..len {
            assert_eq!(
                produced[i], samples[i],
                "sample mismatch for track len {} at frame {}",
                len, i
            );
        }
        for i in len..produced.len() {
            assert_eq!(
                produced[i],
                [0.0, 0.0],
                "expected silence past EOF for track len {} at frame {}",
                len,
                i
            );
        }
    }

    // Loop, pause, seek, and stop transitions in bypass
    let mut pipe = AudioPipeline::new(48000.0);
    pipe.bypass = true;
    let player = Arc::new(TrackPlayer::new(48000.0));
    player.set_volume(1.0);
    let samples: Vec<[f32; 2]> = (0..2600)
        .map(|i| [(i as f32) * 1e-4, -(i as f32) * 1e-4])
        .collect();
    player.load_test_samples(samples.clone());
    player.set_loop_region(true, 100, 110); // 10-frame loop
    player.seek_to_frame(100);
    player.play();

    let mut cb = build_test_output_callback(pipe, Arc::clone(&player), None);

    // Loop across >2,048-frame callback (2,100 frames)
    let mut loop_out = vec![0.0f32; 2100 * 2];
    cb(&mut loop_out);
    for i in 0..2100 {
        let expected = samples[100 + (i % 10)];
        assert_eq!(
            [loop_out[i * 2], loop_out[i * 2 + 1]],
            expected,
            "loop mismatch at frame {}",
            i
        );
    }

    // Pause -> must emit silence without advancing playhead
    player.set_loop_region(false, 0, 0);
    player.seek_to_frame(500);
    player.pause();
    let mut pause_out = vec![5.0f32; 128 * 2];
    cb(&mut pause_out);
    assert!(
        pause_out.iter().all(|&v| v == 0.0),
        "paused output must be silence"
    );
    assert_eq!(player.position_frame().0, 500);

    // Seek -> resume reads from exact seeked frame
    player.seek_to_frame(2595); // 5 frames left
    player.play();
    let mut seek_out = vec![5.0f32; 128 * 2];
    cb(&mut seek_out);
    for i in 0..5 {
        assert_eq!([seek_out[i * 2], seek_out[i * 2 + 1]], samples[2595 + i]);
    }
    for i in 5..128 {
        assert_eq!([seek_out[i * 2], seek_out[i * 2 + 1]], [0.0, 0.0]);
    }

    // Stop mid-track -> resets position to 0 and emits silence
    player.seek_to_frame(200);
    player.play();
    let mut mid = vec![0.0f32; 64 * 2];
    cb(&mut mid);
    assert_eq!([mid[0], mid[1]], samples[200]);
    player.stop();
    let mut stop_out = vec![5.0f32; 64 * 2];
    cb(&mut stop_out);
    assert!(
        stop_out.iter().all(|&v| v == 0.0),
        "stopped output must be silence"
    );
    assert_eq!(player.position_frame().0, 0);
}
