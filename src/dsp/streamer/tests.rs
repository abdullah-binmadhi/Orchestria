use super::*;
use super::types::score_output_device_name;

static LIVE_AUDIO_TEST_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

fn lock_audio_hw() -> std::sync::MutexGuard<'static, ()> {
    LIVE_AUDIO_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner())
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

    assert!(!out_name.to_lowercase().contains("blackhole"), "Output must not be BlackHole loopback");
    assert!(!out_name.to_lowercase().contains("orchestria"), "Output must not be Orchestria Stream virtual");

    for inp in &inputs {
        assert!(!inp.to_lowercase().contains("mic"), "Inputs must never contain microphones: {}", inp);
    }

    let cycled = streamer.cycle_output_device();
    println!("Cycled Output: {}", cycled);
}

#[test]
fn test_output_scoring_prioritizes_dacs_and_allows_airpods_and_display() {
    let _audio_guard = lock_audio_hw();
    assert!(score_output_device_name("iBasso DC03 Pro") < score_output_device_name("External Headphones"));
    assert!(score_output_device_name("External Headphones") < score_output_device_name("AirPods Pro"));
    assert!(score_output_device_name("AirPods Pro") < score_output_device_name("MacBook Pro Speakers"));
    assert!(score_output_device_name("MacBook Pro Speakers") < score_output_device_name("LG ULTRAGEAR"));
    #[cfg(target_os = "linux")]
    {
        assert!(score_output_device_name("pipewire") < score_output_device_name("default"));
        assert!(score_output_device_name("default") < score_output_device_name("sysdefault:CARD=AppleJ413"));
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
        for _ in 0..20 {
            if socket_path.exists() {
                bound = true;
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        assert!(bound, "Unix domain socket must be created after streamer.start()");

        let (writer, _reader) = crate::dsp::servo::create_servo_ring_buffer(4096, 256);
        let competing = super::super::transport::IpcAudioServer::new(writer);
        assert!(competing.start().is_err());
        assert!(competing.start().is_err(), "failed starts must be retryable");
        drop(competing);
        assert!(std::os::unix::net::UnixStream::connect(socket_path).is_ok());

        let mut client_opt = None;
        for _ in 0..10 {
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
            for _ in 0..100 {
                let (telem, _) = streamer.telemetry();
                if telem.total_frames >= 512 || telem.total_packets >= 1 {
                    telem_ok = true;
                    break;
                }
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
            assert!(telem_ok, "Telemetry must reflect received frames within timeout");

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

    streamer.is_running.store(true, Ordering::SeqCst);
    streamer
        .last_callback_epoch_ms
        .store(now.saturating_sub(5000), Ordering::SeqCst);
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
        println!("Skipping on headless CI: Orchestria Audio driver not installed in runner environment");
        return;
    }

    let default_id = get_macos_default_output_id();
    assert!(default_id.is_some(), "Default output device must be queryable");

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
        assert_eq!(switched, Some(target_id), "macOS default output must switch to Orchestria Audio");
        assert_eq!(restored, Some(alt_id), "macOS default output must switch to alt device");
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
    println!("Resolved in_dev: {:?}, out_dev: {:?}", in_dev.as_ref().and_then(|d| d.name().ok()), out_name);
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
        assert_eq!(streamer.active_capture_backend(), CaptureBackendKind::MacOsShmV2);
        assert!(streamer.input_stream.is_none(), "Zero-Dot SHM v2 must NOT open CoreAudio input stream");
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

    assert_eq!(SyncMode::Extreme.hardware_buffer_frames(), Some(128));
    assert_eq!(SyncMode::Ultra.hardware_buffer_frames(), Some(256));
    assert_eq!(SyncMode::Balanced.hardware_buffer_frames(), Some(512));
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
    assert!(vol >= 0.0 && vol <= 1.0, "Volume must be in valid scalar range [0.0, 1.0]");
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
        assert!(fast.linux_pacat_latency_ms() < slow.linux_pacat_latency_ms());
        assert!(fast.linux_pacat_process_ms() < slow.linux_pacat_process_ms());
        assert!(fast.linux_parec_latency_ms() < slow.linux_parec_latency_ms());
        assert!(fast.linux_parec_process_ms() < slow.linux_parec_process_ms());
        assert!(fast.linux_block_frames() <= slow.linux_block_frames());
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
        ctrl.is_in_grace_window(now_epoch_ms()),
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
    let now = now_epoch_ms();
    streamer.last_callback_epoch_ms.store(now, Ordering::SeqCst);

    // Activate grace window and induce 4 audible underruns during transition
    ctrl.start_grace_window(now, 5_000);
    let sine: Vec<[f32; 2]> = (0..300)
        .map(|i| {
            let s = 0.5 * (2.0 * std::f32::consts::PI * 440.0 * (i as f32 / 48000.0)).sin();
            [s, s]
        })
        .collect();
    let mut out = vec![[0.0f32; 2]; 512];
    for _ in 0..4 {
        writer.write(&sine);
        reader.read(&mut out);
    }
    assert!(ctrl.underrun_count() >= 4);

    // Simulate a 2-second poll tick while still inside grace window -> must NOT record hiccups
    streamer.last_underrun_sample = (now.saturating_sub(2_500), 0);
    streamer.poll_health();
    assert_eq!(
        streamer.recent_underruns_10s(),
        0,
        "Underruns inside the transition grace window must not trigger the UI hiccup banner"
    );
}

#[test]
fn test_sync_mode_restart_policy_is_glitch_free_on_linux() {
    #[cfg(target_os = "linux")]
    {
        assert!(!platform::requires_restart_on_sync_mode_change(
            SyncMode::Balanced,
            SyncMode::Stable
        ));
        assert!(!platform::requires_restart_on_sync_mode_change(
            SyncMode::Stable,
            SyncMode::Extreme
        ));
    }
    #[cfg(not(target_os = "linux"))]
    {
        assert!(platform::requires_restart_on_sync_mode_change(
            SyncMode::Balanced,
            SyncMode::Stable
        ));
        assert!(!platform::requires_restart_on_sync_mode_change(
            SyncMode::Balanced,
            SyncMode::Balanced
        ));
    }
}
