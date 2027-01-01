use super::*;
use crate::dsp::streamer::SyncMode;
use crate::ui::context_menu::{ContextAction, ContextMenuState, ContextTarget};
use crate::ui::keybinds_modal::{KeybindsCategory, KeybindsHit};
use crate::ui::layout_settings::{Alignment, LayoutPreference, Preset};
use crossterm::event::{KeyCode, KeyModifiers, MouseButton, MouseEvent};
use ratatui::style::Modifier;

#[tokio::test]
async fn downloader_queue_routes_keyboard_mouse_and_context_to_the_same_job() {
    use crate::ui::downloader::{
        AcquisitionPolicy, DownloadJob, DownloadRequest, JobPhase, Mp3Quality,
    };
    use crossterm::event::{KeyEvent, MouseEventKind};
    let mut app = App::new_test();
    app.mode_modal.is_open = false;
    app.active_mode = WorkstationMode::Downloader;
    app.layout_settings.set_fixture(
        LayoutTarget::Queue,
        routing_preference(Preset::Custom, 75, 80),
    );
    for id in [11, 22, 33] {
        let candidate = crate::harvest::nicotine::NicotineCandidate {
            username: format!("peer{id}"),
            filename: "push.flac".into(),
            size_bytes: 30_000_000,
            bitrate_kbps: Some(1411),
            sample_rate: Some(44100),
            bit_depth: Some(16),
            speed_kbps: Some(500.0),
            in_queue: 0,
            score: 90.0,
            probed_verdict: None,
        };
        app.downloader.queue.push(DownloadJob {
            id,
            search: Default::default(),
            request: DownloadRequest::from_text("jane remover - push"),
            attempt: 1,
            resolved: None,
            selected_file: None,
            display_name: format!("jane remover - push {id}"),
            output_path: None,
            quality: Mp3Quality::FlacLossless,
            policy: AcquisitionPolicy::LosslessOnly,
            phase: JobPhase::AwaitingSelection(vec![candidate], vec![]),
            progress: 25.0,
            speed: "Select Quality".into(),
            eta: "--:--".into(),
            spectral_verdict: None,
        });
    }
    let mut terminal = ratatui::Terminal::new(ratatui::backend::TestBackend::new(120, 30)).unwrap();
    terminal.draw(|f| app.render(f)).unwrap();
    let click = |rect: ratatui::layout::Rect, button| MouseEvent {
        kind: MouseEventKind::Down(button),
        column: rect.x,
        row: rect.y,
        modifiers: KeyModifiers::NONE,
    };
    let second = app.downloader.hitboxes.queue_row_rects[1].0;
    assert!(second.x > 1 && second.y > 5);
    app.handle_mouse_event(click(second, MouseButton::Left));
    assert_eq!(app.downloader.queue.selected_id, Some(22));
    for code in [KeyCode::Down, KeyCode::Up, KeyCode::Enter] {
        app.handle_key_event(KeyEvent::new(code, KeyModifiers::NONE))
            .await;
    }
    assert_eq!(app.downloader.seed_expansion.job_id, Some(22));
    app.handle_key_event(KeyEvent::new(KeyCode::Char('u'), KeyModifiers::NONE))
        .await;
    assert_eq!(app.downloader.picker.pending_job_id, Some(22));
    terminal.draw(|f| app.render(f)).unwrap();
    app.handle_mouse_event(click(
        app.downloader.hitboxes.picker_back,
        MouseButton::Left,
    ));
    assert!(!app.downloader.is_capturing_input());
    terminal.draw(|f| app.render(f)).unwrap();
    let action = app.downloader.hitboxes.queue_actions[1].0;
    app.handle_mouse_event(click(action, MouseButton::Left));
    assert_eq!(app.downloader.picker.pending_job_id, Some(22));
    app.handle_key_event(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE))
        .await;
    terminal.draw(|f| app.render(f)).unwrap();
    app.handle_mouse_event(click(second, MouseButton::Right));
    terminal.draw(|f| app.render(f)).unwrap();
    let open = app
        .context_menu
        .as_ref()
        .unwrap()
        .hitboxes
        .iter()
        .find(|(_, _, action)| *action == ContextAction::JobOpenReleasePicker(22))
        .unwrap()
        .0;
    app.downloader.delete_job(11);
    app.handle_mouse_event(click(open, MouseButton::Left));
    assert_eq!(app.downloader.picker.pending_job_id, Some(22));
    assert_eq!(app.downloader.queue.selected_index(), Some(0));
}

#[test]
fn test_master_factory_reset() {
    let mut app = App::new_test();
    // Mutate various parameters
    app.band_gains[0] = 5.0;
    app.band_gains[5] = -3.5;
    if let Ok(mut pipe) = app.streamer.pipeline.lock() {
        pipe.preamp_db = -6.0;
        pipe.volume_boost_db = 3.0;
        pipe.enhancer.tube_warmth = 0.5;
        pipe.enhancer.spatial_width = 1.8;
    }

    // Perform master reset
    app.reset_all_settings();

    // Verify clean baseline defaults
    assert_eq!(app.band_gains, [0.0; 10]);
    if let Ok(pipe) = app.streamer.pipeline.lock() {
        assert_eq!(pipe.preamp_db, 0.0);
        assert_eq!(pipe.volume_boost_db, 0.0);
        assert_eq!(pipe.balance, 0.0);
        assert_eq!(pipe.enhancer.tube_warmth, 0.0);
        assert_eq!(pipe.enhancer.spatial_width, 1.0);
    }
    assert!(app.status_message.contains("MASTER FACTORY RESET"));
    assert!(!app.streamer.is_paused());
    assert_eq!(app.selected_profile_idx, 0);
}

#[test]
fn test_save_and_import_preset() {
    let mut app = App::new_test();
    let initial_count = app.profiles.len();
    let initial_mastering_count = app.mastering_presets.len();

    // 1. Save active custom settings as preset
    app.band_gains[0] = 4.0;
    app.band_gains[5] = -2.0;
    app.save_active_settings_as_preset("Test Studio Custom");

    // Verify AutoEQ profiles
    assert_eq!(app.profiles.len(), initial_count + 1);
    assert_eq!(app.selected_profile_idx, app.profiles.len() - 1);
    let saved_prof = &app.profiles[app.selected_profile_idx];
    assert_eq!(saved_prof.name, "Test Studio Custom");
    assert_eq!(saved_prof.filters.len(), 10);
    assert_eq!(saved_prof.filters[0].gain_db, 4.0);

    // Verify PRESET LIBRARY (mastering presets)
    assert_eq!(app.mastering_presets.len(), initial_mastering_count + 1);
    assert_eq!(
        app.selected_mastering_preset_idx,
        app.mastering_presets.len() - 1
    );
    assert_eq!(
        app.active_mastering_preset_idx,
        app.mastering_presets.len() - 1
    );
    let saved_mastering = &app.mastering_presets[app.selected_mastering_preset_idx];
    assert_eq!(saved_mastering.name, "Test Studio Custom");
    assert_eq!(saved_mastering.eq_10_band[0], 4.0);
    assert_eq!(saved_mastering.eq_10_band[5], -2.0);

    // 2. Import raw Squiglink text
    let squig_text = "Preamp: -5.0 dB\nFilter 1: ON PK Fc 64 Hz Gain 3.5 dB Q 1.41\nFilter 2: ON HSC Fc 8000 Hz Gain -2.0 dB Q 0.71";
    app.import_squiglink_preset("Test Squiglink IEM", squig_text);

    assert_eq!(app.profiles.len(), initial_count + 2);
    assert_eq!(app.selected_profile_idx, app.profiles.len() - 1);
    let squig_prof = &app.profiles[app.selected_profile_idx];
    assert_eq!(squig_prof.name, "Test Squiglink IEM");
    assert_eq!(squig_prof.preamp_db, -5.0);
    assert_eq!(squig_prof.filters.len(), 2);

    // Verify that load_all_user_mastering_presets loads the saved preset from disk
    let reloaded = crate::autoeq::storage::load_all_user_mastering_presets();
    assert!(reloaded.iter().any(|p| p.name == "Test Studio Custom"));

    // Clean up disk files created during test
    let _ = std::fs::remove_file(
        crate::autoeq::storage::get_mastering_presets_dir().join("Test_Studio_Custom.json"),
    );
    let _ = std::fs::remove_file(
        crate::autoeq::storage::get_presets_dir().join("Test_Studio_Custom.json"),
    );
    let _ = std::fs::remove_file(
        crate::autoeq::storage::get_mastering_presets_dir().join("Test_Squiglink_IEM.json"),
    );
    let _ = std::fs::remove_file(
        crate::autoeq::storage::get_presets_dir().join("Test_Squiglink_IEM.json"),
    );
}

#[test]
fn test_paste_in_downloader_does_not_open_mode_modal() {
    let mut app = App::new_test();
    app.active_mode = WorkstationMode::Downloader;
    app.mode_modal.is_open = false;

    // Paste a YouTube link containing 'm' — opens unified Search & Download modal
    app.downloader
        .paste("https://music.youtube.com/watch?v=dQw4w9WgXcQ");
    assert!(app.downloader.adv_search.is_open);
    assert!(app.downloader.is_capturing_input());
    assert!(!app.mode_modal.is_open);

    // Typing 'm' while modal is open should type into link field, NOT open mode modal
    if app.downloader.is_capturing_input() {
        app.downloader.handle_key(KeyCode::Char('m'));
    }
    assert!(!app.mode_modal.is_open);
    assert!(app.downloader.input_text.ends_with('m'));
}

#[test]
fn test_lossless_selector_modal_does_not_open_mode_modal_on_m() {
    let mut app = App::new_test();
    app.active_mode = WorkstationMode::Downloader;
    app.mode_modal.is_open = false;
    app.downloader.picker.is_open = true;
    app.downloader.picker.filter_text.clear();
    app.downloader.picker.is_filtering = true;

    // When in filter mode inside lossless selector, typing 'm' must append 'm' to filter, NOT open mode modal
    let key_m =
        crossterm::event::KeyEvent::new(KeyCode::Char('m'), crossterm::event::KeyModifiers::NONE);
    // Dispatch key following app's event loop precedence
    if app.active_mode == WorkstationMode::Downloader && app.downloader.is_capturing_input() {
        app.downloader.handle_key(key_m.code);
    } else if key_m.code == KeyCode::Char('m') || key_m.code == KeyCode::Char('M') {
        app.mode_modal.toggle();
    }

    assert!(!app.mode_modal.is_open);
    assert_eq!(app.downloader.picker.filter_text, "m");
}

#[test]
fn test_advanced_search_modal_isolates_keys_and_prevents_popups() {
    let mut app = App::new_test();
    app.active_mode = WorkstationMode::Downloader;
    app.downloader.adv_search.is_open = true;
    app.downloader.adv_search.focused_field = 1; // Artist field
    app.downloader.adv_search.artist.clear();
    app.nicotine_modal.is_open = false;
    app.mode_modal.is_open = false;
    app.preset_modal = PresetModalState::Hidden;

    assert!(app.downloader.is_capturing_input());

    // Helper closure simulating app event loop key routing
    let dispatch_key = |key: crossterm::event::KeyEvent, app: &mut App| {
        if app.active_mode == WorkstationMode::Downloader && app.downloader.is_capturing_input() {
            app.downloader.handle_key(key.code);
            return;
        }

        // Global handlers that must NEVER be reached while in modal
        if key.code == KeyCode::Char('a') || key.code == KeyCode::Char('A') {
            app.nicotine_modal.open_accounts();
        } else if key.code == KeyCode::Char('m') || key.code == KeyCode::Char('M') {
            app.mode_modal.toggle();
        } else if key.code == KeyCode::Char('S') {
            app.preset_modal = PresetModalState::new_save_current();
        }
    };

    // 1. Typing 'a' must append 'a' to artist and NOT open account discovery
    let key_a =
        crossterm::event::KeyEvent::new(KeyCode::Char('a'), crossterm::event::KeyModifiers::NONE);
    dispatch_key(key_a, &mut app);
    assert_eq!(app.downloader.adv_search.artist, "a");
    assert!(
        !app.nicotine_modal.is_open,
        "Account discovery must NOT open on 'a'"
    );

    // 2. Typing 'm' must append 'm' to artist and NOT open mode modal
    let key_m =
        crossterm::event::KeyEvent::new(KeyCode::Char('m'), crossterm::event::KeyModifiers::NONE);
    dispatch_key(key_m, &mut app);
    assert_eq!(app.downloader.adv_search.artist, "am");
    assert!(!app.mode_modal.is_open, "Mode modal must NOT open on 'm'");

    // 3. Typing Shift+S must append 'S' to artist and NOT open preset modal
    let key_s =
        crossterm::event::KeyEvent::new(KeyCode::Char('S'), crossterm::event::KeyModifiers::SHIFT);
    dispatch_key(key_s, &mut app);
    assert_eq!(app.downloader.adv_search.artist, "amS");
    assert!(
        !app.preset_modal.is_active(),
        "Preset modal must NOT open on Shift+S"
    );

    // 4. Typing 'q' must append 'q' to artist
    let key_q =
        crossterm::event::KeyEvent::new(KeyCode::Char('q'), crossterm::event::KeyModifiers::NONE);
    dispatch_key(key_q, &mut app);
    assert_eq!(app.downloader.adv_search.artist, "amSq");

    // 5. Esc closes the modal and restores navigation mode
    let key_esc =
        crossterm::event::KeyEvent::new(KeyCode::Esc, crossterm::event::KeyModifiers::NONE);
    dispatch_key(key_esc, &mut app);
    assert!(!app.downloader.adv_search.is_open);
    assert!(!app.downloader.is_capturing_input());

    // Now outside modal in navigation mode, typing 'a' opens accounts
    dispatch_key(key_a, &mut app);
    assert!(app.nicotine_modal.is_open);
}

#[test]
fn test_mastering_suite_presets_and_module_controls() {
    let mut app = App::new_test();
    assert_eq!(app.mastering_presets.len(), 35);
    assert_eq!(app.active_mastering_preset_idx, 0);

    // Advance to Preset 2: HD600/650
    app.cycle_mastering_preset(true);
    assert_eq!(app.active_mastering_preset_idx, 1);
    assert!(app.status_message.contains("HD600/650"));

    {
        let pipe = app.streamer.pipeline.lock().unwrap();
        assert_eq!(pipe.enhancer.spatial_width, 1.25);
        assert_eq!(pipe.enhancer.tube_warmth, 0.15);
        assert!(pipe.enhancer.mono_bass);
    }

    // Apply Genre Preset 22: Hip-Hop & Trap (Sub-Bass Precision)
    app.apply_mastering_preset_index(21);
    assert_eq!(app.active_mastering_preset_idx, 21);
    assert!(app.status_message.contains("Hip-Hop"));
    {
        let pipe = app.streamer.pipeline.lock().unwrap();
        assert_eq!(pipe.enhancer.spatial_width, 1.05);
        assert_eq!(pipe.enhancer.bass_punch_db, 2.5);
        assert!(pipe.enhancer.mono_bass);
    }

    // Apply Genre Preset 25: Electronic & Club (Subterranean & 3D M/S)
    app.apply_mastering_preset_index(24);
    assert_eq!(app.active_mastering_preset_idx, 24);
    assert!(app.status_message.contains("Electronic"));
    {
        let pipe = app.streamer.pipeline.lock().unwrap();
        assert_eq!(pipe.enhancer.spatial_width, 1.25);
        assert_eq!(pipe.enhancer.bass_punch_db, 2.8);
        assert!(pipe.enhancer.ms_matrix_enabled);
    }

    // Cycle backward to Preset 1: Reference Direct
    app.apply_mastering_preset_index(0);
    assert_eq!(app.active_mastering_preset_idx, 0);

    // Adjust module 0 (Soundstage Width)
    app.selected_mastering_idx = 0;
    app.cycle_mastering_control(true);
    {
        let pipe = app.streamer.pipeline.lock().unwrap();
        assert_eq!(pipe.enhancer.spatial_width, 1.1);
    }

    // Adjust module 1 (Class-A Tube Warmth)
    app.selected_mastering_idx = 1;
    app.cycle_mastering_control(true);
    {
        let pipe = app.streamer.pipeline.lock().unwrap();
        assert_eq!(pipe.enhancer.tube_warmth, 0.05);
    }

    // Adjust module 6 (1/2-Inch Master Tape)
    app.selected_mastering_idx = 6;
    app.cycle_mastering_control(true);
    {
        let pipe = app.streamer.pipeline.lock().unwrap();
        assert!(pipe.enhancer.tape_emulation);
        assert_eq!(pipe.enhancer.tape_drive, 1.0);
    }
}

#[test]
fn test_autoeq_tab_preset_navigation_and_eq_sync() {
    let mut app = App::new_test();
    app.active_mode = WorkstationMode::SystemEq;
    app.active_tab = 3; // Tab 4: AutoEQ
    assert_eq!(app.autoeq_view_mode, 1);
    assert_eq!(app.selected_mastering_preset_idx, 0);

    // 1. Toggle view mode to Database with Tab and back to Presets
    // 1. Navigate down to preset 3 (idx 2: planar magnetic master)
    app.handle_tab_key(KeyCode::Down);
    assert_eq!(app.selected_mastering_preset_idx, 1);
    app.handle_tab_key(KeyCode::Down);
    assert_eq!(app.selected_mastering_preset_idx, 2);

    // 2. Press Enter to apply preset 3
    app.handle_tab_key(KeyCode::Enter);
    assert_eq!(app.active_mastering_preset_idx, 2);
    let expected_eq = app.mastering_presets[2].eq_10_band;
    assert_eq!(app.band_gains, expected_eq);

    // 3. Switch to Tab 1 (10-Band EQ) and adjust band 0 (+0.5 dB)
    app.active_tab = 0;
    app.selected_band = 0;
    let original_gain = app.band_gains[0];
    app.handle_tab_key(KeyCode::Up);
    assert!((app.band_gains[0] - (original_gain + 0.5)).abs() < 1e-4);

    // 4. In Tab 2 (Mastering Suite), pressing 'p' does NOT cycle presets anymore
    app.active_tab = 1;
    let current_active_idx = app.active_mastering_preset_idx;
    app.handle_tab_key(KeyCode::Char('p'));
    assert_eq!(app.active_mastering_preset_idx, current_active_idx);
}

#[test]
fn test_gear_wizard_modal_workflow_and_dsp_retuning() {
    let mut app = App::new_test();
    app.active_mode = WorkstationMode::SystemEq;
    app.active_tab = 3; // Tab 4 AutoEQ

    // 1. Press 'g' to open Gear Wizard modal
    app.handle_tab_key(KeyCode::Char('g'));
    assert!(app.gear_modal.is_open);

    // Step 0: Device Type -> Select In-Ear Monitors (idx 2), anchored from idx 0
    // so host speakers/headphones don't skew relative Down steps.
    app.gear_modal.selected_option = 0;
    app.gear_modal.handle_key(KeyCode::Down);
    app.gear_modal.handle_key(KeyCode::Down);
    app.gear_modal.handle_key(KeyCode::Enter);
    assert_eq!(app.gear_modal.current_step, 1);

    // Step 1: Fit & Design -> Select Closed-Back (idx 1)
    app.gear_modal.selected_option = 1;
    app.gear_modal.handle_key(KeyCode::Enter);
    assert_eq!(app.gear_modal.current_step, 2);

    // Step 2: Natural Sound -> Select Too Bright / Sharp (idx 1)
    app.gear_modal.selected_option = 1;
    app.gear_modal.handle_key(KeyCode::Enter);
    assert_eq!(app.gear_modal.current_step, 3);

    // Step 3: Name, Link & Save -> Rename to "My Custom IEMs" and commit
    app.gear_modal.custom_name = "My Custom IEMs".to_string();
    let res = app.gear_modal.handle_key(KeyCode::Enter);
    assert!(res.is_some());
    let profile = res.unwrap();
    assert_eq!(profile.name, "My Custom IEMs");
    assert_eq!(
        profile.form_factor,
        crate::dsp::enhancer::GearFormFactor::InEar
    );
    assert_eq!(
        profile.enclosure,
        crate::dsp::enhancer::GearEnclosure::ClosedBack
    );
    assert_eq!(
        profile.tonal_balance,
        crate::dsp::enhancer::GearTonalBalance::AnalyticalBright
    );

    // Apply profile to app
    app.gear_profile = profile;
    app.apply_mastering_preset_index(1); // apply HD600/650 preset on IEM with bright signature
    {
        let pipe = app.streamer.pipeline.lock().unwrap();
        // Air clarity should be reduced to tame bright signature on InEar
        assert!(pipe.enhancer.air_clarity_db < app.mastering_presets[1].air_clarity_db);
        // Deharsh should be active to protect against fatigue
        assert!(pipe.enhancer.deharsh_enabled);
    }
}

#[test]
fn test_workstation4_streaming_hub_mode_and_actions() {
    let mut app = App::new_test();
    assert_eq!(app.active_mode, WorkstationMode::Downloader);

    // Open mode modal and select Workstation 4 (index 3)
    app.mode_modal.is_open = true;
    app.mode_modal.selected_index = 3;
    assert_eq!(app.mode_modal.current_mode(), WorkstationMode::StreamingHub);
    app.active_mode = app.mode_modal.current_mode();
    app.mode_modal.toggle();
    assert!(!app.mode_modal.is_open);
    assert_eq!(app.active_mode, WorkstationMode::StreamingHub);

    // Add item to queue
    app.streaming_hub
        .queue
        .push(crate::ui::streaming_hub::StreamQueueItem {
            title: "Test Track 1".to_string(),
            artist: "Test Artist".to_string(),
            album: "Test Album".to_string(),
            duration_secs: Some(180),
            quality_tier: crate::harvest::stream_resolver::AudioQualityTier::CloudOpus160,
            service: crate::harvest::StreamingService::YouTubeMusic,
            source_query: "Test Track 1".to_string(),
            status: crate::ui::streaming_hub::StreamItemStatus::Queued,
            audio_file_path: None,
            library_name: "Test Library".to_string(),
            added_order: 1,
            ..Default::default()
        });
    assert_eq!(app.streaming_hub.queue.len(), 1);

    // Search edit toggle
    app.streaming_hub.handle_key(KeyCode::Char('/'));
    assert!(app.streaming_hub.is_editing_search);
    app.streaming_hub.handle_key(KeyCode::Esc);
    assert!(!app.streaming_hub.is_editing_search);

    // Paste support
    app.streaming_hub
        .paste("https://open.spotify.com/track/12345");
    assert!(app.streaming_hub.is_editing_search);
    assert_eq!(
        app.streaming_hub.search_input,
        "https://open.spotify.com/track/12345"
    );
}

#[test]
fn test_volume_persistence_roundtrip() {
    use crate::dsp::volume_storage::VolumeConfig;

    let mut cfg = VolumeConfig::default();
    assert_eq!(cfg.player_volume_pct, 50);
    assert!((cfg.system_volume_scalar - 0.50).abs() < 1e-4);

    // Modify values
    cfg.player_volume_pct = 72;
    cfg.system_volume_scalar = 0.72;

    let json = serde_json::to_string_pretty(&cfg).unwrap();
    let loaded: VolumeConfig = serde_json::from_str(&json).unwrap();
    assert_eq!(loaded.player_volume_pct, 72);
    assert!((loaded.system_volume_scalar - 0.72).abs() < 1e-4);
}

#[test]
fn test_instant_dsp_telemetry_sync_on_preset_selection() {
    let mut app = App::new_test();
    assert_eq!(
        app.streaming_hub.dsp_telemetry.active_preset_name,
        "Audiophile Reference (Pure Direct)"
    );

    // 1. Select Preset 2: HD600/650 Soundstage & Veil Lifter
    app.apply_mastering_preset_index(1);
    assert_eq!(app.active_mastering_preset_idx, 1);
    assert_eq!(
        app.streaming_hub.dsp_telemetry.active_preset_name,
        "HD600/650 Soundstage & Veil Lifter"
    );
    assert_eq!(
        app.streaming_hub.dsp_telemetry.target_curve,
        "Sennheiser HD 600 / HD 650 / HD 660S"
    );
    assert!((app.streaming_hub.dsp_telemetry.spatial_width - 1.25).abs() < 1e-3);

    // 2. Select Preset 3: DT 770/990 Mount Beyer Treble Tamer
    app.apply_mastering_preset_index(2);
    assert_eq!(app.active_mastering_preset_idx, 2);
    assert_eq!(
        app.streaming_hub.dsp_telemetry.active_preset_name,
        "DT 770/990 Mount Beyer Treble Tamer"
    );
    assert_eq!(
        app.streaming_hub.dsp_telemetry.target_curve,
        "Beyerdynamic DT 770 / DT 880 / DT 990 / DT 1990 Pro"
    );

    // 3. Cycle preset forward with cycle_mastering_preset
    app.cycle_mastering_preset(true);
    assert_eq!(app.active_mastering_preset_idx, 3);
    assert_eq!(
        app.streaming_hub.dsp_telemetry.active_preset_name,
        "Planar Magnetic Fast Slam & Tactile Impact"
    );
}

#[test]
fn test_command_bar_execution_and_mic_commands() {
    let mut app = App::new_test();
    app.streamer.set_input_capture(false);
    assert!(!app.streamer.is_input_capture_enabled());

    // Test :mic on command
    app.execute_command(":mic on");
    assert!(app.streamer.is_input_capture_enabled());
    assert!(app.status_message.contains("[ON]"));

    // Test :mic off command
    app.execute_command(":mic off");
    assert!(!app.streamer.is_input_capture_enabled());
    assert!(app.status_message.contains("[OFF]"));

    // Test :mic toggle command
    app.execute_command(":mic toggle");
    assert!(app.streamer.is_input_capture_enabled());
    app.execute_command(":mic");
    assert!(!app.streamer.is_input_capture_enabled());

    // Test CommandBarState typing and handling
    let mut bar = CommandBarState::new();
    bar.open();
    assert!(bar.is_open);
    bar.handle_key(KeyCode::Char('m'));
    bar.handle_key(KeyCode::Char('i'));
    bar.handle_key(KeyCode::Char('c'));
    bar.handle_key(KeyCode::Char(' '));
    bar.handle_key(KeyCode::Char('o'));
    bar.handle_key(KeyCode::Char('n'));
    assert_eq!(bar.input, "mic on");

    let res = bar.handle_key(KeyCode::Enter);
    assert_eq!(res, Some("mic on".to_string()));
    assert!(!bar.is_open);
}

#[test]
fn test_unassigned_key_x_and_mastering_rack_item17_mic_toggle() {
    let mut app = App::new_test();
    app.streamer.set_input_capture(false);
    assert!(!app.streamer.is_input_capture_enabled());

    // 1. Direct toggle to ON
    let (enabled1, msg1) = app.streamer.toggle_input_capture();
    assert!(enabled1);
    assert!(app.streamer.is_input_capture_enabled());
    assert!(msg1.contains("[ON]"));

    let (enabled2, msg2) = app.streamer.toggle_input_capture();
    assert!(!enabled2);
    assert!(!app.streamer.is_input_capture_enabled());
    assert!(msg2.contains("[OFF]"));

    // 2. Workstation 2 (EQ & Sound), Tab 1 (Sound Enhancer) Category 3 (Gaming & Focus)
    app.active_mode = WorkstationMode::SystemEq;
    app.active_tab = 1;
    app.mastering_category = 3;
    app.selected_mastering_idx = 16;

    // Enter key on System-Wide Sound (idx 16) toggles system-wide capture on
    app.handle_tab_key(KeyCode::Enter);
    assert!(app.streamer.is_input_capture_enabled());
    assert!(app.status_message.contains("[ON]"));

    // Enter key on System-Wide Sound toggles back off
    app.handle_tab_key(KeyCode::Enter);
    assert!(!app.streamer.is_input_capture_enabled());
    assert!(app.status_message.contains("[OFF]"));

    // Down cycles cleanly through Gaming & Focus items (16 -> 17 -> 18 -> 19 -> wraps to 16)
    app.handle_tab_key(KeyCode::Down);
    assert_eq!(app.selected_mastering_idx, 17); // Low-Delay Game Mode
    app.handle_tab_key(KeyCode::Down);
    assert_eq!(app.selected_mastering_idx, 18); // Footstep Clarity
    app.handle_tab_key(KeyCode::Down);
    assert_eq!(app.selected_mastering_idx, 19); // Loud-Sound Shield
    app.handle_tab_key(KeyCode::Down);
    assert_eq!(app.selected_mastering_idx, 16);

    // Tab switches categories (3 -> 0 -> 1)
    app.handle_tab_key(KeyCode::Tab);
    assert_eq!(app.mastering_category, 0);
    assert_eq!(app.selected_mastering_idx, 0);
    app.handle_tab_key(KeyCode::Tab);
    assert_eq!(app.mastering_category, 1);
    assert_eq!(app.selected_mastering_idx, 9);
}

#[test]
fn test_game_mode_command_and_dsp_toggle() {
    let mut app = App::new_test();
    assert!(!app.streamer.is_game_mode_enabled());

    // Test :game on command
    app.execute_command(":game on");
    assert!(app.streamer.is_game_mode_enabled());
    assert!(app.status_message.contains("[ON]"));

    // Test :game off command
    app.execute_command(":game off");
    assert!(!app.streamer.is_game_mode_enabled());
    assert!(app.status_message.contains("[OFF]"));

    // Test :game toggle command
    app.execute_command(":game");
    assert!(app.streamer.is_game_mode_enabled());

    // Test Workstation 2 mastering rack item 18 (Game mode, idx 17)
    app.active_mode = WorkstationMode::SystemEq;
    app.active_tab = 1;
    app.selected_mastering_idx = 17;
    app.handle_tab_key(KeyCode::Enter);
    assert!(!app.streamer.is_game_mode_enabled());

    // Test item 19 (Radar EQ, idx 18)
    app.selected_mastering_idx = 18;
    app.handle_tab_key(KeyCode::Enter);
    let is_radar = app.streamer.pipeline.lock().unwrap().enhancer.radar_eq;
    assert!(is_radar);

    // Test item 20 (Spike Shield, idx 19)
    app.selected_mastering_idx = 19;
    app.handle_tab_key(KeyCode::Enter);
    let is_spike = app.streamer.pipeline.lock().unwrap().enhancer.spike_shield;
    assert!(is_spike);
}

#[test]
fn test_dac_mimicker_commands_and_shortcuts() {
    let mut app = App::new_test();
    app.streamer
        .set_dac_flavor(crate::dsp::enhancer::DacHardwareFlavor::StockOemPlus);
    assert_eq!(
        app.streamer.current_dac_flavor(),
        crate::dsp::enhancer::DacHardwareFlavor::StockOemPlus
    );

    // Test :dac ifi command
    app.execute_command(":dac ifi");
    assert_eq!(
        app.streamer.current_dac_flavor(),
        crate::dsp::enhancer::DacHardwareFlavor::IfiZenDac
    );
    assert!(app.status_message.contains("iFi Zen DAC V2"));

    // Test :dac ibasso command
    app.execute_command(":dac ibasso");
    assert_eq!(
        app.streamer.current_dac_flavor(),
        crate::dsp::enhancer::DacHardwareFlavor::IbassoDcPro
    );

    // Test :dac chord command
    app.execute_command(":dac chord");
    assert_eq!(
        app.streamer.current_dac_flavor(),
        crate::dsp::enhancer::DacHardwareFlavor::ChordMojo2
    );

    // Test :dac schiit command
    app.execute_command(":dac schiit");
    assert_eq!(
        app.streamer.current_dac_flavor(),
        crate::dsp::enhancer::DacHardwareFlavor::SchiitMultibit
    );

    // Test :dac oem command
    app.execute_command(":dac oem");
    assert_eq!(
        app.streamer.current_dac_flavor(),
        crate::dsp::enhancer::DacHardwareFlavor::StockOemPlus
    );

    // Test :dac cycle command
    app.execute_command(":dac cycle");
    assert_eq!(
        app.streamer.current_dac_flavor(),
        crate::dsp::enhancer::DacHardwareFlavor::IfiZenDac
    );

    // Test :dac status command
    app.execute_command(":dac status");
    assert!(app.status_message.contains("Active DAC Mimicker"));

    // Test :dac list command
    app.execute_command(":dac list");
    assert!(app.status_message.contains("Flavors:"));

    // Test global shortcut simulation: Ctrl+D cycles forward
    let key_ctrl_d = crossterm::event::KeyEvent::new(
        KeyCode::Char('d'),
        crossterm::event::KeyModifiers::CONTROL,
    );
    if key_ctrl_d
        .modifiers
        .contains(crossterm::event::KeyModifiers::CONTROL)
        && (key_ctrl_d.code == KeyCode::Char('d') || key_ctrl_d.code == KeyCode::Char('D'))
    {
        let new_flavor = if key_ctrl_d
            .modifiers
            .contains(crossterm::event::KeyModifiers::SHIFT)
        {
            app.streamer.cycle_dac_flavor_reverse()
        } else {
            app.streamer.cycle_dac_flavor()
        };
        app.set_status(&format!("DAC Mimicker: {}", new_flavor.label()));
    }
    assert_eq!(
        app.streamer.current_dac_flavor(),
        crate::dsp::enhancer::DacHardwareFlavor::IbassoDcPro
    );

    // Test global shortcut simulation: Ctrl+Shift+D cycles reverse
    let key_ctrl_shift_d = crossterm::event::KeyEvent::new(
        KeyCode::Char('D'),
        crossterm::event::KeyModifiers::CONTROL | crossterm::event::KeyModifiers::SHIFT,
    );
    if key_ctrl_shift_d
        .modifiers
        .contains(crossterm::event::KeyModifiers::CONTROL)
        && (key_ctrl_shift_d.code == KeyCode::Char('d')
            || key_ctrl_shift_d.code == KeyCode::Char('D'))
    {
        let new_flavor = if key_ctrl_shift_d
            .modifiers
            .contains(crossterm::event::KeyModifiers::SHIFT)
        {
            app.streamer.cycle_dac_flavor_reverse()
        } else {
            app.streamer.cycle_dac_flavor()
        };
        app.set_status(&format!("DAC Mimicker: {}", new_flavor.label()));
    }
    assert_eq!(
        app.streamer.current_dac_flavor(),
        crate::dsp::enhancer::DacHardwareFlavor::IfiZenDac
    );

    // Test F6 cycles forward
    let key_f6 =
        crossterm::event::KeyEvent::new(KeyCode::F(6), crossterm::event::KeyModifiers::NONE);
    let is_dac_f6 = match key_f6.code {
        KeyCode::F(6) => true,
        KeyCode::Char('d') | KeyCode::Char('D')
            if key_f6
                .modifiers
                .contains(crossterm::event::KeyModifiers::CONTROL) =>
        {
            true
        }
        KeyCode::Char('D') | KeyCode::Char('d')
            if key_f6
                .modifiers
                .contains(crossterm::event::KeyModifiers::SHIFT) =>
        {
            true
        }
        KeyCode::Char('D') => true,
        _ => false,
    };
    assert!(is_dac_f6);
    let new_flavor_f6 = app.streamer.cycle_dac_flavor();
    assert_eq!(
        new_flavor_f6,
        crate::dsp::enhancer::DacHardwareFlavor::IbassoDcPro
    );

    // Test Shift+D (KeyCode::Char('D')) cycles forward
    let key_shift_d =
        crossterm::event::KeyEvent::new(KeyCode::Char('D'), crossterm::event::KeyModifiers::NONE);
    let is_dac_shift_d = match key_shift_d.code {
        KeyCode::F(6) => true,
        KeyCode::Char('d') | KeyCode::Char('D')
            if key_shift_d
                .modifiers
                .contains(crossterm::event::KeyModifiers::CONTROL) =>
        {
            true
        }
        KeyCode::Char('D') | KeyCode::Char('d')
            if key_shift_d
                .modifiers
                .contains(crossterm::event::KeyModifiers::SHIFT) =>
        {
            true
        }
        KeyCode::Char('D') => true,
        _ => false,
    };
    assert!(is_dac_shift_d);
    let new_flavor_d = app.streamer.cycle_dac_flavor();
    assert_eq!(
        new_flavor_d,
        crate::dsp::enhancer::DacHardwareFlavor::ChordMojo2
    );
}

#[test]
fn test_chip_detection_command_and_profile() {
    let mut app = App::new_test();
    let prof = app.streamer.hardware_chip_profile();
    assert!(!prof.chip_name.is_empty());
    assert!(!prof.hardware_model.is_empty());

    // Test :chip status command
    app.execute_command(":chip");
    assert!(app.status_message.contains("Audio Hardware:"));
    assert!(app.status_message.contains(&prof.hardware_model));

    // Test :chip rescan command
    app.streamer.selected_output_name = Some("iBasso DC03 Pro".to_string());
    app.execute_command(":chip rescan");
    assert!(app.status_message.contains("Hardware Rescanned:"));
    assert!(app.status_message.contains("iBasso Audio"));
    assert_eq!(
        app.streamer.hardware_chip_profile().recommended_flavor,
        crate::dsp::enhancer::DacHardwareFlavor::IbassoDcPro
    );
}

#[test]
fn test_setup_wizard_command_and_modal() {
    let mut app = App::new_test();
    assert!(!app.setup_modal.is_open);

    app.execute_command(":setup");
    assert!(app.setup_modal.is_open);
    assert!(app.status_message.contains("System Setup"));

    app.setup_modal.handle_key(KeyCode::Esc);
    assert!(!app.setup_modal.is_open);

    // Test :update command
    app.execute_command(":update");
    assert!(app.setup_modal.is_open);
    assert!(app.status_message.contains("self-update"));
}

#[test]
fn test_mastering_suite_dac_card_rendering() {
    let mut app = App::new_test();
    app.active_mode = WorkstationMode::SystemEq;
    app.active_tab = 1; // Mastering Suite

    // Test rendering across different terminal heights (standard, compact, tall)
    for (w, h) in [(140, 36), (100, 22), (180, 50)] {
        let backend = ratatui::backend::TestBackend::new(w, h);
        let mut terminal = ratatui::Terminal::new(backend).unwrap();

        for flavor in crate::dsp::enhancer::DacHardwareFlavor::all() {
            app.streamer.set_dac_flavor(*flavor);
            let draw_res = terminal.draw(|f| {
                app.render(f);
            });
            assert!(
                draw_res.is_ok(),
                "Rendering failed for flavor {:?} at {}x{}",
                flavor,
                w,
                h
            );
        }
    }
}

#[test]
fn test_transducer_aware_gear_commands_and_switching() {
    let mut app = App::new_test();

    // 1. Switch to laptop speakers via command
    app.execute_command(":gear speaker");
    assert_eq!(
        app.gear_profile.form_factor,
        crate::dsp::enhancer::GearFormFactor::BuiltinLaptopSpeakers
    );
    assert!(app.status_message.contains(&app.gear_profile.name));

    // 2. Switch to desktop bookshelf monitors via command
    app.execute_command(":gear bookshelf");
    assert_eq!(
        app.gear_profile.form_factor,
        crate::dsp::enhancer::GearFormFactor::DesktopBookshelfSpeakers
    );
    assert!(app.status_message.contains(&app.gear_profile.name));

    // 3. Switch back to headphones / IEMs
    app.execute_command(":gear headphone");
    assert!(
        app.gear_profile.form_factor != crate::dsp::enhancer::GearFormFactor::BuiltinLaptopSpeakers
    );
    assert!(
        app.gear_profile.form_factor
            != crate::dsp::enhancer::GearFormFactor::DesktopBookshelfSpeakers
    );

    // 4. Test :gear status command
    app.execute_command(":gear");
    assert!(app.status_message.contains("Active Gear:"));

    // 5. Test Step 0 wizard options include 7 choices
    let mut wizard = crate::ui::gear_modal::GearWizardModal::new();
    wizard.open(&app.gear_profile);
    assert_eq!(wizard.current_step, 0);

    // Select option 4 (Built-in Laptop Speakers)
    wizard.selected_option = 4;
    let _ = wizard.handle_key(ratatui::crossterm::event::KeyCode::Enter);
    assert_eq!(
        wizard.form_factor,
        crate::dsp::enhancer::GearFormFactor::BuiltinLaptopSpeakers
    );

    // Reset and select option 5 (Desktop Speakers)
    wizard.current_step = 0;
    wizard.selected_option = 5;
    let _ = wizard.handle_key(ratatui::crossterm::event::KeyCode::Enter);
    assert_eq!(
        wizard.form_factor,
        crate::dsp::enhancer::GearFormFactor::DesktopBookshelfSpeakers
    );
}

#[test]
fn test_routing_tab_redesign_rendering_and_engine_switch() {
    let mut app = App::new_test();
    app.mode_modal.is_open = false;
    app.active_mode = WorkstationMode::SystemEq;
    app.active_tab = 2; // [3] Routing tab

    for (w, h) in [(140, 36), (100, 24), (180, 50)] {
        let backend = ratatui::backend::TestBackend::new(w, h);
        let mut terminal = ratatui::Terminal::new(backend).unwrap();

        for system_wide in [false, true] {
            let _ = app.streamer.set_input_capture(system_wide);
            let draw_res = terminal.draw(|f| {
                app.render(f);
            });
            assert!(
                draw_res.is_ok(),
                "Routing tab render failed for system_wide={} at {}x{}",
                system_wide,
                w,
                h
            );
        }
    }
}

fn routing_fixture() -> App {
    let mut app = App::new_test();
    app.mode_modal.is_open = false;
    app.active_mode = WorkstationMode::SystemEq;
    app.active_tab = 2;
    app.streamer
        .is_running
        .store(true, std::sync::atomic::Ordering::SeqCst);
    app.streamer.sync_mode = SyncMode::Balanced;
    app.hearing_safety.config.safe_limit_db = 75;
    let output = "External headphones with a long device name for testing".to_string();
    app.routing_device_cache = Some((
        Instant::now(),
        output.clone(),
        output.clone(),
        vec![output, "Speakers".into(), "USB DAC".into()],
    ));
    app.routing_cushion_history = vec![100.0; 60].into();
    app.routing_peak_history = vec![-60.0; 60].into();
    app.routing_spl_history = vec![35.0; 60].into();
    app
}

fn routing_preference(preset: Preset, width_percent: u16, height_percent: u16) -> LayoutPreference {
    LayoutPreference {
        preset,
        width_percent,
        height_percent,
        alignment: Alignment::Center,
    }
}

fn routing_frame(app: &mut App, width: u16, height: u16) -> ratatui::buffer::Buffer {
    let mut terminal = Terminal::new(ratatui::backend::TestBackend::new(width, height)).unwrap();
    terminal.draw(|f| app.render(f)).unwrap();
    terminal.backend().buffer().clone()
}

fn routing_row(buffer: &ratatui::buffer::Buffer, y: u16) -> String {
    (0..buffer.area.width)
        .map(|x| buffer[(x, y)].symbol())
        .collect()
}

#[test]
fn test_routing_original_wide_baseline() {
    let mut app = routing_fixture();
    let frame = routing_frame(&mut app, 240, 76);
    let hb = &app.system_eq_hitboxes;
    assert_eq!(hb.routing_hearing_card, Rect::new(0, 22, 120, 53));
    assert_eq!(hb.routing_device_rows.len(), 3);
    assert_eq!(
        hb.routing_device_rows[0].0,
        app.routing_device_cache.as_ref().unwrap().1
    );
    assert_eq!(frame[(125, 10)].symbol(), "╭");
    assert_eq!(frame[(120, 22)].symbol(), "╭");
    assert!(routing_row(&frame, 73).contains("Adjust Estimate"));
    for (x, y) in [(0, 43), (120, 48)] {
        assert_ne!(frame[(x + 72, y)].symbol(), " ");
        assert_eq!(frame[(x + 73, y)].symbol(), " ");
    }
    assert!(routing_row(&frame, 72).contains("45dB"));
    app.hearing_safety.config.show_digital_view = true;
    app.streamer
        .is_paused
        .store(true, std::sync::atomic::Ordering::SeqCst);
    let frame = routing_frame(&mut app, 240, 76);
    assert!(routing_row(&frame, 72).contains("Quiet"));
    assert_ne!(frame[(72, 72)].symbol(), " ");
    assert_eq!(frame[(73, 72)].symbol(), " ");
    assert!(routing_row(&frame, 73).contains("Paused"));
}

#[test]
fn test_routing_original_threshold_crossing() {
    use crate::dsp::hearing_safety::HearingLevelZone;
    let mut app = routing_fixture();
    app.routing_spl_history = (0..60).map(|i| if i < 30 { 55.0 } else { 88.0 }).collect();
    app.hearing_safety.zone = HearingLevelZone::TooLoud;
    app.hearing_safety.smoothed_spl_db = Some(88.0);
    let frame = routing_frame(&mut app, 240, 76);
    assert_eq!(frame[(72, 30)].fg, app.theme.error);
    assert_eq!(frame[(9, 68)].fg, app.theme.success);
    assert!(routing_row(&frame, 73).contains("Loud"));
    assert!(app.system_eq_hitboxes.routing_hearing_lower_btn.width > 0);
}

#[test]
#[ignore = "Manual comparison of Audio Output render time and terminal captures"]
fn capture_routing_layouts() {
    let mut app = routing_fixture();
    // Keep slow debug runs from replacing the fixture with live OS devices.
    let draw = |frame: &mut ratatui::Frame<'_>, app: &mut App| {
        app.routing_device_cache.as_mut().unwrap().0 = Instant::now();
        app.render(frame);
    };
    for (width, height) in [(240, 76), (320, 100)] {
        let mut terminal =
            Terminal::new(ratatui::backend::TestBackend::new(width, height)).unwrap();
        for pref in [
            routing_preference(Preset::Original, 100, 100),
            routing_preference(Preset::Auto, 100, 100),
            routing_preference(Preset::Full, 100, 100),
            routing_preference(Preset::Custom, 100, 65),
        ] {
            app.layout_settings
                .set_fixture(LayoutTarget::AudioOutput, pref);
            terminal.draw(|f| draw(f, &mut app)).unwrap();
            let start = Instant::now();
            for _ in 0..100 {
                terminal.draw(|f| draw(f, &mut app)).unwrap();
            }
            eprintln!(
                "{:?} {width} × {height} mean draw time: {:?}",
                pref.preset,
                start.elapsed() / 100
            );
            let buffer = terminal.backend().buffer();
            for y in 0..buffer.area.height {
                println!("{}", routing_row(buffer, y));
            }
        }
    }
}

#[test]
fn layout_routing_verification_matrix() {
    use crate::dsp::hearing_safety::HearingLevelZone;
    let mut app = routing_fixture();
    app.hearing_safety.zone = HearingLevelZone::TooLoud;
    app.hearing_safety.smoothed_spl_db = Some(88.0);
    for (width, height) in [
        (80, 20),
        (100, 24),
        (140, 36),
        (151, 43),
        (153, 43),
        (180, 50),
        (240, 76),
        (320, 100),
    ] {
        for preset in [Preset::Original, Preset::Auto, Preset::Full, Preset::Custom] {
            let pref = routing_preference(preset, 100, 65);
            app.layout_settings
                .set_fixture(LayoutTarget::AudioOutput, pref);
            for aspect in [1.6, 2.0, 2.4] {
                app.routing_cell_aspect = aspect;
                let frame = routing_frame(&mut app, width, height);
                let hb = &app.system_eq_hitboxes;
                let group = hb.routing_group;
                assert!(group.y >= 6 && group.bottom() < height);
                assert!(group.right() <= width);
                if preset == Preset::Original {
                    assert_eq!(group, Rect::new(0, 6, width, height - 7));
                } else if width < 110 {
                    assert!(hb.routing_actions_btn.width > 0);
                    assert!(hb.routing_device_rows.is_empty());
                } else {
                    assert!(hb.routing_pause_btn.width > 0);
                    assert!(hb.routing_advanced_btn.width > 0);
                    assert!(hb.routing_resync_btn.width > 0);
                    assert_eq!(hb.routing_hearing_card.x, group.x);
                    assert_eq!(hb.routing_hearing_card.bottom(), group.bottom());
                }
                assert!((0..height).any(|y| routing_row(&frame, y).contains("Loud")));
            }
        }
    }
    assert!(!app.layout_settings.test_path().exists());
}

#[test]
fn layout_digital_warning_survives_stacked_and_paired_resizes() {
    use crate::dsp::hearing_safety::HearingLevelZone;
    let mut app = routing_fixture();
    app.hearing_safety.config.show_digital_view = true;
    app.layout_settings.set_fixture(
        LayoutTarget::AudioOutput,
        routing_preference(Preset::Auto, 100, 100),
    );
    for zone in [HearingLevelZone::TooLoud, HearingLevelZone::GettingLoud] {
        app.hearing_safety.zone = zone;
        for width in [49, 89, 90, 240] {
            let frame = routing_frame(&mut app, width, 50);
            let adjust = app.system_eq_hitboxes.routing_hearing_adjust_btn;
            let footer = routing_row(&frame, adjust.y);
            assert!(footer.contains(zone.label()));
            assert_eq!(frame[(adjust.x, adjust.y)].symbol(), "[");
            assert_eq!(frame[(adjust.right() - 1, adjust.y)].symbol(), "]");
        }
    }
}

#[test]
fn layout_routing_controls_match_both_edges_at_an_offset() {
    use crate::ui::keybinds_modal::rect_contains;
    use crossterm::event::MouseEventKind::Down as Click;
    let mut app = routing_fixture();
    app.layout_settings.set_fixture(
        LayoutTarget::AudioOutput,
        routing_preference(Preset::Custom, 75, 65),
    );
    let frame = routing_frame(&mut app, 240, 76);
    let hb = app.system_eq_hitboxes.clone();
    let mut buttons = vec![
        hb.routing_mode_sys,
        hb.routing_mode_app,
        hb.routing_advanced_btn,
        hb.routing_resync_btn,
        hb.routing_pause_btn,
    ];
    buttons.extend(hb.routing_device_rows.iter().map(|(_, rect)| *rect));
    for rect in &buttons {
        assert!(rect.width > 0 && rect.x >= hb.routing_group.x);
        assert!(rect.right() <= hb.routing_group.right());
        for x in [rect.x, rect.right() - 1] {
            assert_eq!(
                buttons
                    .iter()
                    .filter(|r| rect_contains(**r, x, rect.y))
                    .count(),
                1
            );
        }
        assert!(!rect_contains(*rect, rect.x - 1, rect.y));
        assert!(!rect_contains(*rect, rect.right(), rect.y));
        if !hb.routing_device_rows.iter().any(|(_, row)| row == rect) {
            assert_eq!(frame[(rect.right() - 1, rect.y)].symbol(), "]");
        }
    }
    let paused = app.streamer.is_paused();
    let button = hb.routing_pause_btn;
    for x in [button.x, button.right() - 1] {
        layout_mouse(
            &mut app,
            Rect::new(x, button.y, 1, 1),
            Click(MouseButton::Left),
        );
    }
    assert_eq!(app.streamer.is_paused(), paused);
    layout_mouse(
        &mut app,
        Rect::new(button.right(), button.y, 1, 1),
        Click(MouseButton::Left),
    );
    assert_eq!(app.streamer.is_paused(), paused);
}

#[test]
fn test_routing_responsive_guides_and_footers() {
    let mut app = routing_fixture();
    for (mode, top, rows) in [
        (routing_preference(Preset::Auto, 100, 100), 18, 25),
        (routing_preference(Preset::Full, 100, 100), 6, 50),
        (routing_preference(Preset::Custom, 100, 65), 18, 26),
    ] {
        app.layout_settings
            .set_fixture(LayoutTarget::AudioOutput, mode);
        app.hearing_safety.config.show_digital_view = false;
        let frame = routing_frame(&mut app, 240, 76);
        let chart = top + 16;
        let footer = chart + rows + 1;
        assert_eq!(frame[(120, top + 4)].symbol(), "╭");
        assert_eq!(frame[(120, chart)].symbol(), "╭");
        assert_eq!(app.system_eq_hitboxes.routing_hearing_adjust_btn.y, footer);
        assert!(routing_row(&frame, footer).contains("Adjust Estimate"));
        assert!(routing_row(&frame, footer).contains("Stability"));
        for (x, axis) in [(0, "┼"), (120, "┤")] {
            let guide = (chart + 1..footer)
                .find(|&y| {
                    frame[(x + 8, y)].symbol() == axis && frame[(x + 117, y)].symbol() != " "
                })
                .unwrap();
            assert_eq!(frame[(x + 118, guide)].symbol(), " ");
        }
        app.hearing_safety.config.show_digital_view = true;
        let digital = routing_frame(&mut app, 240, 76);
        assert!(routing_row(&digital, footer - 1).contains("Quiet"));
        assert_ne!(digital[(117, footer - 1)].symbol(), " ");
        assert_eq!(digital[(118, footer - 1)].symbol(), " ");
    }
}

#[test]
fn test_routing_resize_clears_hidden_buttons_and_ignores_margins() {
    use crossterm::event::MouseEventKind;
    let mut app = routing_fixture();
    app.layout_settings.set_fixture(
        LayoutTarget::AudioOutput,
        routing_preference(Preset::Custom, 75, 65),
    );
    routing_frame(&mut app, 240, 76);
    let hb = &app.system_eq_hitboxes;
    assert_eq!(hb.routing_group, Rect::new(30, 18, 180, 45));
    let adjust = hb.routing_hearing_adjust_btn;
    let click = |column, row, button| MouseEvent {
        kind: MouseEventKind::Down(button),
        column,
        row,
        modifiers: KeyModifiers::NONE,
    };
    app.handle_mouse_event(click(2, 30, MouseButton::Right));
    assert!(app.context_menu.is_none());
    app.handle_mouse_event(click(adjust.x, adjust.y, MouseButton::Left));
    assert!(app.hearing_modal.is_open);
    app.hearing_modal.is_open = false;
    app.layout_settings.set_fixture(
        LayoutTarget::AudioOutput,
        routing_preference(Preset::Auto, 100, 100),
    );
    routing_frame(&mut app, 100, 24);
    let hb = &app.system_eq_hitboxes;
    assert_eq!(hb.routing_hearing_card, Rect::default());
    assert_eq!(hb.routing_auto_btn, Rect::default());
    assert_eq!(hb.routing_advanced_btn, Rect::default());
    assert_eq!(hb.routing_resync_btn, Rect::default());
    assert!(hb.routing_device_rows.is_empty());
    assert!(hb.routing_hearing_adjust_btn.width > 0);
    app.handle_tab_key(KeyCode::Char('.'));
    assert_eq!(
        app.context_menu.as_ref().unwrap().target,
        ContextTarget::AudioOutput
    );
    app.context_menu = None;
    routing_frame(&mut app, 70, 40);
    let hb = &app.system_eq_hitboxes;
    assert_eq!(hb.routing_actions_btn, Rect::default());
    assert!(hb.routing_pause_btn.width > 0);
    assert!(hb.routing_refresh_btn.width > 0);
    assert!(hb.routing_advanced_btn.width > 0);
    assert!(hb.routing_resync_btn.width > 0);
    assert!(hb.routing_hearing_card.y > hb.routing_pause_btn.y);
    routing_frame(&mut app, 90, 27);
    let hb = &app.system_eq_hitboxes;
    assert!(hb.routing_advanced_btn.width > 0);
    assert!(hb.routing_resync_btn.width > 0);
    assert!(hb.routing_refresh_btn.width > 0);
    assert!(hb.routing_pause_btn.width > 0);
    assert_eq!(hb.routing_hearing_card.width, 49);
}

#[test]
fn test_routing_mode_does_not_change_sound_enhancer() {
    let mut app = routing_fixture();
    app.active_tab = 1;
    let original = routing_frame(&mut app, 160, 40);
    app.layout_settings.set_fixture(
        LayoutTarget::AudioOutput,
        routing_preference(Preset::Auto, 100, 100),
    );
    let auto = routing_frame(&mut app, 160, 40);
    assert_eq!(original, auto);
}

async fn layout_keys(app: &mut App, codes: &[KeyCode]) {
    for &code in codes {
        let key = crossterm::event::KeyEvent::new(code, KeyModifiers::NONE);
        assert!(matches!(
            app.handle_key_event(key).await,
            KeyOutcome::Continue
        ));
    }
}

fn layout_mouse(app: &mut App, position: Rect, kind: crossterm::event::MouseEventKind) {
    assert!(position.width > 0);
    app.handle_mouse_event(MouseEvent {
        kind,
        column: position.x,
        row: position.y,
        modifiers: KeyModifiers::NONE,
    });
}

fn layout_label(frame: &ratatui::buffer::Buffer, label: &str) -> Rect {
    for y in 0..frame.area.height {
        let row = routing_row(frame, y);
        if let Some(index) = row.find(label) {
            return Rect::new(row[..index].chars().count() as u16, y, 1, 1);
        }
    }
    panic!("Missing layout control {label}");
}

#[tokio::test]
async fn layout_selectors_confirm_changes_and_keep_the_live_tab() {
    use crossterm::event::MouseEventKind::Down as Click;
    use KeyCode::*;
    let mut app = routing_fixture();
    let path = app.layout_settings.test_path().to_owned();
    app.execute_command(":layout");
    let frame = routing_frame(&mut app, 240, 76);
    layout_mouse(
        &mut app,
        layout_label(&frame, "Workstation ["),
        Click(MouseButton::Left),
    );
    layout_keys(&mut app, &[Down]).await;
    let choices = routing_frame(&mut app, 240, 76);
    layout_mouse(
        &mut app,
        layout_label(&choices, "▸ Downloads"),
        Click(MouseButton::Left),
    );
    assert_eq!(
        app.layout_modal.as_ref().unwrap().target,
        LayoutTarget::Queue
    );
    for target in LayoutTarget::DOWNLOADS.into_iter().skip(1) {
        layout_keys(&mut app, &[Right]).await;
        assert_eq!(app.layout_modal.as_ref().unwrap().target, target);
    }
    layout_keys(&mut app, &[Tab, Right, BackTab, Left]).await;
    let prompt = routing_frame(&mut app, 240, 76);
    layout_label(&prompt, "Save changes to Player?");
    layout_label(&prompt, "[ Discard ]");
    layout_keys(&mut app, &[Enter]).await;
    assert_eq!(
        app.layout_modal.as_ref().unwrap().target,
        LayoutTarget::Player
    );
    assert_eq!(
        app.layout_modal.as_ref().unwrap().draft.preset,
        Preset::Balanced
    );
    assert!(!path.exists());
    layout_keys(&mut app, &[BackTab, Left, Tab, Enter]).await;
    assert_eq!(
        app.layout_modal.as_ref().unwrap().target,
        LayoutTarget::Editor
    );
    assert_eq!(
        app.layout_settings.resolve(LayoutTarget::Player).preset,
        Preset::Balanced
    );
    layout_keys(&mut app, &[Tab, Right, BackTab, Left, BackTab, Enter]).await;
    assert_eq!(
        app.layout_modal.as_ref().unwrap().target,
        LayoutTarget::EqLab
    );
    assert_eq!(
        app.layout_settings.resolve(LayoutTarget::Editor),
        LayoutPreference::default()
    );
    layout_keys(&mut app, &[BackTab, Right]).await;
    let stream = routing_frame(&mut app, 240, 76);
    layout_label(&stream, "Tab         Main view");
    layout_label(&stream, "Available 240 × 68");
    layout_keys(&mut app, &[BackTab, Right]).await;
    for target in LayoutTarget::EQ {
        assert_eq!(app.layout_modal.as_ref().unwrap().target, target);
        layout_keys(&mut app, &[Right]).await;
    }
    layout_keys(&mut app, &[Esc]).await;
    assert_eq!(app.live_target(), LayoutTarget::AudioOutput);
    assert_eq!(
        app.layout_settings.resolve(LayoutTarget::AudioOutput),
        LayoutPreference::default()
    );
    std::fs::remove_dir_all(path.parent().unwrap()).unwrap();
}

#[tokio::test]
async fn layout_preview_every_target_at_an_offset_preserves_selections() {
    use KeyCode::*;
    let mut app = routing_fixture();
    app.selected_band = 4;
    app.downloader.editor.view_start = 0.25;
    app.downloader.queue.list_state.select(Some(2));
    app.downloader.library.list_state.select(Some(3));
    app.streaming_hub.queue_list_state.select(Some(4));
    let category = app.mastering_category;
    let selected = app.mastering_preset_list_state.clone();
    let pref = routing_preference(Preset::Custom, 75, 65);
    app.execute_command(":layout");
    for workstation in LayoutTarget::WORKSTATIONS {
        for &target in LayoutTarget::tabs(workstation) {
            app.layout_modal
                .as_mut()
                .unwrap()
                .switch(target, pref, None);
            let dialog = routing_frame(&mut app, 240, 76);
            layout_mouse(
                &mut app,
                layout_label(&dialog, "[ Preview ]"),
                crossterm::event::MouseEventKind::Down(MouseButton::Left),
            );
            let frame = routing_frame(&mut app, 240, 76);
            let (navigation, body) = app.scaled_workspace.unwrap();
            assert_eq!(navigation.width, 240);
            assert_eq!(body.x, 30);
            assert_eq!(body.width, 180);
            assert_eq!(
                body.height,
                match workstation {
                    WorkstationMode::SystemEq => 45,
                    WorkstationMode::Downloader => 46,
                    WorkstationMode::StreamingHub => 44,
                }
            );
            assert!(matches!(frame[(body.x, body.y)].symbol(), "╭" | "┌"));
            assert_eq!(frame[(body.x - 1, body.y)].symbol(), " ");
            assert_eq!(app.live_target(), LayoutTarget::AudioOutput);
            assert_eq!(app.selected_band, 4);
            assert_eq!(app.mastering_category, category);
            assert_eq!(app.mastering_preset_list_state, selected);
            assert_eq!(app.downloader.editor.view_start, 0.25);
            assert_eq!(app.downloader.queue.list_state.selected(), Some(2));
            assert_eq!(app.downloader.library.list_state.selected(), Some(3));
            assert_eq!(app.streaming_hub.queue_list_state.selected(), Some(4));
            layout_keys(&mut app, &[Esc]).await;
        }
    }
    layout_keys(&mut app, &[Esc]).await;
    assert!(!app.layout_settings.test_path().exists());
}

#[tokio::test]
async fn layout_preview_inactive_tab_restores_navigation_and_blocks_stale_clicks() {
    use crossterm::event::MouseEventKind::Down as Click;
    use KeyCode::*;
    let mut app = routing_fixture();
    app.active_mode = WorkstationMode::Downloader;
    app.downloader.active_tab = crate::ui::downloader::DownloaderTab::Visuals;
    app.downloader.player.set_volume_pct(40);
    app.execute_command(":layout");
    layout_keys(&mut app, &[BackTab, BackTab, Left, Right, Right]).await;
    let frame = routing_frame(&mut app, 240, 76);
    layout_label(&frame, "Available 240 × 69");
    layout_mouse(
        &mut app,
        layout_label(&frame, "[ Preview ]"),
        Click(MouseButton::Left),
    );
    let preview = routing_frame(&mut app, 240, 76);
    layout_label(&preview, "Audio Path");
    let pause = app.system_eq_hitboxes.routing_pause_btn;
    let paused = app.streamer.is_paused();
    layout_mouse(&mut app, pause, Click(MouseButton::Left));
    layout_keys(&mut app, &[Char(' '), Char('1'), Esc, Esc]).await;
    assert_eq!(app.live_target(), LayoutTarget::Player);
    assert_eq!(app.streamer.is_paused(), paused);
    assert_eq!(app.downloader.player.volume_pct(), 40);
    layout_mouse(&mut app, pause, Click(MouseButton::Right));
    assert!(app.context_menu.is_none());
    let live = routing_frame(&mut app, 240, 76);
    layout_label(&live, "Audio Player & Live Spectrum");
    assert_eq!(app.system_eq_hitboxes.routing_pause_btn, Rect::default());
    assert!(!app.layout_settings.test_path().exists());
}

#[test]
fn layout_scaled_eq_player_and_visualizer_use_absolute_hitboxes() {
    use crossterm::event::MouseEventKind::{Down as Click, ScrollUp};
    let mut app = routing_fixture();
    let custom = routing_preference(Preset::Custom, 75, 65);
    for target in [
        LayoutTarget::GraphicEq,
        LayoutTarget::Visuals,
        LayoutTarget::StreamMain,
    ] {
        app.layout_settings.set_fixture(target, custom);
    }
    app.active_tab = 0;
    routing_frame(&mut app, 240, 76);
    let band = app.system_eq_hitboxes.eq_band_cols[3];
    assert!(band.x > 30 && band.y > 18);
    layout_mouse(
        &mut app,
        Rect::new(band.x, band.y + 2, 1, 1),
        Click(MouseButton::Left),
    );
    assert_eq!(app.selected_band, 3);
    assert_eq!(app.band_gains[3], 12.0);
    layout_mouse(&mut app, Rect::new(1, band.y, 1, 1), ScrollUp);
    assert_eq!(app.band_gains[3], 12.0);
    app.active_tab = 4;
    routing_frame(&mut app, 240, 76);
    let wide = app.system_eq_hitboxes.visuals_area;
    assert_eq!(wide, Rect::new(30, 18, 180, 45));
    routing_frame(&mut app, 140, 36);
    let smaller = app.system_eq_hitboxes.visuals_area;
    assert_eq!(smaller, Rect::new(17, 11, 105, 19));
    assert!(app
        .visuals
        .tile_at(wide.right() - 1, wide.bottom() - 1)
        .is_none());
    app.active_mode = WorkstationMode::StreamingHub;
    routing_frame(&mut app, 240, 76);
    let hb = app.streaming_hub.hitboxes.clone();
    assert_eq!(hb.search_bar, Rect::new(0, 3, 240, 4));
    assert!(hb.vol_bar.x > 30 && hb.vol_bar.y > 19);
    layout_mouse(&mut app, hb.vol_bar, Click(MouseButton::Left));
    assert_eq!(app.downloader.player.volume_pct(), 0);
    let end = Rect::new(hb.vol_bar.right() - 1, hb.vol_bar.y, 1, 1);
    layout_mouse(&mut app, end, Click(MouseButton::Left));
    assert_eq!(app.downloader.player.volume_pct(), 100);
    let mode = app.streaming_hub.viz_mode;
    layout_mouse(&mut app, hb.viz_area, Click(MouseButton::Left));
    assert_eq!(app.streaming_hub.viz_mode, mode.next());
    routing_frame(&mut app, 100, 24);
    assert!(!crate::ui::keybinds_modal::rect_contains(
        app.streaming_hub.hitboxes.vol_bar,
        end.x,
        end.y
    ));
}

#[tokio::test]
async fn layout_command_preview_cancel_apply_restart_and_reset() {
    use crossterm::event::MouseEventKind::Down as Click;
    use KeyCode::*;
    let mut app = routing_fixture();
    let path = app.layout_settings.test_path().to_owned();
    let expected = routing_preference(Preset::Custom, 100, 65);
    for apply in [false, true] {
        layout_keys(&mut app, &[Char(':')]).await;
        for c in "layout".chars() {
            layout_keys(&mut app, &[Char(c)]).await;
        }
        layout_keys(&mut app, &[Enter]).await;
        assert_eq!(app.active_modal(), Some(ActiveModal::Layout));
        routing_frame(&mut app, 240, 76);
        layout_keys(
            &mut app,
            &[Tab, Tab, Left, Left, Left, Left, Left, Left, Left],
        )
        .await;
        let frame = routing_frame(&mut app, 240, 76);
        assert_eq!(app.layout_modal.as_ref().unwrap().draft, expected);
        layout_label(&frame, "Effective 240 × 45");
        layout_keys(&mut app, &[Tab, Tab, Enter]).await;
        let preview = routing_frame(&mut app, 240, 76);
        assert!(routing_row(&preview, 75).contains("100% × 65%"));
        assert_eq!(
            app.system_eq_hitboxes.routing_group,
            Rect::new(0, 18, 240, 45)
        );
        let pause = app.system_eq_hitboxes.routing_pause_btn;
        let device = app.system_eq_hitboxes.routing_device_rows[0].1;
        let paused = app.streamer.is_paused();
        let output = app.streamer.active_output_name();
        layout_mouse(&mut app, pause, Click(MouseButton::Left));
        layout_mouse(&mut app, device, Click(MouseButton::Left));
        layout_keys(&mut app, &[Char(' '), Char('1'), Char('q')]).await;
        assert_eq!(app.streamer.is_paused(), paused);
        assert_eq!(app.streamer.active_output_name(), output);
        assert!(!app.exit_confirm.is_open);
        assert_eq!(app.active_tab, 2);
        assert_eq!(app.active_mode, WorkstationMode::SystemEq);
        routing_frame(&mut app, 100, 24);
        assert_eq!(app.layout_modal.as_ref().unwrap().draft, expected);
        assert_eq!(app.system_eq_hitboxes.routing_pause_btn, Rect::default());
        routing_frame(&mut app, 240, 76);
        layout_keys(&mut app, &[Down]).await;
        assert_eq!(app.layout_modal.as_ref().unwrap().draft.height_percent, 60);
        layout_keys(&mut app, &[Up, Esc]).await;
        assert_eq!(app.layout_modal.as_ref().unwrap().draft, expected);
        assert!(!path.exists());
        if apply {
            layout_keys(&mut app, &[Tab, Tab, Tab, Enter]).await;
        } else {
            layout_keys(&mut app, &[Esc]).await;
            assert!(!path.exists());
        }
        assert!(app.layout_modal.is_none());
        assert_eq!(app.system_eq_hitboxes.routing_pause_btn, Rect::default());
    }
    let mut restarted = routing_fixture();
    restarted.layout_settings = LayoutSettings::load_from(path.clone());
    let bytes = std::fs::read(&path).unwrap();
    routing_frame(&mut restarted, 100, 24);
    routing_frame(&mut restarted, 240, 76);
    assert_eq!(
        restarted.system_eq_hitboxes.routing_group,
        Rect::new(0, 18, 240, 45)
    );
    assert_eq!(std::fs::read(&path).unwrap(), bytes);
    restarted.execute_command(":layout");
    let frame = routing_frame(&mut restarted, 240, 76);
    layout_mouse(
        &mut restarted,
        layout_label(&frame, "Reset this tab"),
        Click(MouseButton::Left),
    );
    assert_eq!(std::fs::read(&path).unwrap(), bytes);
    let frame = routing_frame(&mut restarted, 240, 76);
    layout_mouse(
        &mut restarted,
        layout_label(&frame, "[ Apply ]"),
        Click(MouseButton::Left),
    );
    assert_eq!(
        LayoutSettings::load_from(path.clone()).resolve(LayoutTarget::AudioOutput),
        LayoutPreference::default()
    );
    std::fs::remove_dir_all(path.parent().unwrap()).unwrap();
}

#[tokio::test]
async fn layout_context_dropdown_mouse_and_hearing_priority() {
    use crossterm::event::MouseEventKind::{Down as Click, ScrollDown};
    use KeyCode::*;
    let mut app = routing_fixture();
    routing_frame(&mut app, 240, 76);
    let card = app.system_eq_hitboxes.routing_hearing_card;
    layout_mouse(&mut app, card, Click(MouseButton::Right));
    assert_eq!(
        app.context_menu.as_ref().unwrap().selected_action(),
        Some(ContextAction::OpenLayout)
    );
    layout_keys(&mut app, &[Enter, Enter, Down, Esc]).await;
    assert_eq!(
        app.layout_modal.as_ref().unwrap().draft.preset,
        Preset::Original
    );
    layout_keys(&mut app, &[Enter]).await;
    let choices = routing_frame(&mut app, 240, 76);
    layout_mouse(
        &mut app,
        layout_label(&choices, "▸ Original"),
        Click(MouseButton::Left),
    );
    layout_keys(&mut app, &[Right]).await;
    let frame = routing_frame(&mut app, 240, 76);
    assert_eq!(
        app.layout_modal.as_ref().unwrap().draft.preset,
        Preset::Auto
    );
    layout_mouse(&mut app, layout_label(&frame, "Width"), ScrollDown);
    assert_eq!(
        app.layout_modal.as_ref().unwrap().draft.preset,
        Preset::Auto
    );
    layout_mouse(
        &mut app,
        layout_label(&frame, "[−]"),
        Click(MouseButton::Left),
    );
    let draft = app.layout_modal.as_ref().unwrap().draft;
    assert_eq!(draft, routing_preference(Preset::Custom, 95, 65));
    let frame = routing_frame(&mut app, 240, 76);
    layout_mouse(&mut app, layout_label(&frame, "Width"), ScrollDown);
    assert_eq!(app.layout_modal.as_ref().unwrap().draft.width_percent, 90);
    layout_mouse(
        &mut app,
        layout_label(&frame, "[ Preview ]"),
        Click(MouseButton::Left),
    );
    app.hearing_safety.zone = crate::dsp::hearing_safety::HearingLevelZone::TooLoud;
    let preview = routing_frame(&mut app, 240, 76);
    layout_mouse(
        &mut app,
        layout_label(&preview, "Too loud"),
        Click(MouseButton::Left),
    );
    assert_eq!(app.active_modal(), Some(ActiveModal::HearingSafety));
    layout_keys(&mut app, &[Esc]).await;
    assert_eq!(app.active_modal(), Some(ActiveModal::Layout));
    assert!(app.layout_modal.as_ref().unwrap().preview().is_some());
    layout_keys(&mut app, &[Esc, Esc]).await;
    assert!(app.layout_modal.is_none());
}

#[tokio::test]
async fn layout_failed_apply_retains_draft_and_retries() {
    use KeyCode::*;
    let mut app = routing_fixture();
    let path = app.layout_settings.test_path().to_owned();
    let parent = path.parent().unwrap();
    app.execute_command(":layout");
    routing_frame(&mut app, 80, 20);
    layout_keys(&mut app, &[Right, BackTab, BackTab, BackTab]).await;
    let draft = app.layout_modal.as_ref().unwrap().draft;
    std::fs::write(parent, b"blocked").unwrap();
    layout_keys(&mut app, &[Enter]).await;
    assert_eq!(app.layout_modal.as_ref().unwrap().draft, draft);
    assert!(app.layout_modal.as_ref().unwrap().error.is_some());
    assert_eq!(
        app.layout_settings.resolve(LayoutTarget::AudioOutput),
        LayoutPreference::default()
    );
    std::fs::remove_file(parent).unwrap();
    layout_keys(&mut app, &[Enter]).await;
    assert!(app.layout_modal.is_none());
    assert_eq!(
        app.layout_settings.resolve(LayoutTarget::AudioOutput),
        draft
    );
    std::fs::remove_dir_all(parent).unwrap();
}

#[test]
fn test_ui_redesign_all_workspaces_render_with_keybinds_button_and_workspace_pills() {
    let mut app = App::new_test();
    app.mode_modal.is_open = false;

    for mode in [
        WorkstationMode::Downloader,
        WorkstationMode::SystemEq,
        WorkstationMode::StreamingHub,
    ] {
        app.active_mode = mode;
        for (w, h) in [(140u16, 40u16), (90u16, 26u16)] {
            let backend = ratatui::backend::TestBackend::new(w, h);
            let mut terminal = ratatui::Terminal::new(backend).unwrap();
            terminal.draw(|f| app.render(f)).unwrap();

            assert!(
                app.keybinds_btn_rect.width > 0,
                "[ Keybinds ] button hitbox missing for {:?} at {}x{}",
                mode,
                w,
                h
            );
            assert!(
                app.header_mode_hitboxes.len() == 3,
                "Expected 3 clickable workspace pills for {:?} at {}x{}",
                mode,
                w,
                h
            );
        }
    }
}

#[test]
fn test_ui_redesign_mouse_click_keybinds_and_search_modal_controls() {
    let mut app = App::new_test();
    app.mode_modal.is_open = false;
    app.active_mode = WorkstationMode::Downloader;

    let backend = ratatui::backend::TestBackend::new(140, 40);
    let mut terminal = ratatui::Terminal::new(backend).unwrap();
    terminal.draw(|f| app.render(f)).unwrap();

    // 1. Left-click bottom `[ Keybinds ]` button opens Keybinds popup on Downloads tab
    let kb_rect = app.keybinds_btn_rect;
    app.handle_mouse_event(MouseEvent {
        kind: MouseEventKind::Down(MouseButton::Left),
        column: kb_rect.x + 1,
        row: kb_rect.y,
        modifiers: KeyModifiers::NONE,
    });
    assert!(app.keybinds_modal.is_open);
    assert_eq!(app.keybinds_modal.category, KeybindsCategory::Downloads);

    // Render modal to populate Close button hitbox, then click Close
    terminal.draw(|f| app.render(f)).unwrap();
    let close_rect = app
        .keybinds_modal
        .hitboxes
        .iter()
        .find(|(_, h)| *h == KeybindsHit::Close)
        .map(|(r, _)| *r)
        .expect("Close button hitbox must exist");
    app.handle_mouse_event(MouseEvent {
        kind: MouseEventKind::Down(MouseButton::Left),
        column: close_rect.x + 1,
        row: close_rect.y,
        modifiers: KeyModifiers::NONE,
    });
    assert!(!app.keybinds_modal.is_open);

    // 2. Click `[ + Search & Download (S) ]` button opens unified modal
    let search_btn = app.downloader.hitboxes.btn_search_download;
    assert!(search_btn.width > 0);
    app.handle_mouse_event(MouseEvent {
        kind: MouseEventKind::Down(MouseButton::Left),
        column: search_btn.x + 1,
        row: search_btn.y,
        modifiers: KeyModifiers::NONE,
    });
    assert!(app.downloader.adv_search.is_open);

    // Render unified modal and click Format Next, Source Mode Lossless, Lyrics Toggle
    terminal.draw(|f| app.render(f)).unwrap();
    let initial_quality = app.downloader.selected_quality;
    let initial_lyrics = app.downloader.download_lyrics;
    let fmt_next = app.downloader.hitboxes.search_format_next;
    let mode_lossless = app.downloader.hitboxes.search_mode_lossless;
    let lyr_btn = app.downloader.hitboxes.search_lyrics_toggle;

    app.handle_mouse_event(MouseEvent {
        kind: MouseEventKind::Down(MouseButton::Left),
        column: fmt_next.x + 1,
        row: fmt_next.y,
        modifiers: KeyModifiers::NONE,
    });
    assert_eq!(app.downloader.selected_quality, initial_quality.next());

    app.handle_mouse_event(MouseEvent {
        kind: MouseEventKind::Down(MouseButton::Left),
        column: mode_lossless.x + 1,
        row: mode_lossless.y,
        modifiers: KeyModifiers::NONE,
    });
    assert_eq!(
        app.downloader.adv_search.target_engine,
        crate::ui::AcquisitionPolicy::LosslessOnly
    );

    app.handle_mouse_event(MouseEvent {
        kind: MouseEventKind::Down(MouseButton::Left),
        column: lyr_btn.x + 1,
        row: lyr_btn.y,
        modifiers: KeyModifiers::NONE,
    });
    assert_eq!(app.downloader.download_lyrics, !initial_lyrics);
}

#[test]
fn test_ui_redesign_right_click_context_menus_on_downloader_and_release_picker() {
    let mut app = App::new_test();
    app.mode_modal.is_open = false;
    app.active_mode = WorkstationMode::Downloader;

    let backend = ratatui::backend::TestBackend::new(140, 40);
    let mut terminal = ratatui::Terminal::new(backend).unwrap();
    terminal.draw(|f| app.render(f)).unwrap();

    // 1. Right-click empty Downloader canvas -> opens DownloaderCanvas menu
    app.handle_mouse_event(MouseEvent {
        kind: MouseEventKind::Down(MouseButton::Right),
        column: 30,
        row: 12,
        modifiers: KeyModifiers::NONE,
    });
    assert!(app.context_menu.is_some());

    // Render context menu and left-click "New Search & Download"
    terminal.draw(|f| app.render(f)).unwrap();
    let search_item_rect = app
        .context_menu
        .as_ref()
        .unwrap()
        .hitboxes
        .iter()
        .find(|(_, _, act)| *act == ContextAction::OpenSearchModal)
        .map(|(r, _, _)| *r)
        .expect("OpenSearchModal context action must exist");
    app.handle_mouse_event(MouseEvent {
        kind: MouseEventKind::Down(MouseButton::Left),
        column: search_item_rect.x + 1,
        row: search_item_rect.y,
        modifiers: KeyModifiers::NONE,
    });
    assert!(app.context_menu.is_none());
    assert!(app.downloader.adv_search.is_open);

    // 2. Open Release Picker with 2 peers, right-click row 0, click "Block This Peer"
    app.downloader.adv_search.is_open = false;
    app.downloader.picker.candidates = vec![
        crate::harvest::nicotine::NicotineCandidate {
            username: "bad_fake_peer".to_string(),
            filename: "Music/Album/01 Track.flac".to_string(),
            size_bytes: 35_000_000,
            bitrate_kbps: Some(1411),
            sample_rate: Some(44100),
            bit_depth: Some(16),
            speed_kbps: Some(2500.0),
            in_queue: 0,
            score: 95.0,
            probed_verdict: None,
        },
        crate::harvest::nicotine::NicotineCandidate {
            username: "good_peer".to_string(),
            filename: "Music/Album/01 Track.flac".to_string(),
            size_bytes: 38_000_000,
            bitrate_kbps: Some(1411),
            sample_rate: Some(44100),
            bit_depth: Some(16),
            speed_kbps: Some(1500.0),
            in_queue: 0,
            score: 90.0,
            probed_verdict: None,
        },
    ];
    app.downloader.picker.is_open = true;
    app.downloader.picker.selected_idx = 0;

    terminal.draw(|f| app.render(f)).unwrap();
    assert!(app.downloader.hitboxes.picker_keybinds_btn.width > 0);
    let list_area = app.downloader.hitboxes.picker_list_area;

    // Right-click first row of Release Picker
    app.handle_mouse_event(MouseEvent {
        kind: MouseEventKind::Down(MouseButton::Right),
        column: list_area.x + 2,
        row: list_area.y,
        modifiers: KeyModifiers::NONE,
    });
    assert!(app.context_menu.is_some());

    terminal.draw(|f| app.render(f)).unwrap();
    let block_rect = app
        .context_menu
        .as_ref()
        .unwrap()
        .hitboxes
        .iter()
        .find(|(_, _, act)| *act == ContextAction::ReleaseBlockPeer)
        .map(|(r, _, _)| *r)
        .expect("Block This Peer context action must exist");
    app.handle_mouse_event(MouseEvent {
        kind: MouseEventKind::Down(MouseButton::Left),
        column: block_rect.x + 1,
        row: block_rect.y,
        modifiers: KeyModifiers::NONE,
    });
    assert!(app.context_menu.is_none());
    assert_eq!(app.downloader.picker.candidates.len(), 1);
    assert_eq!(app.downloader.picker.candidates[0].username, "good_peer");
}

fn read_buffer_rect(buf: &ratatui::buffer::Buffer, rect: Rect) -> String {
    let mut s = String::new();
    for x in rect.x..rect.x.saturating_add(rect.width) {
        if let Some(cell) = buf.cell((x, rect.y)) {
            s.push_str(cell.symbol());
        }
    }
    s
}

#[test]
fn test_buffer_cell_hitbox_alignment_across_header_and_workspaces() {
    use ratatui::backend::TestBackend;
    use ratatui::Terminal;

    let mut app = App::new_test();
    app.mode_modal.is_open = false;
    app.active_mode = WorkstationMode::Downloader;

    let backend = TestBackend::new(140, 36);
    let mut terminal = Terminal::new(backend).unwrap();
    terminal.draw(|f| app.render(f)).unwrap();

    let buf = terminal.backend().buffer();
    let sound_txt = read_buffer_rect(buf, app.header_hitboxes.btn_sound_engine);
    let dac_txt = read_buffer_rect(buf, app.header_hitboxes.btn_dac);
    let theme_txt = read_buffer_rect(buf, app.header_hitboxes.btn_theme);
    let dsp_txt = read_buffer_rect(buf, app.header_hitboxes.btn_dsp_status);
    let kb_txt = read_buffer_rect(buf, app.keybinds_btn_rect);
    let search_txt = read_buffer_rect(buf, app.downloader.hitboxes.btn_search_download);

    assert!(
        sound_txt.contains("Sound:"),
        "Expected Sound hitbox text, got {:?}",
        sound_txt
    );
    assert!(
        dac_txt.contains("DAC:"),
        "Expected DAC hitbox text, got {:?}",
        dac_txt
    );
    assert!(
        theme_txt.contains("Theme:"),
        "Expected Theme hitbox text, got {:?}",
        theme_txt
    );
    assert!(
        dsp_txt.contains("Clean") || dsp_txt.contains("Bypass"),
        "Expected DSP hitbox text, got {:?}",
        dsp_txt
    );
    assert!(
        kb_txt.contains("Keybinds"),
        "Expected Keybinds hitbox text, got {:?}",
        kb_txt
    );
    assert!(
        search_txt.contains("Search & Download"),
        "Expected Search button text, got {:?}",
        search_txt
    );

    // Verify SystemEq sub-tab hitboxes match their exact rendered text
    app.active_mode = WorkstationMode::SystemEq;
    terminal.draw(|f| app.render(f)).unwrap();
    let buf = terminal.backend().buffer();
    assert!(read_buffer_rect(buf, app.system_eq_hitboxes.tabs[0]).contains("[1] 10-Band EQ"));
    assert!(read_buffer_rect(buf, app.system_eq_hitboxes.tabs[1]).contains("[2] Sound Enhancer"));
    assert!(read_buffer_rect(buf, app.system_eq_hitboxes.tabs[2]).contains("[3] Audio Output"));
    assert!(read_buffer_rect(buf, app.system_eq_hitboxes.tabs[3]).contains("[4] Presets & Gear"));
    assert!(read_buffer_rect(buf, app.system_eq_hitboxes.tabs[4]).contains("[5] Visuals"));
}

#[test]
fn test_header_mouse_clicks_dac_theme_sound_and_dsp() {
    use crossterm::event::{MouseButton, MouseEvent, MouseEventKind};
    use ratatui::backend::TestBackend;
    use ratatui::Terminal;

    let mut app = App::new_test();
    app.mode_modal.is_open = false;
    let backend = TestBackend::new(140, 36);
    let mut terminal = Terminal::new(backend).unwrap();
    terminal.draw(|f| app.render(f)).unwrap();

    // 1. Click DAC left (forward) and right (reverse)
    let dac_before = app.streamer.current_dac_flavor();
    let dac_rect = app.header_hitboxes.btn_dac;
    app.handle_mouse_event(MouseEvent {
        kind: MouseEventKind::Down(MouseButton::Left),
        column: dac_rect.x + 2,
        row: dac_rect.y,
        modifiers: KeyModifiers::NONE,
    });
    assert_ne!(app.streamer.current_dac_flavor(), dac_before);

    terminal.draw(|f| app.render(f)).unwrap();
    let dac_rect = app.header_hitboxes.btn_dac;
    app.handle_mouse_event(MouseEvent {
        kind: MouseEventKind::Down(MouseButton::Right),
        column: dac_rect.x + 2,
        row: dac_rect.y,
        modifiers: KeyModifiers::NONE,
    });
    assert_eq!(app.streamer.current_dac_flavor(), dac_before);

    // 2. Click Theme left (forward) and right (reverse)
    let theme_before = app.theme.kind;
    let theme_rect = app.header_hitboxes.btn_theme;
    app.handle_mouse_event(MouseEvent {
        kind: MouseEventKind::Down(MouseButton::Left),
        column: theme_rect.x + 2,
        row: theme_rect.y,
        modifiers: KeyModifiers::NONE,
    });
    assert_ne!(app.theme.kind, theme_before);

    terminal.draw(|f| app.render(f)).unwrap();
    let theme_rect = app.header_hitboxes.btn_theme;
    app.handle_mouse_event(MouseEvent {
        kind: MouseEventKind::Down(MouseButton::Right),
        column: theme_rect.x + 2,
        row: theme_rect.y,
        modifiers: KeyModifiers::NONE,
    });
    assert_eq!(app.theme.kind, theme_before);

    // 3. Click DSP Clean/Bypass
    let dsp_rect = app.header_hitboxes.btn_dsp_status;
    app.handle_mouse_event(MouseEvent {
        kind: MouseEventKind::Down(MouseButton::Left),
        column: dsp_rect.x + 1,
        row: dsp_rect.y,
        modifiers: KeyModifiers::NONE,
    });
    assert!(app.streamer.pipeline.lock().unwrap().bypass);
}

#[test]
fn test_mode_modal_single_click_and_nicotine_modal_mouse_support() {
    use crossterm::event::{MouseButton, MouseEvent, MouseEventKind};
    use ratatui::backend::TestBackend;
    use ratatui::Terminal;

    let mut app = App::new_test();
    assert!(app.mode_modal.is_open);

    let backend = TestBackend::new(140, 36);
    let mut terminal = Terminal::new(backend).unwrap();
    terminal.draw(|f| app.render(f)).unwrap();

    // Single left-click on option #2 (EQ & Sound) launches it immediately
    let eq_opt = app.mode_modal.option_rects[1];
    assert!(eq_opt.width > 0);
    app.handle_mouse_event(MouseEvent {
        kind: MouseEventKind::Down(MouseButton::Left),
        column: eq_opt.x + 3,
        row: eq_opt.y,
        modifiers: KeyModifiers::NONE,
    });
    assert!(!app.mode_modal.is_open);
    assert_eq!(app.active_mode, WorkstationMode::SystemEq);

    // NicotineModal mouse interaction: open, click [M] Manual, click Password field, click Back
    app.nicotine_modal.open_accounts();
    terminal.draw(|f| app.render(f)).unwrap();
    let manual_btn = app.nicotine_modal.hitboxes.btn_manual;
    assert!(manual_btn.width > 0);
    app.handle_mouse_event(MouseEvent {
        kind: MouseEventKind::Down(MouseButton::Left),
        column: manual_btn.x + 1,
        row: manual_btn.y,
        modifiers: KeyModifiers::NONE,
    });
    assert_eq!(
        app.nicotine_modal.view_mode,
        crate::ui::nicotine_modal::NicotineModalView::ManualEntry
    );

    terminal.draw(|f| app.render(f)).unwrap();
    let pass_rect = app.nicotine_modal.hitboxes.manual_pass_rect;
    app.handle_mouse_event(MouseEvent {
        kind: MouseEventKind::Down(MouseButton::Left),
        column: pass_rect.x + 2,
        row: pass_rect.y + 1,
        modifiers: KeyModifiers::NONE,
    });
    assert_eq!(app.nicotine_modal.manual_field, 1);
}

#[test]
fn test_full_mouse_support_on_all_four_workspaces_and_delete_job_cleanup() {
    use crossterm::event::{MouseButton, MouseEvent, MouseEventKind};
    use ratatui::backend::TestBackend;
    use ratatui::Terminal;

    let mut app = App::new_test();
    app.mode_modal.is_open = false;
    let backend = TestBackend::new(140, 36);
    let mut terminal = Terminal::new(backend).unwrap();

    // 1. SystemEq: click sub-tabs & EQ slider
    app.active_mode = WorkstationMode::SystemEq;
    app.active_tab = 0;
    terminal.draw(|f| app.render(f)).unwrap();
    let band3 = app.system_eq_hitboxes.eq_band_cols[3];
    app.handle_mouse_event(MouseEvent {
        kind: MouseEventKind::Down(MouseButton::Left),
        column: band3.x + 2,
        row: band3.y + 2,
        modifiers: KeyModifiers::NONE,
    });
    assert_eq!(app.selected_band, 3);
    assert!(app.band_gains[3] > 0.0);

    let tab3 = app.system_eq_hitboxes.tabs[3];
    app.handle_mouse_event(MouseEvent {
        kind: MouseEventKind::Down(MouseButton::Left),
        column: tab3.x + 2,
        row: tab3.y,
        modifiers: KeyModifiers::NONE,
    });
    assert_eq!(app.active_tab, 3);

    // 2. Sound Enhancer & Audio Output mouse interactions
    app.active_mode = WorkstationMode::SystemEq;
    app.active_tab = 1; // [2] Sound Enhancer
    terminal.draw(|f| app.render(f)).unwrap();

    // Click category 1 (Polish & Clarity)
    let cat1 = app.system_eq_hitboxes.mastering_cat_tabs[1];
    assert!(cat1.width > 0, "Category tab 1 hitbox should be populated");
    app.handle_mouse_event(MouseEvent {
        kind: MouseEventKind::Down(MouseButton::Left),
        column: cat1.x + 1,
        row: cat1.y,
        modifiers: KeyModifiers::NONE,
    });
    assert_eq!(app.mastering_category, 1);

    // Click back to category 0 and directly click the Room Width slider near its right end
    let cat0 = app.system_eq_hitboxes.mastering_cat_tabs[0];
    app.handle_mouse_event(MouseEvent {
        kind: MouseEventKind::Down(MouseButton::Left),
        column: cat0.x + 1,
        row: cat0.y,
        modifiers: KeyModifiers::NONE,
    });
    assert_eq!(app.mastering_category, 0);
    terminal.draw(|f| app.render(f)).unwrap();
    let (ctrl_idx, _, slider_rect) = app.system_eq_hitboxes.mastering_rows[0];
    assert_eq!(ctrl_idx, 0);
    app.handle_mouse_event(MouseEvent {
        kind: MouseEventKind::Down(MouseButton::Left),
        column: slider_rect.x + slider_rect.width.saturating_sub(1),
        row: slider_rect.y,
        modifiers: KeyModifiers::NONE,
    });
    let width_after = app.streamer.pipeline.lock().unwrap().enhancer.spatial_width;
    assert!(
        width_after >= 1.8,
        "Direct slider click should set Room Width near 200%, got {}",
        width_after
    );

    // Click [ Reset All ] button
    let reset_r = app.system_eq_hitboxes.mastering_reset_btn;
    assert!(reset_r.width > 0);
    app.handle_mouse_event(MouseEvent {
        kind: MouseEventKind::Down(MouseButton::Left),
        column: reset_r.x + 2,
        row: reset_r.y,
        modifiers: KeyModifiers::NONE,
    });
    let width_reset = app.streamer.pipeline.lock().unwrap().enhancer.spatial_width;
    assert!(
        (width_reset - 1.0).abs() < 0.05,
        "Reset All should restore Room Width to 100%"
    );

    // Switch to [3] Audio Output and click [ Advanced Settings ] to open buffering dialog
    app.active_tab = 2;
    terminal.draw(|f| app.render(f)).unwrap();
    let adv_btn = app.system_eq_hitboxes.routing_advanced_btn;
    assert!(
        adv_btn.width > 0,
        "Advanced Settings button hitbox must exist"
    );
    app.handle_mouse_event(MouseEvent {
        kind: MouseEventKind::Down(MouseButton::Left),
        column: adv_btn.x + 2,
        row: adv_btn.y,
        modifiers: KeyModifiers::NONE,
    });
    assert!(app.audio_settings_modal.is_some());
    assert_eq!(app.active_modal(), Some(ActiveModal::AudioSettings));
    // Close modal cleanly via Esc before continuing workspace checks
    app.audio_settings_modal = None;
    assert!(!app.system_eq_hitboxes.routing_device_rows.is_empty());

    // 3. StreamingHub: click Search bar, Shuffle & Loop
    app.active_mode = WorkstationMode::StreamingHub;
    terminal.draw(|f| app.render(f)).unwrap();
    let search_r = app.streaming_hub.hitboxes.search_bar;
    app.handle_mouse_event(MouseEvent {
        kind: MouseEventKind::Down(MouseButton::Left),
        column: search_r.x + 4,
        row: search_r.y + 1,
        modifiers: KeyModifiers::NONE,
    });
    assert!(app.streaming_hub.is_editing_search);

    let shuf_r = app.streaming_hub.hitboxes.btn_shuffle;
    app.handle_mouse_event(MouseEvent {
        kind: MouseEventKind::Down(MouseButton::Left),
        column: shuf_r.x + 2,
        row: shuf_r.y,
        modifiers: KeyModifiers::NONE,
    });
    assert!(app.streaming_hub.shuffle);

    // 4. Downloader: deleting job after closing Release Picker cleans stale candidates cleanly
    app.active_mode = WorkstationMode::Downloader;
    app.downloader
        .queue
        .jobs
        .push(crate::ui::downloader::DownloadJob {
            search: Default::default(),
            id: 42,
            request: crate::ui::downloader::DownloadRequest::from_text("soulseek://test"),
            attempt: 0,
            resolved: None,
            selected_file: None,
            display_name: "Test Track".to_string(),
            quality: crate::ui::Mp3Quality::FlacLossless,
            policy: crate::ui::AcquisitionPolicy::LosslessOnly,
            phase: crate::ui::downloader::JobPhase::AwaitingSelection(Vec::new(), Vec::new()),
            progress: 0.0,
            speed: "-".to_string(),
            eta: "-".to_string(),
            output_path: None,
            spectral_verdict: None,
        });
    app.downloader.queue.select(42);
    app.downloader.picker.pending_job_id = Some(42);
    app.downloader
        .picker
        .candidates
        .push(crate::harvest::nicotine::NicotineCandidate {
            username: "peer1".to_string(),
            filename: "01.flac".to_string(),
            size_bytes: 30_000_000,
            bitrate_kbps: Some(1411),
            sample_rate: Some(44100),
            bit_depth: Some(16),
            speed_kbps: Some(1200.0),
            in_queue: 0,
            score: 90.0,
            probed_verdict: None,
        });
    app.downloader.delete_selected_job();
    assert!(app.downloader.queue.jobs.is_empty());
    assert!(app.downloader.picker.pending_job_id.is_none());
    assert!(app.downloader.picker.candidates.is_empty());
}

#[test]
fn test_zero_colored_backgrounds_across_all_screens_and_popups() {
    use ratatui::backend::TestBackend;
    use ratatui::style::Color;
    use ratatui::Terminal;

    let mut app = App::new_test();
    let backend = ratatui::backend::TestBackend::new(140, 36);
    let mut terminal = ratatui::Terminal::new(backend).unwrap();

    let assert_transparent = |term: &Terminal<TestBackend>, label: &str| {
        let buf = term.backend().buffer();
        for y in 0..buf.area.height {
            for x in 0..buf.area.width {
                if let Some(cell) = buf.cell((x, y)) {
                    assert_eq!(
                        cell.bg,
                        Color::Reset,
                        "Found non-transparent background {:?} at ({},{}) symbol {:?} in {}",
                        cell.bg,
                        x,
                        y,
                        cell.symbol(),
                        label
                    );
                    assert!(
                        !cell.modifier.contains(Modifier::UNDERLINED),
                        "Found forbidden UNDERLINED modifier at ({},{}) symbol {:?} in {}",
                        x,
                        y,
                        cell.symbol(),
                        label
                    );
                }
            }
        }
    };

    // Startup ModeModal
    terminal.draw(|f| app.render(f)).unwrap();
    assert_transparent(&terminal, "ModeModal");
    app.mode_modal.is_open = false;

    // Downloader + Search & Download modal + Keybinds + Context Menu
    app.active_mode = WorkstationMode::Downloader;
    terminal.draw(|f| app.render(f)).unwrap();
    assert_transparent(&terminal, "Downloader");

    app.downloader.open_search_modal();
    terminal.draw(|f| app.render(f)).unwrap();
    assert_transparent(&terminal, "Search & Download Modal");
    app.downloader.adv_search.is_open = false;

    app.keybinds_modal.open(KeybindsCategory::Downloads);
    terminal.draw(|f| app.render(f)).unwrap();
    assert_transparent(&terminal, "KeybindsModal");
    app.keybinds_modal.close();

    app.context_menu = Some(ContextMenuState::open(
        ContextTarget::DownloaderCanvas,
        10,
        10,
    ));
    terminal.draw(|f| app.render(f)).unwrap();
    assert_transparent(&terminal, "ContextMenu");
    app.context_menu = None;

    // NicotineModal
    app.nicotine_modal.open_accounts();
    terminal.draw(|f| app.render(f)).unwrap();
    assert_transparent(&terminal, "NicotineModal");
    app.nicotine_modal.is_open = false;

    // SystemEq all 5 tabs
    app.active_mode = WorkstationMode::SystemEq;
    for tab in 0..5 {
        app.active_tab = tab;
        terminal.draw(|f| app.render(f)).unwrap();
        assert_transparent(&terminal, &format!("SystemEq Tab {}", tab));
    }

    // SystemEq Tab 2 Hearing Safety: TooLoud state + Digital toggle + HearingSafetyModal
    app.active_tab = 2;
    app.hearing_safety.smoothed_spl_db = Some(88.0);
    app.hearing_safety.zone = crate::dsp::hearing_safety::HearingLevelZone::TooLoud;
    app.hearing_safety.sustained_over_secs = 5.0;
    app.routing_spl_history = std::collections::VecDeque::from(vec![88.0; 60]);
    terminal.draw(|f| app.render(f)).unwrap();
    assert_transparent(&terminal, "SystemEq Tab 2 Hearing Safety (TooLoud)");
    app.hearing_modal.open();
    terminal.draw(|f| app.render(f)).unwrap();
    assert_transparent(&terminal, "HearingSafetyModal (Open)");
    app.hearing_modal.close();
    app.hearing_safety.config.show_digital_view = true;
    terminal.draw(|f| app.render(f)).unwrap();
    assert_transparent(&terminal, "SystemEq Tab 2 Digital dB View");
    app.hearing_safety.config.show_digital_view = false;

    // SystemEq Tab 3: Open Saved Gear Dropdown + Redesigned 4-Step Gear Wizard
    app.active_tab = 3;
    app.gear_dropdown_open = true;
    terminal.draw(|f| app.render(f)).unwrap();
    assert_transparent(&terminal, "SystemEq Tab 3 Saved Gear Dropdown");
    app.gear_dropdown_open = false;
    app.open_new_gear_wizard();
    terminal.draw(|f| app.render(f)).unwrap();
    assert_transparent(&terminal, "GearWizardModal (Step 1/4)");
    app.gear_modal.current_step = 3;
    terminal.draw(|f| app.render(f)).unwrap();
    assert_transparent(&terminal, "GearWizardModal (Step 4/4)");
    app.gear_modal.close();

    // StreamingHub across all 3 visualizer styles with active spectrum data
    app.active_mode = WorkstationMode::StreamingHub;
    app.streaming_hub.live_spectrum = [-18.0; 32];
    for viz in [
        crate::ui::streaming_hub::NowPlayingVizMode::Wave,
        crate::ui::streaming_hub::NowPlayingVizMode::Bars,
        crate::ui::streaming_hub::NowPlayingVizMode::Mirror,
    ] {
        app.streaming_hub.viz_mode = viz;
        terminal.draw(|f| app.render(f)).unwrap();
        assert_transparent(&terminal, &format!("StreamingHub ({:?})", viz));
    }

    // Visuals Studio showcases + VisualPickerModal
    app.active_mode = WorkstationMode::SystemEq;
    app.active_tab = 4;
    for sc in crate::ui::visuals::ALL_SHOWCASES {
        app.visuals.apply_showcase(sc);
        terminal.draw(|f| app.render(f)).unwrap();
        assert_transparent(&terminal, &format!("Visuals Showcase {:?}", sc));
    }
    app.visuals.open_picker_visuals(0);
    terminal.draw(|f| app.render(f)).unwrap();
    assert_transparent(&terminal, "VisualPickerModal (Visuals)");
    app.visuals.open_picker_layouts();
    terminal.draw(|f| app.render(f)).unwrap();
    assert_transparent(&terminal, "VisualPickerModal (Layouts)");
    app.visuals.picker.is_open = false;

    // SavedPlaylistsModal (empty + populated)
    app.active_mode = WorkstationMode::StreamingHub;
    app.streaming_hub.saved_playlists_modal.is_open = true;
    app.streaming_hub.saved_playlists_modal.collections.clear();
    terminal.draw(|f| app.render(f)).unwrap();
    assert_transparent(&terminal, "SavedPlaylistsModal (Empty)");
    app.streaming_hub.saved_playlists_modal.collections.push(
        crate::harvest::library_sync::DiscoveredCollection {
            id: "sp_test".to_string(),
            title: "Midnight Mix".to_string(),
            service: crate::harvest::StreamingService::Spotify,
            track_count: 1,
            url: "https://open.spotify.com/playlist/midnight".to_string(),
            is_selected: true,
        },
    );
    terminal.draw(|f| app.render(f)).unwrap();
    assert_transparent(&terminal, "SavedPlaylistsModal (Populated)");
    app.streaming_hub.saved_playlists_modal.is_open = false;
}

#[test]
fn test_import_save_and_saved_playlists_popup_are_separate() {
    use crate::harvest::library_sync::DiscoveredCollection;
    use crate::harvest::StreamingService;
    use crossterm::event::{KeyModifiers, MouseButton, MouseEvent, MouseEventKind};
    use ratatui::backend::TestBackend;
    use ratatui::Terminal;

    let mut app = App::new_test();
    app.mode_modal.is_open = false;
    app.active_mode = WorkstationMode::StreamingHub;
    let mut terminal = Terminal::new(TestBackend::new(140, 36)).unwrap();
    terminal.draw(|f| app.render(f)).unwrap();

    // Initially nothing saved
    assert_eq!(app.streaming_hub.account_modal.saved_playlists_count(), 0);

    // Open Import modal and preview a playlist WITHOUT auto-saving
    let shb = app.streaming_hub.hitboxes.clone();
    app.handle_mouse_event(MouseEvent {
        kind: MouseEventKind::Down(MouseButton::Left),
        column: shb.btn_import_playlist.x + 1,
        row: shb.btn_import_playlist.y,
        modifiers: KeyModifiers::NONE,
    });
    assert!(app.streaming_hub.account_modal.is_open);
    assert!(!app.streaming_hub.saved_playlists_modal.is_open);

    app.streaming_hub
        .account_modal
        .discovered_collections
        .push(DiscoveredCollection {
            id: "preview_sp_1".to_string(),
            title: "Transient Mix".to_string(),
            service: StreamingService::Spotify,
            track_count: 5,
            url: "https://open.spotify.com/playlist/transient1".to_string(),
            is_selected: true,
        });
    app.streaming_hub.account_modal.selected_collection_idx = 0;
    assert_eq!(
        app.streaming_hub.account_modal.saved_playlists_count(),
        0,
        "Previewing an imported playlist must NOT auto-save"
    );

    // Render Import modal and click [ Save ]
    terminal.draw(|f| app.render(f)).unwrap();
    let save_rect = app.streaming_hub.account_modal.hitboxes.btn_save_playlist;
    assert!(
        save_rect.width > 0,
        "[ Save ] button hitbox must be recorded"
    );
    app.handle_mouse_event(MouseEvent {
        kind: MouseEventKind::Down(MouseButton::Left),
        column: save_rect.x + 1,
        row: save_rect.y,
        modifiers: KeyModifiers::NONE,
    });
    assert_eq!(app.streaming_hub.account_modal.saved_playlists_count(), 1);

    // Close Import modal and click [ Saved (1) ] -> opens dedicated SavedPlaylistsModal
    app.streaming_hub.account_modal.is_open = false;
    terminal.draw(|f| app.render(f)).unwrap();
    let shb2 = app.streaming_hub.hitboxes.clone();
    app.handle_mouse_event(MouseEvent {
        kind: MouseEventKind::Down(MouseButton::Left),
        column: shb2.btn_saved_playlists.x + 1,
        row: shb2.btn_saved_playlists.y,
        modifiers: KeyModifiers::NONE,
    });
    assert!(app.streaming_hub.saved_playlists_modal.is_open);
    assert!(!app.streaming_hub.account_modal.is_open);
    assert_eq!(app.streaming_hub.saved_playlists_modal.collections.len(), 1);
    assert_eq!(
        app.streaming_hub.saved_playlists_modal.collections[0].title,
        "Transient Mix"
    );
}

#[test]
fn test_visuals_right_click_tile_menu_and_keybinds_section() {
    use crossterm::event::{KeyModifiers, MouseButton, MouseEvent, MouseEventKind};
    use ratatui::backend::TestBackend;
    use ratatui::Terminal;

    let mut app = App::new_test();
    app.mode_modal.is_open = false;
    app.active_mode = WorkstationMode::SystemEq;
    app.active_tab = 4;

    let mut terminal = Terminal::new(TestBackend::new(140, 36)).unwrap();
    terminal.draw(|f| app.render(f)).unwrap();

    // Right-click tile 2 -> opens ContextTarget::VisualsTile(1)
    let tile2 = app.visuals.last_tile_rects[1].0;
    app.handle_mouse_event(MouseEvent {
        kind: MouseEventKind::Down(MouseButton::Right),
        column: tile2.x + 2,
        row: tile2.y + 2,
        modifiers: KeyModifiers::NONE,
    });
    let menu = app
        .context_menu
        .as_ref()
        .expect("Visuals right-click menu should open");
    assert_eq!(menu.target, ContextTarget::VisualsTile(1));
    app.context_menu = None;

    // Left-click tile 3 -> focuses tile 3
    let tile3 = app.visuals.last_tile_rects[2].0;
    app.handle_mouse_event(MouseEvent {
        kind: MouseEventKind::Down(MouseButton::Left),
        column: tile3.x + 2,
        row: tile3.y + 2,
        modifiers: KeyModifiers::NONE,
    });
    assert_eq!(app.visuals.focused_tile, 2);

    // Keybinds SoundEq category includes Visuals Studio section
    app.keybinds_modal.open(KeybindsCategory::SoundEq);
    terminal.draw(|f| app.render(f)).unwrap();
    let buf = terminal.backend().buffer();
    let mut text = String::new();
    for y in 0..36 {
        for x in 0..140 {
            text.push_str(buf[(x, y)].symbol());
        }
    }
    assert!(text.contains("Visuals Studio"));
}

#[test]
fn test_v1_clean_header_removes_grey_telemetry_and_aligns_updates() {
    use ratatui::backend::TestBackend;
    use ratatui::Terminal;

    let mut app = App::new_test();
    app.mode_modal.is_open = false;
    app.active_mode = WorkstationMode::Downloader;

    for (w, h) in [(140u16, 36u16), (100u16, 28u16)] {
        let backend = TestBackend::new(w, h);
        let mut terminal = Terminal::new(backend).unwrap();
        terminal.draw(|f| app.render(f)).unwrap();
        let buf = terminal.backend().buffer();
        let header_row: String = (0..w).map(|x| buf[(x, 1)].symbol()).collect();
        assert!(
            !header_row.contains("Level:")
                && !header_row.contains("Phase")
                && !header_row.contains("LUFS"),
            "Header at {}x{} must not render grey telemetry text: {}",
            w,
            h,
            header_row
        );
        assert!(
            app.header_hitboxes.btn_update.width > 0,
            "Header [Updates] hitbox must be populated at {}x{}",
            w,
            h
        );
        if w >= 120 {
            assert!(
                app.header_hitboxes.btn_update.x > w / 2,
                "Header [Updates] pill should be right-aligned at {}x{}, got x={}",
                w,
                h,
                app.header_hitboxes.btn_update.x
            );
        }
    }
}

#[test]
fn test_v1_stream_now_playing_redesign_visualizers_and_mouse() {
    use crossterm::event::{MouseButton, MouseEvent, MouseEventKind};
    use ratatui::backend::TestBackend;
    use ratatui::Terminal;

    let mut app = App::new_test();
    app.mode_modal.is_open = false;
    app.active_mode = WorkstationMode::StreamingHub;
    app.streaming_hub.live_spectrum = [-20.0; 32];

    for (w, h) in [(140u16, 36u16), (100u16, 28u16)] {
        let backend = TestBackend::new(w, h);
        let mut terminal = Terminal::new(backend).unwrap();
        terminal.draw(|f| app.render(f)).unwrap();
        let buf = terminal.backend().buffer();
        let mut screen = String::new();
        for y in 0..h {
            for x in 0..w {
                screen.push_str(buf[(x, y)].symbol());
            }
            screen.push('\n');
        }
        assert!(
            screen.contains("♫ Now Playing"),
            "Missing Now Playing header at {}x{}",
            w,
            h
        );
        assert!(
            screen.contains("Sound Profile"),
            "Missing Sound Profile card at {}x{}",
            w,
            h
        );
        assert!(
            !screen.contains("UNIVERSAL PLAYBACK"),
            "Legacy jargon leaked at {}x{}",
            w,
            h
        );
        assert!(
            !screen.contains("DSP Nodes"),
            "Legacy jargon leaked at {}x{}",
            w,
            h
        );
        assert!(
            !screen.contains("Bit-Perfect"),
            "Legacy jargon leaked at {}x{}",
            w,
            h
        );
        assert!(
            !screen.contains("Format 251"),
            "Legacy jargon leaked at {}x{}",
            w,
            h
        );
    }

    // Interactive mouse click checks at standard 140x36 size
    let backend = ratatui::backend::TestBackend::new(140, 36);
    let mut terminal = ratatui::Terminal::new(backend).unwrap();
    terminal.draw(|f| app.render(f)).unwrap();

    let click = |app: &mut App, r: Rect| {
        assert!(
            r.width > 0 && r.height > 0,
            "Expected non-empty hitbox, got {:?}",
            r
        );
        app.handle_mouse_event(MouseEvent {
            kind: MouseEventKind::Down(MouseButton::Left),
            column: r.x + r.width / 2,
            row: r.y + r.height / 2,
            modifiers: KeyModifiers::NONE,
        });
    };

    let hb = app.streaming_hub.hitboxes.clone();

    // 1. Clicking Live Visualizer cycles Wave -> Bars -> Mirror -> Wave
    assert_eq!(
        app.streaming_hub.viz_mode,
        crate::ui::streaming_hub::NowPlayingVizMode::Wave
    );
    click(&mut app, hb.viz_area);
    assert_eq!(
        app.streaming_hub.viz_mode,
        crate::ui::streaming_hub::NowPlayingVizMode::Bars
    );
    click(&mut app, hb.viz_area);
    assert_eq!(
        app.streaming_hub.viz_mode,
        crate::ui::streaming_hub::NowPlayingVizMode::Mirror
    );
    click(&mut app, hb.viz_area);
    assert_eq!(
        app.streaming_hub.viz_mode,
        crate::ui::streaming_hub::NowPlayingVizMode::Wave
    );

    // 2. Clicking Shuffle & Repeat pills updates playback state
    let shuf_before = app.streaming_hub.shuffle;
    click(&mut app, hb.btn_shuffle);
    assert_ne!(app.streaming_hub.shuffle, shuf_before);
    let loop_before = app.streaming_hub.loop_mode;
    click(&mut app, hb.btn_loop);
    assert_ne!(app.streaming_hub.loop_mode, loop_before);

    // 3. Clicking Style ▶ / ◀ cycles live mastering presets
    let preset_before = app.active_mastering_preset_idx;
    click(&mut app, hb.btn_preset_next);
    assert_ne!(app.active_mastering_preset_idx, preset_before);
    click(&mut app, hb.btn_preset_prev);
    assert_eq!(app.active_mastering_preset_idx, preset_before);

    // 4. Clicking Engine toggle flips pipeline bypass
    let bypass_before = app.streamer.pipeline.lock().unwrap().bypass;
    click(&mut app, hb.btn_toggle_bypass);
    assert_ne!(app.streamer.pipeline.lock().unwrap().bypass, bypass_before);

    // 5. Clicking [ Tune EQ ▸ ] jumps to EQ & Sound -> Sound Enhancer (Tab 1)
    click(&mut app, hb.btn_tune_eq);
    assert_eq!(app.active_mode, WorkstationMode::SystemEq);
    assert_eq!(app.active_tab, 1);
}

#[test]
fn test_audit_regressions_utf8_command_bar_clean_quit_and_modal_isolation() {
    use crossterm::event::{MouseButton, MouseEvent, MouseEventKind};
    use ratatui::backend::TestBackend;
    use ratatui::Terminal;

    // 1. UTF-8 multi-byte editing in CommandBar must never panic
    let mut bar = CommandBarState::new();
    bar.open();
    bar.handle_key(KeyCode::Char('é'));
    bar.handle_key(KeyCode::Char('🎵'));
    bar.handle_key(KeyCode::Left);
    bar.handle_key(KeyCode::Char('a'));
    bar.handle_key(KeyCode::Backspace);
    assert_eq!(bar.input, "é🎵");
    let submitted = bar.handle_key(KeyCode::Enter);
    assert_eq!(submitted.as_deref(), Some("é🎵"));

    // 2. `:q` must request clean exit instead of calling process::exit(0)
    let mut app = App::new_test();
    app.mode_modal.is_open = false;
    assert!(!app.quit_requested);
    app.execute_command("q");
    assert!(app.quit_requested);

    // 3. UTF-8 wrap_text_to_chunks must never panic on long non-ASCII words
    let wrapped = crate::ui::downloader::wrap_text_to_chunks("あいうえおかきくけこさしすせそ", 10);
    assert_eq!(wrapped.len(), 3);

    // 4. Open StreamingHub account_modal must block clicks to Top Header pills
    app.quit_requested = false;
    app.active_mode = WorkstationMode::StreamingHub;
    app.streaming_hub.account_modal.is_open = true;
    let backend = TestBackend::new(140, 36);
    let mut terminal = Terminal::new(backend).unwrap();
    terminal.draw(|f| app.render(f)).unwrap();
    let dl_pill = app.header_mode_hitboxes[0].0;
    app.handle_mouse_event(MouseEvent {
        kind: MouseEventKind::Down(MouseButton::Left),
        column: dl_pill.x + 1,
        row: dl_pill.y,
        modifiers: KeyModifiers::NONE,
    });
    assert_eq!(app.active_mode, WorkstationMode::StreamingHub);
}

#[test]
fn test_v1_1_release_pickers_song_first_instant_queue_donor_and_zero_jargon() {
    use crate::harvest::nicotine::NicotineCandidate;
    use crate::harvest::slskd::SlskdFileResult;
    use crate::ui::downloader::clean_album_track_title;
    use crossterm::event::{MouseButton, MouseEvent, MouseEventKind};
    use ratatui::backend::TestBackend;
    use ratatui::Terminal;

    // 1. Smart album track title cleaning strips prefixes, extensions, and redundant album prefixes
    assert_eq!(
        clean_album_track_title(
            r"music\Jane Remover\(2023) Census Designated [FLAC]\0105. Jane Remover - Backseat Girl.flac",
            "(2023) Census Designated [FLAC]"
        ),
        "Backseat Girl"
    );
    assert_eq!(
        clean_album_track_title(
            "01. Jane Remover - Census Designated - Cage Girl.flac",
            "Jane Remover - Census Designated"
        ),
        "Cage Girl"
    );

    let mut app = App::new_test();
    app.mode_modal.is_open = false;
    app.active_mode = WorkstationMode::Downloader;
    app.downloader.picker.is_open = true;
    app.downloader.picker.download_entire_album = false;

    app.downloader.picker.candidates = vec![
        NicotineCandidate {
            username: "ccrackkk".to_string(),
            filename:
                r"music\Jane Remover\(2023) Census Designated\01. Jane Remover - Backseat Girl.flac"
                    .to_string(),
            size_bytes: 41_400_000,
            bitrate_kbps: Some(1411),
            bit_depth: Some(16),
            sample_rate: Some(44100),
            speed_kbps: Some(22_600.0),
            in_queue: 0,
            score: 100.0,
            probed_verdict: None,
        },
        NicotineCandidate {
            username: "larue".to_string(),
            filename: r"music\Jane Remover\(2023) Census Designated\02. Jane Remover - Lips.flac"
                .to_string(),
            size_bytes: 34_000_000,
            bitrate_kbps: Some(1411),
            bit_depth: Some(16),
            sample_rate: Some(44100),
            speed_kbps: Some(15_300.0),
            in_queue: 2,
            score: 90.0,
            probed_verdict: None,
        },
        NicotineCandidate {
            username: "hayleox".to_string(),
            filename: r"music\Jane Remover\(2023) Census Designated\03. Jane Remover - Fling.flac"
                .to_string(),
            size_bytes: 70_200_000,
            bitrate_kbps: Some(2400),
            bit_depth: Some(24),
            sample_rate: Some(44100),
            speed_kbps: Some(13_600.0),
            in_queue: 9,
            score: 85.0,
            probed_verdict: None,
        },
    ];

    app.downloader.picker.all_peer_files = vec![
        SlskdFileResult {
            username: "ccrackkk".to_string(),
            filename:
                r"music\Jane Remover\(2023) Census Designated\01. Jane Remover - Backseat Girl.flac"
                    .to_string(),
            size: 41_400_000,
            bitrate: Some(1411),
            bit_depth: Some(16),
            sample_rate: Some(44100),
            upload_speed: Some(22_600_000),
            queue_length: 0,
            probed_verdict: None,
        },
        SlskdFileResult {
            username: "ccrackkk".to_string(),
            filename: r"music\Jane Remover\(2023) Census Designated\02. Jane Remover - Lips.flac"
                .to_string(),
            size: 27_400_000,
            bitrate: Some(1411),
            bit_depth: Some(16),
            sample_rate: Some(44100),
            upload_speed: Some(22_600_000),
            queue_length: 0,
            probed_verdict: None,
        },
        SlskdFileResult {
            username: "hayleox".to_string(),
            filename: r"music\Jane Remover\Census Designated\01. Jane Remover - Backseat Girl.flac"
                .to_string(),
            size: 70_200_000,
            bitrate: Some(2400),
            bit_depth: Some(24),
            sample_rate: Some(44100),
            upload_speed: Some(13_600_000),
            queue_length: 9,
            probed_verdict: None,
        },
        SlskdFileResult {
            username: "hayleox".to_string(),
            filename: r"music\Jane Remover\Census Designated\02. Jane Remover - Fling.flac"
                .to_string(),
            size: 68_100_000,
            bitrate: Some(2400),
            bit_depth: Some(24),
            sample_rate: Some(44100),
            upload_speed: Some(13_600_000),
            queue_length: 9,
            probed_verdict: None,
        },
    ];

    let read_full = |buf: &ratatui::buffer::Buffer, w: u16, h: u16| -> String {
        let mut out = String::new();
        for y in 0..h {
            for x in 0..w {
                out.push_str(buf[(x, y)].symbol());
            }
            out.push('\n');
        }
        out
    };

    // Render Single Track picker at 140x36 and 100x28
    for (w, h) in [(140, 36), (100, 28)] {
        let backend = TestBackend::new(w, h);
        let mut terminal = Terminal::new(backend).unwrap();
        terminal.draw(|f| app.render(f)).unwrap();
        let full = read_full(terminal.backend().buffer(), w, h);

        assert!(
            full.contains("Backseat Girl"),
            "Single Track must show song title prominently at {}x{}",
            w,
            h
        );
        assert!(
            full.contains("Instant"),
            "Single Track must show Instant status at {}x{}",
            w,
            h
        );
        assert!(
            full.contains("Queue: 2"),
            "Single Track must show Queue status at {}x{}",
            w,
            h
        );
        assert!(
            full.contains("Donor (9)"),
            "Single Track must show Donor status at {}x{}",
            w,
            h
        );
        assert!(
            full.contains("Track Details"),
            "Single Track must show Track Details pane"
        );
        assert!(!full.contains("Red Book"), "Zero Red Book jargon");
        assert!(app.downloader.hitboxes.picker_check_quality_btn.width > 0);
        assert!(app.downloader.hitboxes.picker_view_album_btn.width > 0);
    }

    // Clicking [ View Full Album ▸ ] switches cleanly to Full Album view!
    let backend = ratatui::backend::TestBackend::new(140, 36);
    let mut terminal = ratatui::Terminal::new(backend).unwrap();
    terminal.draw(|f| app.render(f)).unwrap();
    let view_alb = app.downloader.hitboxes.picker_view_album_btn;
    app.handle_mouse_event(MouseEvent {
        kind: MouseEventKind::Down(MouseButton::Left),
        column: view_alb.x + 1,
        row: view_alb.y,
        modifiers: KeyModifiers::NONE,
    });
    assert!(
        app.downloader.picker.download_entire_album,
        "Clicking [ View Full Album ▸ ] must switch to Full Album scope"
    );

    // Render Full Album picker and verify Instant/Donor badges, cleaned track names, zero legacy jargon
    for (w, h) in [(140, 36), (100, 28)] {
        let backend = TestBackend::new(w, h);
        let mut terminal = Terminal::new(backend).unwrap();
        terminal.draw(|f| app.render(f)).unwrap();
        let full = read_full(terminal.backend().buffer(), w, h);

        assert!(
            full.contains("Instant"),
            "Full Album must show Instant status at {}x{}",
            w,
            h
        );
        assert!(
            full.contains("Donor (9)"),
            "Full Album must show Donor status at {}x{}",
            w,
            h
        );
        assert!(
            full.contains("Backseat Girl"),
            "Full Album right pane must show clean song titles at {}x{}",
            w,
            h
        );
        assert!(
            full.contains("Album Info & What's Included"),
            "Full Album must show plain-English Album Info box"
        );
        assert!(
            !full.contains("COMPANION ASSETS"),
            "Zero COMPANION ASSETS jargon"
        );
        assert!(
            !full.contains("Swarm Dispersion"),
            "Zero Swarm Dispersion jargon"
        );
        assert!(!full.contains("[SWARM 20M]"), "Zero [SWARM 20M] jargon");
        assert!(!full.contains("VBR Lossless"), "Zero VBR Lossless jargon");
        assert!(!app.downloader.hitboxes.picker_album_track_rows.is_empty());
    }
}

#[test]
fn test_v1_1_stream_hybrid_preview_autoplay_and_mouse_modal() {
    use crate::harvest::library_sync::{
        DiscoveredCollection, DiscoveredTrackItem, PlaylistPasteMode,
    };
    use crate::harvest::StreamingService;
    use crossterm::event::{MouseButton, MouseEvent, MouseEventKind};
    use ratatui::backend::TestBackend;
    use ratatui::Terminal;

    let mut app = App::new_test();
    app.mode_modal.is_open = false;
    app.active_mode = WorkstationMode::StreamingHub;
    app.streaming_hub.account_modal.playlist_paste_mode = PlaylistPasteMode::PreviewFirst;

    let backend = TestBackend::new(140, 36);
    let mut terminal = Terminal::new(backend).unwrap();
    terminal.draw(|f| app.render(f)).unwrap();

    let shb = app.streaming_hub.hitboxes.clone();
    assert!(
        shb.btn_paste_mode.width > 0,
        "[ Paste: Preview ▾ ] hitbox must be recorded"
    );
    assert!(
        shb.btn_import_playlist.width > 0,
        "[ + Import Playlist ] hitbox must be recorded"
    );
    assert!(
        shb.btn_saved_playlists.width > 0,
        "[ Saved (N) ] hitbox must be recorded"
    );

    // 1. Click [ Paste: Preview ▾ ] -> toggles to Auto-Play and back to Preview
    app.handle_mouse_event(MouseEvent {
        kind: MouseEventKind::Down(MouseButton::Left),
        column: shb.btn_paste_mode.x + 1,
        row: shb.btn_paste_mode.y,
        modifiers: KeyModifiers::NONE,
    });
    assert_eq!(
        app.streaming_hub.account_modal.playlist_paste_mode,
        PlaylistPasteMode::AutoPlay
    );
    app.handle_mouse_event(MouseEvent {
        kind: MouseEventKind::Down(MouseButton::Left),
        column: shb.btn_paste_mode.x + 1,
        row: shb.btn_paste_mode.y,
        modifiers: KeyModifiers::NONE,
    });
    assert_eq!(
        app.streaming_hub.account_modal.playlist_paste_mode,
        PlaylistPasteMode::PreviewFirst
    );

    // 2. Click [ + Import Playlist ] -> opens modal focused on universal Paste Link input (field 8)
    app.handle_mouse_event(MouseEvent {
        kind: MouseEventKind::Down(MouseButton::Left),
        column: shb.btn_import_playlist.x + 1,
        row: shb.btn_import_playlist.y,
        modifiers: KeyModifiers::NONE,
    });
    assert!(app.streaming_hub.account_modal.is_open);
    assert_eq!(app.streaming_hub.account_modal.focused_field, 8);

    // 3. Populate two scraped playlists and render the redesigned Saved Playlists modal
    app.streaming_hub.account_modal.discovered_collections = vec![
        DiscoveredCollection {
            id: "pl_1".to_string(),
            title: "Late Night Drive".to_string(),
            service: StreamingService::Spotify,
            track_count: 2,
            url: "https://open.spotify.com/playlist/test1".to_string(),
            is_selected: true,
        },
        DiscoveredCollection {
            id: "pl_2".to_string(),
            title: "Gym Energy Mix".to_string(),
            service: StreamingService::AppleMusic,
            track_count: 1,
            url: "https://music.apple.com/us/playlist/gym/pl.u-123".to_string(),
            is_selected: false,
        },
    ];
    let pl1_tracks = vec![
        DiscoveredTrackItem {
            id: "t1".to_string(),
            title: "Backseat Girl".to_string(),
            artist: "Jane Remover".to_string(),
            album: "Census Designated".to_string(),
            duration_secs: Some(252),
            is_selected: true,
            library_name: "Late Night Drive".to_string(),
            service: StreamingService::Spotify,
            added_order: 1,
        },
        DiscoveredTrackItem {
            id: "t2".to_string(),
            title: "Lips".to_string(),
            artist: "Jane Remover".to_string(),
            album: "Census Designated".to_string(),
            duration_secs: Some(195),
            is_selected: true,
            library_name: "Late Night Drive".to_string(),
            service: StreamingService::Spotify,
            added_order: 2,
        },
    ];
    app.streaming_hub
        .account_modal
        .tracks_cache
        .insert("pl_1".to_string(), pl1_tracks.clone());
    app.streaming_hub.account_modal.current_tracks = pl1_tracks;
    app.streaming_hub.account_modal.selected_collection_idx = 0;

    terminal.draw(|f| app.render(f)).unwrap();
    let mut full = String::new();
    for y in 0..36 {
        for x in 0..140 {
            full.push_str(terminal.backend().buffer()[(x, y)].symbol());
        }
        full.push('\n');
    }
    assert!(full.contains("Import & Saved Playlists"));
    assert!(full.contains("Late Night Drive"));
    assert!(full.contains("Gym Energy Mix"));
    assert!(full.contains("Backseat Girl"));
    assert!(full.contains("[ ▶ Play Playlist (2 songs) ]"));
    assert!(full.contains("[ + Add to Queue ]"));

    // Verify zero colored backgrounds & zero underlines on the modal
    let buf = terminal.backend().buffer();
    for y in 0..36 {
        for x in 0..140 {
            let cell = &buf[(x, y)];
            assert_eq!(
                cell.bg,
                ratatui::style::Color::Reset,
                "No colored backgrounds allowed"
            );
            assert!(
                !cell.modifier.contains(ratatui::style::Modifier::UNDERLINED),
                "No underlines allowed"
            );
        }
    }

    // 4. Click track row 1 to uncheck "Lips", then click Play -> loads only "Backseat Girl"!
    let ahb = app.streaming_hub.account_modal.hitboxes.clone();
    assert_eq!(ahb.track_rows.len(), 2);
    app.handle_mouse_event(MouseEvent {
        kind: MouseEventKind::Down(MouseButton::Left),
        column: ahb.track_rows[1].0.x + 2,
        row: ahb.track_rows[1].0.y,
        modifiers: KeyModifiers::NONE,
    });
    assert!(!app.streaming_hub.account_modal.current_tracks[1].is_selected);

    app.handle_mouse_event(MouseEvent {
        kind: MouseEventKind::Down(MouseButton::Left),
        column: ahb.btn_play_selected.x + 2,
        row: ahb.btn_play_selected.y,
        modifiers: KeyModifiers::NONE,
    });
    assert!(!app.streaming_hub.account_modal.is_open);
    assert_eq!(app.streaming_hub.queue.len(), 1);
    assert_eq!(app.streaming_hub.queue[0].title, "Backseat Girl");
}

#[test]
fn test_v1_2_multi_swarm_search_more_queries_merge_and_dropdown() {
    use crate::harvest::nicotine::NicotineCandidate;
    use crate::harvest::slskd::SlskdFileResult;
    use crate::ui::downloader::{build_deep_swarm_queries, JobPhase};

    // 1. Query generator builds up to 8 distinct normalized queries
    let q8 = build_deep_swarm_queries("Jane Remover", "Cage Girl", "Census Designated", 8);
    assert_eq!(q8.len(), 8);
    let uniq: std::collections::HashSet<String> = q8.iter().map(|s| s.to_lowercase()).collect();
    assert_eq!(
        uniq.len(),
        8,
        "All 8 swarm queries must be unique: {:?}",
        q8
    );
    assert!(q8.iter().any(|q| q.contains("flac")));
    assert!(q8.iter().any(|q| q.contains("24bit")));
    assert!(q8.iter().any(|q| q.contains("Census Designated")));

    // 2. Render Pick a Download, click [ Swarms: 3 ▾ ], pick 5 Swarms, verify zero bg / underline
    let mut app = App::new_test();
    app.mode_modal.is_open = false;
    app.active_mode = WorkstationMode::Downloader;
    app.downloader.picker.is_open = true;
    app.downloader.picker.target_artist = "Jane Remover".to_string();
    app.downloader.picker.target_title = "Cage Girl".to_string();
    let c1 = NicotineCandidate {
        username: "peer_a".to_string(),
        filename: "/Music/Census Designated/01 Cage Girl.flac".to_string(),
        size_bytes: 45_000_000,
        bitrate_kbps: Some(1411),
        sample_rate: Some(44100),
        bit_depth: Some(16),
        speed_kbps: Some(5000.0),
        in_queue: 0,
        score: 100.0,
        probed_verdict: None,
    };
    app.downloader.picker.candidates = vec![c1.clone()];
    app.downloader.picker.all_peer_files = vec![SlskdFileResult {
        username: "peer_a".to_string(),
        filename: c1.filename.clone(),
        size: c1.size_bytes,
        bitrate: c1.bitrate_kbps,
        sample_rate: c1.sample_rate,
        bit_depth: c1.bit_depth,
        upload_speed: Some(5000 * 1024),
        queue_length: 0,
        probed_verdict: None,
    }];
    app.downloader.picker.pending_job_id = Some(42);
    app.downloader
        .queue
        .jobs
        .push(crate::ui::downloader::DownloadJob {
            search: Default::default(),
            id: 42,
            display_name: "Jane Remover - Cage Girl".to_string(),
            request: crate::ui::downloader::DownloadRequest::from_text("Jane Remover - Cage Girl"),
            attempt: 0,
            resolved: None,
            selected_file: None,
            quality: crate::ui::downloader::Mp3Quality::FlacLossless,
            policy: crate::ui::downloader::AcquisitionPolicy::LosslessOnly,
            phase: JobPhase::AwaitingSelection(
                app.downloader.picker.candidates.clone(),
                app.downloader.picker.all_peer_files.clone(),
            ),
            progress: 25.0,
            speed: "Select".to_string(),
            eta: "--:--".to_string(),
            output_path: None,
            spectral_verdict: None,
        });

    let backend = ratatui::backend::TestBackend::new(140, 36);
    let mut terminal = ratatui::Terminal::new(backend).unwrap();
    terminal.draw(|f| app.render(f)).unwrap();

    let hb = app.downloader.hitboxes.clone();
    assert!(hb.picker_swarm_dropdown_btn.width > 0);
    assert!(hb.picker_search_more_btn.width > 0);
    assert_eq!(app.downloader.picker.deep_search_swarm_count, 3);

    // Click [ Swarms: 3 ▾ ] -> opens Swarm Depth dropdown
    app.handle_mouse_event(MouseEvent {
        kind: MouseEventKind::Down(MouseButton::Left),
        column: hb.picker_swarm_dropdown_btn.x + 1,
        row: hb.picker_swarm_dropdown_btn.y,
        modifiers: KeyModifiers::NONE,
    });
    assert!(app.downloader.picker.show_swarm_dropdown);
    terminal.draw(|f| app.render(f)).unwrap();

    let buf = terminal.backend().buffer();
    let mut screen = String::new();
    for y in 0..36 {
        for x in 0..140 {
            let cell = &buf[(x, y)];
            assert_eq!(cell.bg, ratatui::style::Color::Reset);
            assert!(!cell.modifier.contains(ratatui::style::Modifier::UNDERLINED));
            screen.push_str(cell.symbol());
        }
        screen.push('\n');
    }
    assert!(screen.contains("Swarm Depth"));
    assert!(screen.contains("5 Swarms"));

    // Click option 3 ("5 Swarms") -> updates deep_search_swarm_count and closes dropdown
    let hb2 = app.downloader.hitboxes.clone();
    app.handle_mouse_event(MouseEvent {
        kind: MouseEventKind::Down(MouseButton::Left),
        column: hb2.picker_swarm_option_rects[3].x + 2,
        row: hb2.picker_swarm_option_rects[3].y,
        modifiers: KeyModifiers::NONE,
    });
    assert!(!app.downloader.picker.show_swarm_dropdown);
    assert_eq!(app.downloader.picker.deep_search_swarm_count, 5);

    // 3. Merge new candidates with 1 duplicate + 1 new Hi-Res file -> deduplicates cleanly
    let c_dup = c1.clone();
    let c_new = NicotineCandidate {
        username: "peer_b".to_string(),
        filename: "/HiRes/Census Designated/01 Cage Girl (24bit).flac".to_string(),
        size_bytes: 82_000_000,
        bitrate_kbps: Some(2800),
        sample_rate: Some(96000),
        bit_depth: Some(24),
        speed_kbps: Some(9000.0),
        in_queue: 0,
        score: 0.0,
        probed_verdict: None,
    };
    let added = app.downloader.merge_deep_search_results(
        vec![c_dup, c_new.clone()],
        vec![SlskdFileResult {
            username: "peer_b".to_string(),
            filename: c_new.filename.clone(),
            size: c_new.size_bytes,
            bitrate: c_new.bitrate_kbps,
            sample_rate: c_new.sample_rate,
            bit_depth: c_new.bit_depth,
            upload_speed: Some(9000 * 1024),
            queue_length: 0,
            probed_verdict: None,
        }],
    );
    assert_eq!(added, 1);
    assert_eq!(app.downloader.picker.candidates.len(), 2);
    assert_eq!(app.downloader.picker.all_peer_files.len(), 2);
    assert!(app.downloader.picker.is_open);

    // 4. Test active Deep Search banner & clickable [ Stop ] button
    app.downloader.picker.deep_search_running = true;
    app.downloader.picker.deep_search_progress = "Swarm 2 of 5 · +12 new".to_string();
    terminal.draw(|f| app.render(f)).unwrap();
    let hb3 = app.downloader.hitboxes.clone();
    assert!(hb3.picker_stop_search_btn.width > 0);
    app.handle_mouse_event(MouseEvent {
        kind: MouseEventKind::Down(MouseButton::Left),
        column: hb3.picker_stop_search_btn.x + 1,
        row: hb3.picker_stop_search_btn.y,
        modifiers: KeyModifiers::NONE,
    });
    assert!(!app.downloader.picker.deep_search_running);
}

#[test]
fn test_v1_2_multi_playlist_checkboxes_combined_queue_and_all_none() {
    use crate::harvest::library_sync::{DiscoveredCollection, DiscoveredTrackItem};
    use crate::harvest::playlist_parser::StreamingService;

    let mut app = App::new_test();
    app.mode_modal.is_open = false;
    app.active_mode = WorkstationMode::StreamingHub;
    app.streaming_hub.account_modal.is_open = true;
    app.streaming_hub.account_modal.discovered_collections = vec![
        DiscoveredCollection {
            id: "pl_sp".to_string(),
            title: "My Spotify Mix".to_string(),
            service: StreamingService::Spotify,
            track_count: 2,
            url: "https://open.spotify.com/playlist/sp1".to_string(),
            is_selected: true,
        },
        DiscoveredCollection {
            id: "pl_am".to_string(),
            title: "Apple Chill".to_string(),
            service: StreamingService::AppleMusic,
            track_count: 1,
            url: "https://music.apple.com/us/playlist/am1/pl.u-1".to_string(),
            is_selected: true,
        },
        DiscoveredCollection {
            id: "pl_yt".to_string(),
            title: "YouTube OSTs".to_string(),
            service: StreamingService::YouTubeMusic,
            track_count: 1,
            url: "https://www.youtube.com/playlist?list=PL123".to_string(),
            is_selected: true,
        },
    ];

    let sp_tracks = vec![
        DiscoveredTrackItem {
            id: "sp1".to_string(),
            title: "Song Alpha".to_string(),
            artist: "Artist One".to_string(),
            album: "Album A".to_string(),
            duration_secs: Some(200),
            is_selected: true,
            library_name: "My Spotify Mix".to_string(),
            service: StreamingService::Spotify,
            added_order: 1,
        },
        DiscoveredTrackItem {
            id: "sp2".to_string(),
            title: "Song Skip Me".to_string(),
            artist: "Artist One".to_string(),
            album: "Album A".to_string(),
            duration_secs: Some(180),
            is_selected: false, // Unchecked song must stay excluded!
            library_name: "My Spotify Mix".to_string(),
            service: StreamingService::Spotify,
            added_order: 2,
        },
    ];
    let am_tracks = vec![DiscoveredTrackItem {
        id: "am1".to_string(),
        title: "Apple Anthem".to_string(),
        artist: "Apple Artist".to_string(),
        album: "Album B".to_string(),
        duration_secs: Some(210),
        is_selected: true,
        library_name: "Apple Chill".to_string(),
        service: StreamingService::AppleMusic,
        added_order: 1,
    }];
    let yt_tracks = vec![DiscoveredTrackItem {
        id: "yt1".to_string(),
        title: "YouTube Theme".to_string(),
        artist: "YT Composer".to_string(),
        album: "OST".to_string(),
        duration_secs: Some(240),
        is_selected: true,
        library_name: "YouTube OSTs".to_string(),
        service: StreamingService::YouTubeMusic,
        added_order: 1,
    }];
    app.streaming_hub
        .account_modal
        .tracks_cache
        .insert("pl_sp".to_string(), sp_tracks.clone());
    app.streaming_hub
        .account_modal
        .tracks_cache
        .insert("pl_am".to_string(), am_tracks);
    app.streaming_hub
        .account_modal
        .tracks_cache
        .insert("pl_yt".to_string(), yt_tracks);
    app.streaming_hub.account_modal.current_tracks = sp_tracks;
    app.streaming_hub.account_modal.selected_collection_idx = 0;

    let backend = ratatui::backend::TestBackend::new(140, 36);
    let mut terminal = ratatui::Terminal::new(backend).unwrap();
    terminal.draw(|f| app.render(f)).unwrap();

    let mut screen = String::new();
    for y in 0..36 {
        for x in 0..140 {
            screen.push_str(terminal.backend().buffer()[(x, y)].symbol());
        }
        screen.push('\n');
    }
    assert!(screen.contains("Saved Playlists (3 of 3 selected)"));
    assert!(screen.contains("[ ▶ Play 3 Playlists (3 songs) ]"));
    assert!(screen.contains("[ + Add 3 Playlists ]"));

    let ahb = app.streaming_hub.account_modal.hitboxes.clone();
    assert_eq!(ahb.playlist_checkbox_rects.len(), 3);

    // 1. Click [None] -> unchecks all 3 playlists
    app.handle_mouse_event(MouseEvent {
        kind: MouseEventKind::Down(MouseButton::Left),
        column: ahb.btn_playlists_none.x + 1,
        row: ahb.btn_playlists_none.y,
        modifiers: KeyModifiers::NONE,
    });
    assert_eq!(
        app.streaming_hub
            .account_modal
            .checked_collections_summary()
            .0,
        0
    );

    // 2. Click [All] -> checks all 3 playlists back on
    app.handle_mouse_event(MouseEvent {
        kind: MouseEventKind::Down(MouseButton::Left),
        column: ahb.btn_playlists_all.x + 1,
        row: ahb.btn_playlists_all.y,
        modifiers: KeyModifiers::NONE,
    });
    assert_eq!(
        app.streaming_hub
            .account_modal
            .checked_collections_summary()
            .0,
        3
    );

    // 3. Click [✓] on playlist #1 (Apple Chill) to uncheck it without changing preview (still #0)
    app.handle_mouse_event(MouseEvent {
        kind: MouseEventKind::Down(MouseButton::Left),
        column: ahb.playlist_checkbox_rects[1].0.x + 2,
        row: ahb.playlist_checkbox_rects[1].0.y,
        modifiers: KeyModifiers::NONE,
    });
    assert!(!app.streaming_hub.account_modal.discovered_collections[1].is_selected);
    assert_eq!(app.streaming_hub.account_modal.selected_collection_idx, 0);
    assert_eq!(
        app.streaming_hub
            .account_modal
            .checked_collections_summary(),
        (2, 2)
    );

    // 4. Click Play -> combines Spotify (Song Alpha only) + YouTube (YouTube Theme), preserving platforms!
    terminal.draw(|f| app.render(f)).unwrap();
    let ahb2 = app.streaming_hub.account_modal.hitboxes.clone();
    app.handle_mouse_event(MouseEvent {
        kind: MouseEventKind::Down(MouseButton::Left),
        column: ahb2.btn_play_selected.x + 2,
        row: ahb2.btn_play_selected.y,
        modifiers: KeyModifiers::NONE,
    });
    assert!(!app.streaming_hub.account_modal.is_open);
    assert_eq!(app.streaming_hub.queue.len(), 2);
    assert!(app
        .streaming_hub
        .queue
        .iter()
        .any(|t| t.title == "Song Alpha"
            && t.service == StreamingService::Spotify
            && t.library_name == "My Spotify Mix"));
    assert!(app
        .streaming_hub
        .queue
        .iter()
        .any(|t| t.title == "YouTube Theme"
            && t.service == StreamingService::YouTubeMusic
            && t.library_name == "YouTube OSTs"));
    assert!(!app
        .streaming_hub
        .queue
        .iter()
        .any(|t| t.title == "Song Skip Me"));
    assert!(!app
        .streaming_hub
        .queue
        .iter()
        .any(|t| t.title == "Apple Anthem"));
}

#[test]
fn test_v1_2_play_queue_sort_and_partition_dropdown_mouse() {
    use crate::harvest::library_sync::{
        DividerPlatformPriority, DividerSubSort, PlatformColorMode, TrackSortMode,
    };
    use crate::harvest::playlist_parser::StreamingService;
    use crate::harvest::stream_resolver::AudioQualityTier;
    use crate::ui::streaming_hub::{StreamItemStatus, StreamQueueItem};

    let mut app = App::new_test();
    app.mode_modal.is_open = false;
    app.active_mode = WorkstationMode::StreamingHub;
    app.streaming_hub.queue = vec![
        StreamQueueItem {
            title: "YT Song".to_string(),
            artist: "Zed".to_string(),
            album: "OST".to_string(),
            duration_secs: Some(210),
            quality_tier: AudioQualityTier::CloudOpus160,
            service: StreamingService::YouTubeMusic,
            source_query: "yt".to_string(),
            status: StreamItemStatus::Queued,
            audio_file_path: None,
            library_name: "YT Mix".to_string(),
            added_order: 1,
            ..Default::default()
        },
        StreamQueueItem {
            title: "Apple Song".to_string(),
            artist: "Alpha".to_string(),
            album: "EP".to_string(),
            duration_secs: Some(180),
            quality_tier: AudioQualityTier::CloudOpus160,
            service: StreamingService::AppleMusic,
            source_query: "am".to_string(),
            status: StreamItemStatus::Queued,
            audio_file_path: None,
            library_name: "Apple Favs".to_string(),
            added_order: 2,
            ..Default::default()
        },
        StreamQueueItem {
            title: "Spotify Song".to_string(),
            artist: "Beta".to_string(),
            album: "LP".to_string(),
            duration_secs: Some(200),
            quality_tier: AudioQualityTier::CloudOpus160,
            service: StreamingService::Spotify,
            source_query: "sp".to_string(),
            status: StreamItemStatus::Queued,
            audio_file_path: None,
            library_name: "Spotify Top".to_string(),
            added_order: 3,
            ..Default::default()
        },
    ];

    let backend = ratatui::backend::TestBackend::new(140, 36);
    let mut terminal = ratatui::Terminal::new(backend).unwrap();
    terminal.draw(|f| app.render(f)).unwrap();

    let shb = app.streaming_hub.hitboxes.clone();
    assert!(
        shb.btn_queue_sort.width > 0,
        "[ Sort: ... ▾ ] hitbox must be populated"
    );

    // 1. Click [ Sort: ... ▾ ] on Play Queue top border -> opens anchored Sort & Partition dropdown
    app.handle_mouse_event(MouseEvent {
        kind: MouseEventKind::Down(MouseButton::Left),
        column: shb.btn_queue_sort.x + 2,
        row: shb.btn_queue_sort.y,
        modifiers: KeyModifiers::NONE,
    });
    assert!(app.streaming_hub.sort_modal_open);
    terminal.draw(|f| app.render(f)).unwrap();

    let buf = terminal.backend().buffer();
    let mut screen = String::new();
    for y in 0..36 {
        for x in 0..140 {
            let cell = &buf[(x, y)];
            assert_eq!(cell.bg, ratatui::style::Color::Reset);
            assert!(!cell.modifier.contains(ratatui::style::Modifier::UNDERLINED));
            screen.push_str(cell.symbol());
        }
        screen.push('\n');
    }
    assert!(screen.contains("Sort & Partition Queue"));
    assert!(screen.contains("Partition by Platform & Playlist"));

    // 2. Click Partition by Platform & Playlist (canonical row index 8)
    let shb2 = app.streaming_hub.hitboxes.clone();
    app.handle_mouse_event(MouseEvent {
        kind: MouseEventKind::Down(MouseButton::Left),
        column: shb2.sort_mode_rows[8].x + 2,
        row: shb2.sort_mode_rows[8].y,
        modifiers: KeyModifiers::NONE,
    });
    assert!(!app.streaming_hub.sort_modal_open);
    assert_eq!(app.streaming_hub.sort_mode, TrackSortMode::PlatformDividers);

    // 3. Re-open dropdown, click [Apple] platform pill, [Artist] inside pill, and [Accent] color pill!
    terminal.draw(|f| app.render(f)).unwrap();
    let shb3 = app.streaming_hub.hitboxes.clone();
    app.handle_mouse_event(MouseEvent {
        kind: MouseEventKind::Down(MouseButton::Left),
        column: shb3.btn_queue_sort.x + 2,
        row: shb3.btn_queue_sort.y,
        modifiers: KeyModifiers::NONE,
    });
    terminal.draw(|f| app.render(f)).unwrap();
    let shb4 = app.streaming_hub.hitboxes.clone();

    app.handle_mouse_event(MouseEvent {
        kind: MouseEventKind::Down(MouseButton::Left),
        column: shb4.sort_platform_pills[1].x + 1,
        row: shb4.sort_platform_pills[1].y,
        modifiers: KeyModifiers::NONE,
    });
    assert_eq!(
        app.streaming_hub.divider_platform_priority,
        DividerPlatformPriority::AppleMusicFirst
    );
    assert_eq!(
        app.streaming_hub.queue[0].service,
        StreamingService::AppleMusic
    );

    app.handle_mouse_event(MouseEvent {
        kind: MouseEventKind::Down(MouseButton::Left),
        column: shb4.sort_subsort_pills[2].x + 1,
        row: shb4.sort_subsort_pills[2].y,
        modifiers: KeyModifiers::NONE,
    });
    assert_eq!(app.streaming_hub.divider_sub_sort, DividerSubSort::ArtistAZ);

    app.handle_mouse_event(MouseEvent {
        kind: MouseEventKind::Down(MouseButton::Left),
        column: shb4.sort_color_pills[1].x + 1,
        row: shb4.sort_color_pills[1].y,
        modifiers: KeyModifiers::NONE,
    });
    assert_eq!(
        app.streaming_hub.platform_color_mode,
        PlatformColorMode::Accent
    );
}

#[test]
fn test_v1_2_stream_visualizer_wall_clock_invariance_and_hover_guard() {
    let mut app = App::new_test();
    app.active_mode = WorkstationMode::StreamingHub;
    app.mode_modal.is_open = false;
    app.context_menu = None;
    assert!(
        !app.has_mouse_hover_target(),
        "Normal Stream view must not trigger extra redraws on idle MouseEventKind::Moved"
    );
    app.mode_modal.is_open = true;
    assert!(app.has_mouse_hover_target());
    app.mode_modal.is_open = false;

    let backend = ratatui::backend::TestBackend::new(140, 36);
    let mut terminal = ratatui::Terminal::new(backend).unwrap();

    // Render once to sync viz_last_tick, then burst-render 300 times rapidly (simulating frantic mouse motion)
    terminal.draw(|f| app.render(f)).unwrap();
    let phase_start = app.streaming_hub.viz_phase_rad;
    let t0 = std::time::Instant::now();
    for _ in 0..300 {
        terminal.draw(|f| app.render(f)).unwrap();
    }
    let elapsed_secs = t0.elapsed().as_secs_f32();
    let phase_delta = app.streaming_hub.viz_phase_rad - phase_start;

    // Under the old frame-counted bug, 300 renders advanced phase by 300 * 0.14 = 42.0 rad!
    // With wall-clock timing (0.9 rad/s idle, 2.8 rad/s playing), delta must stay tightly bounded by real elapsed time.
    let max_allowed = (elapsed_secs * 3.0) + 0.35;
    assert!(
        phase_delta <= max_allowed,
        "Visualizer phase accelerated with render count! delta={:.3}, elapsed={:.3}s, max_allowed={:.3}",
        phase_delta,
        elapsed_secs,
        max_allowed
    );
}

#[test]
fn test_v1_2_audit_deep_search_stale_gen_disconnect_and_cjk_stop_alignment() {
    use crate::harvest::nicotine::NicotineCandidate;
    use crate::harvest::slskd::SlskdFileResult;
    use crate::ui::downloader::{DeepSearchUpdate, DownloadJob, JobPhase};

    let mut app = App::new_test();
    app.mode_modal.is_open = false;
    app.active_mode = WorkstationMode::Downloader;

    let c_job1 = NicotineCandidate {
        username: "peer_a".to_string(),
        filename: "/Music/AlbumA/01 TrackA.flac".to_string(),
        size_bytes: 40_000_000,
        bitrate_kbps: Some(1411),
        sample_rate: Some(44100),
        bit_depth: Some(16),
        speed_kbps: Some(2000.0),
        in_queue: 0,
        score: 100.0,
        probed_verdict: None,
    };
    let c_job2 = NicotineCandidate {
        username: "peer_b".to_string(),
        filename: "/Music/AlbumB/01 Time.flac".to_string(),
        size_bytes: 45_000_000,
        bitrate_kbps: Some(1411),
        sample_rate: Some(44100),
        bit_depth: Some(16),
        speed_kbps: Some(3000.0),
        in_queue: 0,
        score: 100.0,
        probed_verdict: None,
    };
    app.downloader.queue.push(DownloadJob {
        search: Default::default(),
        id: 1,
        display_name: "Radiohead - Creep".to_string(),
        request: crate::ui::downloader::DownloadRequest::from_text("Radiohead - Creep"),
        attempt: 0,
        resolved: None,
        selected_file: None,
        quality: crate::ui::downloader::Mp3Quality::FlacLossless,
        policy: crate::ui::downloader::AcquisitionPolicy::LosslessOnly,
        phase: JobPhase::AwaitingSelection(vec![c_job1.clone()], vec![]),
        progress: 25.0,
        speed: "Select".to_string(),
        eta: "--:--".to_string(),
        output_path: None,
        spectral_verdict: None,
    });
    app.downloader.queue.push(DownloadJob {
        search: Default::default(),
        id: 2,
        display_name: "Pink Floyd - Time".to_string(),
        request: crate::ui::downloader::DownloadRequest::from_text("Pink Floyd - Time"),
        attempt: 0,
        resolved: None,
        selected_file: None,
        quality: crate::ui::downloader::Mp3Quality::FlacLossless,
        policy: crate::ui::downloader::AcquisitionPolicy::LosslessOnly,
        phase: JobPhase::AwaitingSelection(vec![c_job2.clone()], vec![]),
        progress: 25.0,
        speed: "Select".to_string(),
        eta: "--:--".to_string(),
        output_path: None,
        spectral_verdict: None,
    });

    // 1. Opening job 1 then switching to job 2 refreshes target_search_artist/title!
    assert!(app.downloader.open_picker_for_job(1));
    assert_eq!(app.downloader.picker.target_artist, "Radiohead");
    assert_eq!(app.downloader.picker.target_title, "Creep");

    assert!(app.downloader.open_picker_for_job(2));
    assert_eq!(app.downloader.picker.target_artist, "Pink Floyd");
    assert_eq!(app.downloader.picker.target_title, "Time");
    assert_eq!(app.downloader.picker.pending_job_id, Some(2));

    // 2. Stale gen / wrong job_id batches are strictly rejected; dropped sender resets deep_search_running!
    let (tx, rx) = std::sync::mpsc::channel();
    app.downloader.picker.deep_search_running = true;
    app.downloader.picker.deep_search_rx = Some(rx);
    let cur_gen = app.downloader.picker.deep_search_gen;
    let _ = tx.send(DeepSearchUpdate::MergedBatch {
        gen: cur_gen.wrapping_sub(1),
        job_id: Some(2),
        candidates: vec![c_job1.clone()],
        peer_files: vec![],
    });
    let _ = tx.send(DeepSearchUpdate::MergedBatch {
        gen: cur_gen,
        job_id: Some(1), // wrong job!
        candidates: vec![c_job1.clone()],
        peer_files: vec![],
    });
    drop(tx);
    app.downloader.poll_updates();
    assert_eq!(
        app.downloader.picker.candidates.len(),
        1,
        "Stale updates must not merge into Job 2"
    );
    assert!(
        !app.downloader.picker.deep_search_running,
        "Disconnected sender must reset deep_search_running"
    );

    // 3. Duplicate-only Done reports 0 new (never inflated by raw swarm hits)
    let (tx2, rx2) = std::sync::mpsc::channel();
    app.downloader.picker.deep_search_running = true;
    app.downloader.picker.deep_search_added_total = 0;
    app.downloader.picker.deep_search_rx = Some(rx2);
    let _ = tx2.send(DeepSearchUpdate::MergedBatch {
        gen: cur_gen,
        job_id: Some(2),
        candidates: vec![c_job2.clone()], // exact duplicate
        peer_files: vec![],
    });
    let _ = tx2.send(DeepSearchUpdate::Done {
        gen: cur_gen,
        job_id: Some(2),
        cancelled: false,
    });
    app.downloader.poll_updates();
    assert!(app
        .downloader
        .status_message
        .contains("No additional unique lossless files"));

    // 4. Wide CJK query in Deep Search banner keeps `[ Stop ]` hitbox aligned 1:1 with rendered cells!
    app.downloader.picker.deep_search_running = true;
    app.downloader.picker.deep_search_progress =
        "Swarm 2 of 3 (\"澤野弘之 アルバム名テスト\") · 12 hits · +3 new".to_string();
    let backend = ratatui::backend::TestBackend::new(120, 36);
    let mut terminal = ratatui::Terminal::new(backend).unwrap();
    terminal.draw(|f| app.render(f)).unwrap();

    let stop_rect = app.downloader.hitboxes.picker_stop_search_btn;
    assert_eq!(stop_rect.width, 8);
    let mut rendered_stop = String::new();
    for x in stop_rect.x..(stop_rect.x + stop_rect.width) {
        rendered_stop.push_str(terminal.backend().buffer()[(x, stop_rect.y)].symbol());
    }
    assert_eq!(
        rendered_stop, "[ Stop ]",
        "Stop button hitbox must match exact rendered cells even with wide CJK query"
    );

    // 5. Full Album mode cursor preservation during live deep-search merge
    app.downloader.selected_policy = crate::ui::downloader::AcquisitionPolicy::LosslessOnly;
    app.downloader.picker.download_entire_album = true;
    app.downloader.picker.all_peer_files = vec![
        SlskdFileResult {
            username: "peer_slow".to_string(),
            filename: "/Music/TargetAlbum/01 Song.flac".to_string(),
            size: 30_000_000,
            bitrate: Some(1411),
            sample_rate: Some(44100),
            bit_depth: Some(16),
            upload_speed: Some(100 * 1024),
            queue_length: 0,
            probed_verdict: None,
        },
        SlskdFileResult {
            username: "peer_slow".to_string(),
            filename: "/Music/TargetAlbum/02 Song.flac".to_string(),
            size: 30_000_000,
            bitrate: Some(1411),
            sample_rate: Some(44100),
            bit_depth: Some(16),
            upload_speed: Some(100 * 1024),
            queue_length: 0,
            probed_verdict: None,
        },
    ];
    app.downloader.picker.selected_idx = 0;
    app.downloader.merge_deep_search_results(
        vec![],
        vec![
            SlskdFileResult {
                username: "peer_fast".to_string(),
                filename: "/Music/FasterAlbum/01 Faster.flac".to_string(),
                size: 30_000_000,
                bitrate: Some(1411),
                sample_rate: Some(44100),
                bit_depth: Some(16),
                upload_speed: Some(9000 * 1024),
                queue_length: 0,
                probed_verdict: None,
            },
            SlskdFileResult {
                username: "peer_fast".to_string(),
                filename: "/Music/FasterAlbum/02 Faster.flac".to_string(),
                size: 30_000_000,
                bitrate: Some(1411),
                sample_rate: Some(44100),
                bit_depth: Some(16),
                upload_speed: Some(9000 * 1024),
                queue_length: 0,
                probed_verdict: None,
            },
        ],
    );
    let clusters = app.downloader.album_release_clusters();
    assert_eq!(clusters.len(), 2);
    assert_eq!(
        clusters[app.downloader.picker.selected_idx].directory, "TargetAlbum",
        "Full Album mode cursor must stay on the album user was viewing after live merge"
    );
}

#[test]
fn test_v1_2_audit_nonblocking_multi_playlist_deferred_auto_play_and_no_cache_poison() {
    use crate::harvest::library_sync::{DiscoveredCollection, DiscoveredTrackItem, TrackSortMode};
    use crate::harvest::StreamingService;
    use crate::ui::account_modal::PendingPlaylistAction;

    let mut app = App::new_test();
    app.mode_modal.is_open = false;
    app.active_mode = WorkstationMode::StreamingHub;

    // Enable Partition mode on queue -> must stay synced into account_modal.sort_mode!
    app.streaming_hub
        .apply_sort_mode(TrackSortMode::PlatformDividers);
    assert_eq!(
        app.streaming_hub.account_modal.sort_mode,
        TrackSortMode::PlatformDividers
    );

    app.streaming_hub.account_modal.is_open = true;
    app.streaming_hub.account_modal.focused_field = 6;
    app.streaming_hub.account_modal.discovered_collections = vec![
        DiscoveredCollection {
            id: "pl_cached".to_string(),
            title: "Spotify Cached".to_string(),
            service: StreamingService::Spotify,
            track_count: 1,
            url: "https://open.spotify.com/playlist/cached1".to_string(),
            is_selected: true,
        },
        DiscoveredCollection {
            id: "pl_loading".to_string(),
            title: "Apple Loading".to_string(),
            service: StreamingService::AppleMusic,
            track_count: 1,
            url: "https://music.apple.com/us/playlist/loading/pl.u-999".to_string(),
            is_selected: true,
        },
    ];

    // 1. Pressing Down while current_tracks is empty must NOT poison tracks_cache with empty Vec!
    app.streaming_hub.account_modal.selected_collection_idx = 0;
    app.streaming_hub.account_modal.current_tracks.clear();
    app.streaming_hub
        .account_modal
        .active_fetches
        .insert("pl_loading".to_string());
    app.streaming_hub.account_modal.handle_key(KeyCode::Down);
    assert!(!app
        .streaming_hub
        .account_modal
        .tracks_cache
        .contains_key("pl_cached"));

    // 2. Cache playlist #1, leave #2 in active_fetches -> trigger_play_selected must NOT block!
    app.streaming_hub.account_modal.tracks_cache.insert(
        "pl_cached".to_string(),
        vec![DiscoveredTrackItem {
            id: "t_sp".to_string(),
            title: "Spotify Track".to_string(),
            artist: "SP Artist".to_string(),
            album: "SP Album".to_string(),
            duration_secs: Some(180),
            is_selected: true,
            library_name: "Spotify Cached".to_string(),
            service: StreamingService::Spotify,
            added_order: 1,
        }],
    );
    let immediate = app.streaming_hub.account_modal.trigger_play_selected();
    assert!(
        immediate.is_none(),
        "Must defer asynchronously instead of blocking TUI thread"
    );
    assert_eq!(
        app.streaming_hub.account_modal.pending_auto_action,
        Some(PendingPlaylistAction::PlayNow)
    );
    assert!(app
        .streaming_hub
        .account_modal
        .pending_wait_ids
        .contains("pl_loading"));

    // 3. Simulate background scraper finishing pl_loading -> poll_stream_worker auto-plays BOTH & preserves Partition mode!
    if let Some(ref tx) = app.streaming_hub.account_modal.track_loader_tx {
        let _ = tx.send((
            "pl_loading".to_string(),
            vec![DiscoveredTrackItem {
                id: "t_am".to_string(),
                title: "Apple Track".to_string(),
                artist: "AM Artist".to_string(),
                album: "AM Album".to_string(),
                duration_secs: Some(200),
                is_selected: true,
                library_name: "Apple Loading".to_string(),
                service: StreamingService::AppleMusic,
                added_order: 1,
            }],
        ));
    }
    app.streaming_hub.poll_stream_worker();
    assert!(!app.streaming_hub.account_modal.is_open);
    assert_eq!(app.streaming_hub.queue.len(), 2);
    assert_eq!(
        app.streaming_hub.sort_mode,
        TrackSortMode::PlatformDividers,
        "Deferred play must preserve Partition sort mode!"
    );
}

#[test]
fn test_v1_2_audit_empty_queue_clears_ghost_row_hitboxes_and_sort_idx_sync() {
    use crate::harvest::library_sync::TrackSortMode;
    use crate::harvest::stream_resolver::AudioQualityTier;
    use crate::harvest::StreamingService;
    use crate::ui::streaming_hub::{StreamItemStatus, StreamQueueItem};

    let mut app = App::new_test();
    app.mode_modal.is_open = false;
    app.active_mode = WorkstationMode::StreamingHub;
    app.streaming_hub.queue.push(StreamQueueItem {
        title: "Ghost Track".to_string(),
        artist: "Ghost Artist".to_string(),
        album: "Ghost Album".to_string(),
        duration_secs: Some(180),
        quality_tier: AudioQualityTier::CloudOpus160,
        service: StreamingService::Spotify,
        source_query: "ghost".to_string(),
        status: StreamItemStatus::Queued,
        audio_file_path: None,
        library_name: "Mix".to_string(),
        added_order: 1,
        ..Default::default()
    });

    let backend = ratatui::backend::TestBackend::new(140, 36);
    let mut terminal = ratatui::Terminal::new(backend).unwrap();
    terminal.draw(|f| app.render(f)).unwrap();
    assert!(!app.streaming_hub.queue_row_rects.is_empty());
    let first_rect = app.streaming_hub.queue_row_rects[0].0;
    assert_eq!(
        app.streaming_hub
            .queue_row_at(first_rect.x + 2, first_rect.y),
        Some(0)
    );

    // Clear queue & re-render -> ghost row hitboxes must be cleared!
    app.streaming_hub.queue.clear();
    terminal.draw(|f| app.render(f)).unwrap();
    assert!(app.streaming_hub.queue_row_rects.is_empty());
    assert_eq!(
        app.streaming_hub
            .queue_row_at(first_rect.x + 2, first_rect.y),
        None
    );

    // Clicking [ Sort: Partitioned ▾ ] must sync sort_modal_selected_idx to active sort_mode (8)!
    app.streaming_hub
        .apply_sort_mode(TrackSortMode::PlatformDividers);
    app.streaming_hub.sort_modal_selected_idx = 0; // stale
    terminal.draw(|f| app.render(f)).unwrap();
    let sort_btn = app.streaming_hub.hitboxes.btn_queue_sort;
    app.handle_mouse_event(MouseEvent {
        kind: MouseEventKind::Down(MouseButton::Left),
        column: sort_btn.x + 2,
        row: sort_btn.y,
        modifiers: KeyModifiers::NONE,
    });
    assert!(app.streaming_hub.sort_modal_open);
    assert_eq!(app.streaming_hub.sort_modal_selected_idx, 8);
}

#[test]
fn test_active_modal_precedence_order() {
    let mut app = App::new_test();
    app.mode_modal.is_open = false;
    assert_eq!(app.active_modal(), None);

    app.mode_modal.is_open = true;
    assert_eq!(app.active_modal(), Some(ActiveModal::ModeSelector));

    app.nicotine_modal.is_open = true;
    assert_eq!(app.active_modal(), Some(ActiveModal::Nicotine));

    app.active_mode = WorkstationMode::Downloader;
    app.downloader.picker.is_open = true;
    assert_eq!(app.active_modal(), Some(ActiveModal::DownloaderOverlay));

    app.update_modal.open_or_check_now();
    app.setup_modal.open();
    assert_eq!(app.active_modal(), Some(ActiveModal::SetupWizard));

    app.gear_modal.is_open = true;
    assert_eq!(app.active_modal(), Some(ActiveModal::GearWizard));

    app.preset_modal = PresetModalState::new_save_current();
    assert_eq!(app.active_modal(), Some(ActiveModal::Preset));

    app.command_bar.open();
    assert_eq!(app.active_modal(), Some(ActiveModal::CommandBar));

    app.keybinds_modal.open(KeybindsCategory::Downloads);
    assert_eq!(app.active_modal(), Some(ActiveModal::Keybinds));

    app.context_menu = Some(ContextMenuState::open(
        ContextTarget::DownloaderCanvas,
        0,
        0,
    ));
    assert_eq!(app.active_modal(), Some(ActiveModal::ContextMenu));

    app.open_exit_confirm();
    assert_eq!(app.active_modal(), Some(ActiveModal::ExitConfirm));
}

#[test]
fn test_is_capturing_text_input_excludes_mode_selector_only() {
    let mut app = App::new_test();
    assert!(!app.is_capturing_text_input());

    app.mode_modal.is_open = true;
    assert!(!app.is_capturing_text_input());

    app.nicotine_modal.is_open = true;
    assert!(app.is_capturing_text_input());
    app.nicotine_modal.is_open = false;

    app.command_bar.open();
    assert!(app.is_capturing_text_input());
    app.command_bar.close();

    app.open_exit_confirm();
    assert!(app.is_capturing_text_input());
}

#[tokio::test]
async fn test_stream_jump_input_blocks_mode_modal_on_m() {
    let mut app = App::new_test();
    app.mode_modal.is_open = false;
    app.active_mode = WorkstationMode::StreamingHub;
    app.streaming_hub.jump_input = "01312".to_string();

    let key_m =
        crossterm::event::KeyEvent::new(KeyCode::Char('m'), crossterm::event::KeyModifiers::NONE);
    let _ = app.handle_key_event(key_m).await;
    assert!(
        !app.mode_modal.is_open,
        "Bare 'm' must not open Choose a Workspace while Stream jump_input is active"
    );

    // Clearing jump_input restores normal 'm' shortcut
    app.streaming_hub.jump_input.clear();
    let _ = app.handle_key_event(key_m).await;
    assert!(app.mode_modal.is_open);
}

#[test]
fn test_hearing_safety_modal_and_lower_to_safe_flow() {
    use crate::dsp::hearing_safety::GearDriveProfile;
    use ratatui::backend::TestBackend;
    use ratatui::Terminal;

    let mut app = App::new_test();
    app.mode_modal.is_open = false;
    app.active_mode = WorkstationMode::SystemEq;
    app.active_tab = 2;
    assert_eq!(app.hearing_safety.config.safe_limit_db, 75);

    // Simulate loud listening at 80% volume
    app.streamer
        .system_volume_bits
        .store(0.80f32.to_bits(), std::sync::atomic::Ordering::Relaxed);
    app.hearing_safety.smoothed_spl_db = Some(89.0);
    app.hearing_safety.zone = crate::dsp::hearing_safety::HearingLevelZone::TooLoud;
    app.hearing_safety.sustained_over_secs = 4.0;
    app.routing_spl_history = std::collections::VecDeque::from(vec![89.0; 60]);

    let backend = TestBackend::new(120, 34);
    let mut terminal = Terminal::new(backend).unwrap();
    terminal.draw(|f| app.render(f)).unwrap();

    // Volume must NEVER auto-lower just by rendering or updating
    let vol_before = f32::from_bits(
        app.streamer
            .system_volume_bits
            .load(std::sync::atomic::Ordering::Relaxed),
    );
    assert!((vol_before - 0.80).abs() < 1e-4);

    // Click [ Adjust Safety ] to open popup
    let adj = app.system_eq_hitboxes.routing_hearing_adjust_btn;
    assert!(adj.width > 0);
    let _ = app.handle_mouse_event(MouseEvent {
        kind: MouseEventKind::Down(MouseButton::Left),
        column: adj.x,
        row: adj.y,
        modifiers: KeyModifiers::NONE,
    });
    assert!(app.hearing_modal.is_open);

    terminal.draw(|f| app.render(f)).unwrap();

    // Select Hard to Drive
    let hard_row = app.hearing_modal.hitboxes.drive_rows[2].1;
    let _ = app.handle_mouse_event(MouseEvent {
        kind: MouseEventKind::Down(MouseButton::Left),
        column: hard_row.x,
        row: hard_row.y,
        modifiers: KeyModifiers::NONE,
    });
    let dev = app.active_routing_device_name();
    assert_eq!(
        app.hearing_safety
            .active_calibration(&dev, &app.gear_profile)
            .drive_profile,
        GearDriveProfile::HardToDrive
    );

    // Verify rendered modal uses "Lower volume" and "est." wording (never "Lower to Safe")
    {
        let buf = terminal.backend().buffer();
        let mut rendered = String::new();
        for y in 0..buf.area.height {
            for x in 0..buf.area.width {
                rendered.push_str(buf[(x, y)].symbol());
            }
            rendered.push('\n');
        }
        assert!(
            rendered.contains("Lower volume"),
            "Expected 'Lower volume' button text"
        );
        assert!(
            !rendered.contains("Lower to Safe"),
            "Old 'Lower to Safe' wording must be replaced"
        );
    }

    // Click [ Lower volume (75 dB est.) ] explicitly
    let lower = app.hearing_modal.hitboxes.btn_lower_to_safe;
    assert!(
        lower.width > 0,
        "Expected [ Lower volume ] button while over target"
    );
    let _ = app.handle_mouse_event(MouseEvent {
        kind: MouseEventKind::Down(MouseButton::Left),
        column: lower.x,
        row: lower.y,
        modifiers: KeyModifiers::NONE,
    });
    let vol_after = f32::from_bits(
        app.streamer
            .system_volume_bits
            .load(std::sync::atomic::Ordering::Relaxed),
    );
    assert!(vol_after < 0.80 && vol_after >= 0.05);
    assert_eq!(app.hearing_safety.sustained_over_secs, 0.0);

    // Clean up test temp config
    let _ = std::fs::remove_file(crate::dsp::hearing_safety::HearingSafetyConfig::path());
}

#[test]
fn test_routing_tab_reflects_injected_ring_overflow_and_drops() {
    use ratatui::backend::TestBackend;
    use ratatui::Terminal;

    let mut app = App::new_test();
    app.mode_modal.is_open = false;
    let (mut writer, reader) = crate::dsp::create_servo_ring_buffer(256, 128);
    let ctrl = reader.control();

    // Fill ring then inject 384-frame overflow
    assert_eq!(writer.write(&vec![[0.2f32, -0.2f32]; 256]), 256);
    assert_eq!(writer.write(&vec![[0.5f32, 0.5f32]; 384]), 0);
    let acct = ctrl.frame_accounting();
    assert_eq!(acct.dropped_frames, 384);
    assert_eq!(acct.overflow_events, 1);

    app.streamer.install_test_servo(ctrl);
    app.streamer
        .is_running
        .store(true, std::sync::atomic::Ordering::SeqCst);
    app.active_mode = WorkstationMode::SystemEq;
    app.active_tab = 2; // [3] Audio Output

    let mut terminal = Terminal::new(TestBackend::new(120, 32)).unwrap();
    terminal.draw(|f| app.render(f)).unwrap();
    let buf = terminal.backend().buffer();
    let mut text = String::new();
    for y in 0..32 {
        for x in 0..120 {
            text.push_str(buf[(x, y)].symbol());
        }
        text.push('\n');
    }
    assert!(
        text.contains("Ring overflow") && text.contains("384"),
        "Tab 3 Audio Output must surface injected ring overflow & 384 dropped frames, got:\n{}",
        text
    );
    assert!(
        text.contains("Advisory"),
        "Listening comfort card must explicitly mark estimate as advisory"
    );
}

#[tokio::test]
async fn test_keyboard_and_mouse_equivalent_actions_produce_identical_state() {
    use crossterm::event::{
        KeyCode, KeyEvent, KeyModifiers, MouseButton, MouseEvent, MouseEventKind,
    };
    use ratatui::backend::TestBackend;
    use ratatui::Terminal;

    let mut app_key = App::new_test();
    let mut app_mouse = App::new_test();
    app_key.mode_modal.is_open = false;
    app_mouse.mode_modal.is_open = false;
    app_key.active_mode = WorkstationMode::SystemEq;
    app_mouse.active_mode = WorkstationMode::SystemEq;
    app_key.active_tab = 0;
    app_mouse.active_tab = 0;

    // Render mouse app so hitboxes are populated accurately.
    let mut term = Terminal::new(TestBackend::new(140, 36)).unwrap();
    term.draw(|f| app_mouse.render(f)).unwrap();

    // 1. Cycle Theme: Key 't' vs clicking header [Theme] pill
    let _ = app_key
        .handle_key_event(KeyEvent::new(KeyCode::Char('t'), KeyModifiers::NONE))
        .await;
    let theme_btn = app_mouse.header_hitboxes.btn_theme;
    let _ = app_mouse.handle_mouse_event(MouseEvent {
        kind: MouseEventKind::Down(MouseButton::Left),
        column: theme_btn.x,
        row: theme_btn.y,
        modifiers: KeyModifiers::NONE,
    });
    assert_eq!(app_key.theme.name, app_mouse.theme.name);
    assert_eq!(app_key.status_message, app_mouse.status_message);

    // 2. Toggle DSP Bypass: Key 'b' vs clicking header [DSP] status pill
    let _ = app_key
        .handle_key_event(KeyEvent::new(KeyCode::Char('b'), KeyModifiers::NONE))
        .await;
    let dsp_btn = app_mouse.header_hitboxes.btn_dsp_status;
    let _ = app_mouse.handle_mouse_event(MouseEvent {
        kind: MouseEventKind::Down(MouseButton::Left),
        column: dsp_btn.x,
        row: dsp_btn.y,
        modifiers: KeyModifiers::NONE,
    });
    let bp_key = app_key.streamer.pipeline.lock().unwrap().bypass;
    let bp_mouse = app_mouse.streamer.pipeline.lock().unwrap().bypass;
    assert_eq!(bp_key, bp_mouse);
    assert_eq!(app_key.status_message, app_mouse.status_message);

    // 3. Cycle DAC Flavor: Key F6 vs clicking header [DAC] pill
    let _ = app_key
        .handle_key_event(KeyEvent::new(KeyCode::F(6), KeyModifiers::NONE))
        .await;
    let dac_btn = app_mouse.header_hitboxes.btn_dac;
    let _ = app_mouse.handle_mouse_event(MouseEvent {
        kind: MouseEventKind::Down(MouseButton::Left),
        column: dac_btn.x,
        row: dac_btn.y,
        modifiers: KeyModifiers::NONE,
    });
    assert_eq!(
        app_key.streamer.current_dac_flavor(),
        app_mouse.streamer.current_dac_flavor()
    );
    assert_eq!(app_key.status_message, app_mouse.status_message);

    // 4. Toggle Keybinds Modal: Key '?' vs clicking bottom [Keybinds] button
    let _ = app_key
        .handle_key_event(KeyEvent::new(KeyCode::Char('?'), KeyModifiers::NONE))
        .await;
    let kb_btn = app_mouse.keybinds_btn_rect;
    let _ = app_mouse.handle_mouse_event(MouseEvent {
        kind: MouseEventKind::Down(MouseButton::Left),
        column: kb_btn.x,
        row: kb_btn.y,
        modifiers: KeyModifiers::NONE,
    });
    assert_eq!(
        app_key.keybinds_modal.is_open,
        app_mouse.keybinds_modal.is_open
    );
    assert!(app_key.keybinds_modal.is_open);
}

#[test]
fn test_ui_snapshots_across_resizes_focus_and_unicode() {
    use crate::harvest::stream_resolver::AudioQualityTier;
    use crate::harvest::StreamingService;
    use crate::queue::{StreamItemStatus, StreamQueueItem};
    use ratatui::backend::TestBackend;
    use ratatui::Terminal;

    let mut app = App::new_test();
    app.mode_modal.is_open = false;

    // Populate Unicode / CJK / diacritics / emoji track metadata
    app.streaming_hub.queue.push(StreamQueueItem {
        title: "Merry Christmas Mr. Lawrence (東京ライブ) — 坂本龍一 🎵".to_string(),
        artist: "坂本龍一 / Ryūichi Sakamoto".to_string(),
        album: "戦場のメリークリスマス".to_string(),
        duration_secs: Some(285),
        quality_tier: AudioQualityTier::Unknown,
        service: StreamingService::Spotify,
        source_query: "sakamoto".to_string(),
        status: StreamItemStatus::Queued,
        library_name: "日本語プレイリスト".to_string(),
        added_order: 1,
        ..Default::default()
    });

    // Qualification viewport matrix: 40x12, 80x24, 120x40, 220x70
    let sizes = [(40u16, 12u16), (80, 24), (120, 40), (220, 70)];
    let workspaces = [
        (WorkstationMode::SystemEq, 0usize),
        (WorkstationMode::SystemEq, 1),
        (WorkstationMode::SystemEq, 2),
        (WorkstationMode::SystemEq, 3),
        (WorkstationMode::SystemEq, 4),
        (WorkstationMode::StreamingHub, 0),
        (WorkstationMode::Downloader, 0),
    ];

    for &(w, h) in &sizes {
        for &(mode, tab) in &workspaces {
            app.active_mode = mode;
            app.active_tab = tab;
            let mut terminal = Terminal::new(TestBackend::new(w, h)).unwrap();
            terminal.draw(|f| app.render(f)).unwrap();

            // Verify buffer bounds and non-empty frame render
            let buf = terminal.backend().buffer();
            assert_eq!(buf.area.width, w);
            assert_eq!(buf.area.height, h);
            let non_space = buf
                .content()
                .iter()
                .filter(|cell| !cell.symbol().trim().is_empty())
                .count();
            assert!(
                non_space > 10,
                "Expected visible UI content for {:?} tab {} at {}x{}",
                mode,
                tab,
                w,
                h
            );

            // At standard/wide viewports on StreamingHub, verify Unicode artist/title renders cleanly
            if mode == WorkstationMode::StreamingHub && w >= 120 {
                let mut rendered = String::new();
                for y in 0..h {
                    for x in 0..w {
                        rendered.push_str(buf[(x, y)].symbol());
                    }
                    rendered.push('\n');
                }
                assert!(
                    rendered.contains("Merry Christmas") || rendered.contains("坂本龍一"),
                    "StreamingHub at {}x{} should display Unicode queue item",
                    w,
                    h
                );
            }
        }
    }
}

#[test]
fn editor_waveform_clicks_map_to_visible_endpoints() {
    use crossterm::event::MouseEventKind;
    use ratatui::{backend::TestBackend, Terminal};

    let mut app = App::new_test();
    app.active_mode = WorkstationMode::Downloader;
    app.mode_modal.is_open = false;
    app.downloader.active_tab = crate::ui::downloader::DownloaderTab::Editor;
    app.layout_settings.set_fixture(
        LayoutTarget::Editor,
        routing_preference(Preset::Custom, 75, 75),
    );
    app.downloader
        .editor
        .load_buffer(None, "Song".into(), vec![[0.0; 2]; 8000], 8000.0);
    app.downloader.editor.zoom = 2.0;
    app.downloader.editor.view_start = 0.25;
    let mut terminal = Terminal::new(TestBackend::new(140, 36)).unwrap();
    terminal.draw(|f| app.render(f)).unwrap();
    let wave = app.downloader.hitboxes.editor_waveform_area;
    assert!(wave.width > 1);
    assert!(wave.x > 5 && wave.y > 8);
    for (column, frame) in [(wave.x, 2000), (wave.right() - 1, 6000)] {
        app.handle_mouse_event(MouseEvent {
            kind: MouseEventKind::Down(MouseButton::Right),
            column,
            row: wave.y,
            modifiers: KeyModifiers::NONE,
        });
        assert_eq!(
            app.context_menu.take().unwrap().target,
            ContextTarget::EditorWaveform(frame)
        );
    }
}

#[tokio::test]
async fn overlapping_keybinds_and_command_bar_keep_input_priority() {
    use crossterm::event::KeyEvent;
    let mut app = App::new_test();
    for mode in [
        WorkstationMode::SystemEq,
        WorkstationMode::Downloader,
        WorkstationMode::StreamingHub,
    ] {
        app.active_mode = mode;
        app.command_bar.open();
        app.keybinds_modal.open(KeybindsCategory::ReleasePicker);
        assert_eq!(app.active_modal(), Some(ActiveModal::Keybinds));
        let repaint = KeyEvent::new(KeyCode::Char('l'), KeyModifiers::CONTROL);
        assert!(matches!(
            app.handle_key_event(repaint).await,
            KeyOutcome::RefreshScreen
        ));
        app.handle_key_event(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE))
            .await;
        assert_eq!(app.active_modal(), Some(ActiveModal::CommandBar));
        app.handle_key_event(KeyEvent::new(KeyCode::Char('q'), KeyModifiers::NONE))
            .await;
        assert_eq!(app.command_bar.input, "q");
        app.keybinds_modal.open(KeybindsCategory::ReleasePicker);
        assert!(!app.handle_mouse_event(MouseEvent {
            kind: MouseEventKind::Down(MouseButton::Left),
            column: 0,
            row: 0,
            modifiers: KeyModifiers::NONE,
        }));
        assert!(!app.command_bar.is_open);
        assert!(app.keybinds_modal.is_open);
        app.keybinds_modal.close();
        assert_eq!(app.active_mode, mode);
    }
}

#[test]
fn layout_preview_survives_small_terminal_resizes() {
    let mut app = routing_fixture();
    app.execute_command(":layout");
    for workstation in LayoutTarget::WORKSTATIONS {
        for &target in LayoutTarget::tabs(workstation) {
            let pref = routing_preference(Preset::Custom, 50, 50);
            app.layout_modal
                .as_mut()
                .unwrap()
                .switch(target, pref, None);
            let dialog = routing_frame(&mut app, 120, 40);
            layout_mouse(
                &mut app,
                layout_label(&dialog, "[ Preview ]"),
                crossterm::event::MouseEventKind::Down(MouseButton::Left),
            );
            for (w, h) in [
                (120, 40),
                (80, 20),
                (49, 16),
                (30, 10),
                (10, 4),
                (1, 1),
                (180, 60),
            ] {
                routing_frame(&mut app, w, h);
                assert_eq!(app.layout_modal.as_ref().unwrap().preview(), Some(pref));
                assert_eq!(app.live_target(), LayoutTarget::AudioOutput);
            }
        }
    }
}

#[tokio::test]
async fn audio_buffering_ui_settings_and_details_modal_flow() {
    use crate::dsp::buffering_storage::buffering_config_path;
    use crate::dsp::streamer::{BufferingMode, BufferingPreference};
    use crate::ui::audio_settings_modal::format_khz;
    use crossterm::event::KeyEvent;

    struct CleanupGuard(std::path::PathBuf);
    impl Drop for CleanupGuard {
        fn drop(&mut self) {
            let _ = std::fs::remove_file(&self.0);
        }
    }
    let cfg_path = buffering_config_path();
    let _ = std::fs::remove_file(&cfg_path);
    let _cleanup = CleanupGuard(cfg_path);

    assert_eq!(format_khz(44_100), "44.1");
    assert_eq!(format_khz(48_000), "48");
    assert_eq!(format_khz(88_200), "88.2");
    assert_eq!(format_khz(96_000), "96");

    let mut app = routing_fixture();
    app.layout_settings.set_fixture(
        LayoutTarget::AudioOutput,
        routing_preference(Preset::Auto, 100, 100),
    );
    let _ = routing_frame(&mut app, 140, 36);
    assert!(app.audio_settings_modal.is_none());
    assert!(!app.audio_diagnostics_modal.is_open);

    // Lowercase `s` on Audio Output opens Advanced Audio Settings (Shift+S still opens Save Preset).
    app.handle_key_event(KeyEvent::new(KeyCode::Char('s'), KeyModifiers::NONE))
        .await;
    assert_eq!(app.active_modal(), Some(ActiveModal::AudioSettings));
    let dialog = routing_frame(&mut app, 140, 36);
    assert!((0..36).any(|y| routing_row(&dialog, y).contains("Advanced Audio Settings")));
    assert!((0..36).any(|y| routing_row(&dialog, y).contains("Restore Defaults")));

    // Tab to Preference, step to Stability, then open Details on top via `d`.
    app.handle_key_event(KeyEvent::new(KeyCode::Tab, KeyModifiers::NONE))
        .await;
    app.handle_key_event(KeyEvent::new(KeyCode::Right, KeyModifiers::NONE))
        .await;
    assert_eq!(
        app.audio_settings_modal.as_ref().unwrap().draft.preference,
        BufferingPreference::Stability
    );
    // Draft change must NOT have committed to streamer yet!
    assert_eq!(
        app.streamer.buffering_policy().preference,
        BufferingPreference::Balanced
    );

    // Press `d` inside Advanced Audio Settings -> opens Diagnostics Details modal on top!
    app.handle_key_event(KeyEvent::new(KeyCode::Char('d'), KeyModifiers::NONE))
        .await;
    assert_eq!(app.active_modal(), Some(ActiveModal::AudioDiagnostics));
    let det_frame = routing_frame(&mut app, 140, 36);
    assert!((0..36).any(|y| routing_row(&det_frame, y).contains("Audio Diagnostics & Recovery Details")));
    assert!((0..36).any(|y| routing_row(&det_frame, y).contains("Copy Summary")));

    // Esc closes Details, revealing Advanced Audio Settings underneath.
    app.handle_key_event(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE))
        .await;
    assert_eq!(app.active_modal(), Some(ActiveModal::AudioSettings));

    // Click `[ Apply ]` -> commits draft live with zero restart and closes modal!
    let dialog2 = routing_frame(&mut app, 140, 36);
    layout_mouse(
        &mut app,
        layout_label(&dialog2, "[ Apply ]"),
        crossterm::event::MouseEventKind::Down(MouseButton::Left),
    );
    assert!(app.audio_settings_modal.is_none());
    assert_eq!(app.streamer.buffering_policy().mode, BufferingMode::Automatic);
    assert_eq!(
        app.streamer.buffering_policy().preference,
        BufferingPreference::Stability
    );

    // `:audio` and `:audio-details` commands open their respective modals cleanly.
    app.execute_command(":audio-details");
    assert_eq!(app.active_modal(), Some(ActiveModal::AudioDiagnostics));
    // Verify narrow terminal renders Diagnostics modal without panicking.
    let _ = routing_frame(&mut app, 28, 12);
    app.audio_diagnostics_modal.close();

    app.execute_command(":audio");
    assert_eq!(app.active_modal(), Some(ActiveModal::AudioSettings));
    // Open Mode dropdown via Enter, then click "Manual" choice (which overlaps Preference row)
    // to verify reverse hit-testing gives dropdown choices priority over underlying fields.
    app.handle_key_event(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE))
        .await;
    let dd_frame = routing_frame(&mut app, 140, 36);
    layout_mouse(
        &mut app,
        layout_label(&dd_frame, "Manual"),
        crossterm::event::MouseEventKind::Down(MouseButton::Left),
    );
    assert_eq!(
        app.audio_settings_modal.as_ref().unwrap().draft.mode,
        BufferingMode::Manual
    );
    // Verify narrow terminal renders Settings modal without panicking.
    let _ = routing_frame(&mut app, 28, 12);
    app.audio_settings_modal = None;
}

#[test]
fn audio_recovery_ui_renders_all_geometries_and_readings_28x8() {
    let mut app = routing_fixture();
    app.layout_settings.set_fixture(
        LayoutTarget::AudioOutput,
        routing_preference(Preset::Auto, 100, 100),
    );

    // Exercise every Section 8 geometry including Readings (28x8 body -> 28x15 total)
    // and narrow Paired width 90 (health_inner < 48 wraps actions onto 2 rows).
    for (w, h) in [
        (28, 15),
        (49, 40),
        (80, 20),
        (89, 40),
        (90, 27),
        (100, 24),
        (140, 36),
        (240, 76),
    ] {
        let frame = routing_frame(&mut app, w, h);
        let text: String = (0..h)
            .map(|y| routing_row(&frame, y))
            .collect::<Vec<_>>()
            .join("\n");
        if w == 28 && h == 15 {
            assert!(
                text.contains("[ Actions (.) ]"),
                "Readings 28x8 must expose [ Actions (.) ]"
            );
            assert!(app.system_eq_hitboxes.routing_actions_btn.width > 0);
        } else if w == 90 && h == 27 {
            assert!(app.system_eq_hitboxes.routing_advanced_btn.width > 0);
            assert!(app.system_eq_hitboxes.routing_resync_btn.width > 0);
            assert!(app.system_eq_hitboxes.routing_pause_btn.width > 0);
            assert!(app.system_eq_hitboxes.routing_details_btn.width > 0);
        }
    }
}

#[test]
fn match_picker_mouse_clicks_scroll_double_click_and_blocks_background_queue() {
    use crate::harvest::playlist_parser::StreamingService;
    use crate::harvest::stream_resolver::StreamMatchCandidate;
    use crate::queue::StreamQueueItem;
    use crossterm::event::{MouseButton, MouseEventKind};

    let mut app = App::new_test();
    app.mode_modal.is_open = false;
    app.active_mode = WorkstationMode::StreamingHub;
    app.streaming_hub.queue.push(StreamQueueItem {
        title: "Instant Crush".to_string(),
        artist: "Daft Punk".to_string(),
        service: StreamingService::Spotify,
        source_query: "Daft Punk - Instant Crush".to_string(),
        duration_secs: Some(337),
        ..Default::default()
    });
    app.streaming_hub.queue.push(StreamQueueItem {
        title: "Genesis".to_string(),
        artist: "Justice".to_string(),
        service: StreamingService::Spotify,
        source_query: "Justice - Genesis".to_string(),
        duration_secs: Some(234),
        ..Default::default()
    });
    app.streaming_hub.ensure_unique_entry_ids();
    app.streaming_hub.selected_idx = 0;
    let entry_id = app.streaming_hub.queue[0].entry_id;

    app.streaming_hub.open_match_picker();
    let candidates: Vec<StreamMatchCandidate> = (0..6)
        .map(|i| StreamMatchCandidate {
            id: format!("vid{i}"),
            title: format!("Instant Crush Take {}", i + 1),
            uploader: "Daft Punk".to_string(),
            duration_secs: Some(337 + i as u32),
            url: format!("https://www.youtube.com/watch?v=vid{i}"),
            source_label: "YouTube Audio (yt-dlp)".to_string(),
        })
        .collect();
    let _ = app.streaming_hub.alt_match_tx.send((entry_id, Ok(candidates)));
    app.streaming_hub.poll_stream_worker();

    let _ = routing_frame(&mut app, 120, 34);
    let mhb = app.streaming_hub.match_picker_hitboxes.clone();
    assert!(mhb.candidate_rows.len() >= 2);

    // 1. Clicking second candidate row selects candidate index 1 without changing background queue selection
    let (row1_rect, row1_idx) = mhb.candidate_rows[1];
    assert_eq!(row1_idx, 1);
    layout_mouse(
        &mut app,
        row1_rect,
        MouseEventKind::Down(MouseButton::Left),
    );
    assert_eq!(app.streaming_hub.match_picker_selected, 1);
    assert_eq!(app.streaming_hub.selected_idx, 0);

    // 2. Scroll wheel moves match picker selection, not background queue
    layout_mouse(
        &mut app,
        mhb.modal_rect,
        MouseEventKind::ScrollDown,
    );
    assert_eq!(app.streaming_hub.match_picker_selected, 2);
    assert_eq!(app.streaming_hub.selected_idx, 0);

    // 3. Clicking [ / Refine ] activates inline query edit mode
    layout_mouse(
        &mut app,
        mhb.btn_refine,
        MouseEventKind::Down(MouseButton::Left),
    );
    assert!(app.streaming_hub.match_picker_editing_query);

    // 4. Clicking [ Copy URL ] copies candidate #2's URL
    layout_mouse(
        &mut app,
        mhb.btn_copy_url,
        MouseEventKind::Down(MouseButton::Left),
    );
    assert!(app.streaming_hub.status_message.contains("vid2"));

    // 5. Clicking outside modal closes it without leaking to background queue
    layout_mouse(
        &mut app,
        Rect::new(0, 0, 1, 1),
        MouseEventKind::Down(MouseButton::Left),
    );
    assert!(!app.streaming_hub.match_picker_open);
    assert_eq!(app.streaming_hub.selected_idx, 0);

    // 6. Re-open and double-click candidate #1 to switch match & close modal
    app.streaming_hub.open_match_picker();
    let candidates2: Vec<StreamMatchCandidate> = (0..3)
        .map(|i| StreamMatchCandidate {
            id: format!("alt{i}"),
            title: format!("Alt Recording {}", i + 1),
            uploader: "Daft Punk - Topic".to_string(),
            duration_secs: Some(337),
            url: format!("https://www.youtube.com/watch?v=alt{i}"),
            source_label: "YouTube Audio (yt-dlp)".to_string(),
        })
        .collect();
    let _ = app
        .streaming_hub
        .alt_match_tx
        .send((entry_id, Ok(candidates2)));
    app.streaming_hub.poll_stream_worker();
    let _ = routing_frame(&mut app, 120, 34);
    let mhb2 = app.streaming_hub.match_picker_hitboxes.clone();
    let (cand1_rect, _) = mhb2.candidate_rows[1];
    app.last_click = None;
    layout_mouse(
        &mut app,
        cand1_rect,
        MouseEventKind::Down(MouseButton::Left),
    );
    assert!(app.streaming_hub.match_picker_open);
    layout_mouse(
        &mut app,
        cand1_rect,
        MouseEventKind::Down(MouseButton::Left),
    );
    assert!(!app.streaming_hub.match_picker_open);
    assert_eq!(
        app.streaming_hub.queue[0].source_query,
        "https://www.youtube.com/watch?v=alt1"
    );
}

#[tokio::test]
async fn unified_settings_popup_backslash_tabs_inline_controls_filter_and_z_order() {
    use crate::dsp::streamer::buffering::BufferingMode;
    use crate::ui::app_settings::AppSettingsStore;
    use crate::ui::context_menu::ContextAction;
    use crate::ui::settings_modal::{SettingsAction, SettingsTab};
    use crate::ui::theme::ThemeKind;
    use crossterm::event::{KeyCode, KeyEvent, MouseButton, MouseEventKind};

    let mut app = App::new_test();
    app.mode_modal.is_open = false;

    // 1. Pressing `\` opens Settings on the active workstation's subtab
    for (mode, expected_tab) in [
        (WorkstationMode::SystemEq, SettingsTab::EqSound),
        (WorkstationMode::Downloader, SettingsTab::Downloads),
        (WorkstationMode::StreamingHub, SettingsTab::Stream),
    ] {
        app.active_mode = mode;
        app.settings_modal = None;
        app.handle_key_event(KeyEvent::from(KeyCode::Char('\\')))
            .await;
        assert_eq!(app.active_modal(), Some(ActiveModal::Settings));
        assert_eq!(
            app.settings_modal.as_ref().unwrap().active_tab,
            expected_tab
        );
        // Pressing `\` again toggles closed
        app.handle_key_event(KeyEvent::from(KeyCode::Char('\\')))
            .await;
        assert_eq!(app.active_modal(), None);
    }

    // 2. Typing `\` inside Stream search input must type `\` and NOT open Settings
    app.active_mode = WorkstationMode::StreamingHub;
    app.streaming_hub.is_editing_search = true;
    app.streaming_hub.search_input.clear();
    app.handle_key_event(KeyEvent::from(KeyCode::Char('\\')))
        .await;
    assert!(app.settings_modal.is_none());
    assert_eq!(app.streaming_hub.search_input, "\\");
    app.streaming_hub.is_editing_search = false;

    // 3. Context menu `OpenSettings` & `:settings` & bottom `[ \ Settings ]` button all open Settings
    app.execute_context_action(ContextAction::OpenSettings);
    assert_eq!(app.active_modal(), Some(ActiveModal::Settings));
    app.handle_key_event(KeyEvent::from(KeyCode::Esc)).await;
    assert_eq!(app.active_modal(), None);

    app.execute_command(":settings");
    assert_eq!(app.active_modal(), Some(ActiveModal::Settings));
    app.handle_key_event(KeyEvent::from(KeyCode::Esc)).await;

    let _ = routing_frame(&mut app, 110, 32);
    let settings_btn = app.settings_btn_rect;
    assert!(settings_btn.width > 0);
    layout_mouse(
        &mut app,
        settings_btn,
        MouseEventKind::Down(MouseButton::Left),
    );
    assert_eq!(app.active_modal(), Some(ActiveModal::Settings));

    // 4. Switch subtabs with 1-4 and render both wide and narrow (44x14) without panics
    for (ch, tab) in [
        ('1', SettingsTab::General),
        ('2', SettingsTab::EqSound),
        ('3', SettingsTab::Downloads),
        ('4', SettingsTab::Stream),
    ] {
        app.handle_key_event(KeyEvent::from(KeyCode::Char(ch))).await;
        assert_eq!(app.settings_modal.as_ref().unwrap().active_tab, tab);
        let _ = routing_frame(&mut app, 110, 32);
        let _ = routing_frame(&mut app, 44, 14);
    }

    // 5. Inline live toggles & persistence: Theme, Buffering (0 hardware restarts), Game Mode,
    //    DAC Flavor, Hearing Safe Limit, Downloader Policy/Lyrics, and Stream Visualizer/Shuffle
    let prev_theme = app.theme.kind;
    app.handle_settings_action(SettingsAction::CycleTheme { forward: true });
    assert_ne!(app.theme.kind, prev_theme);
    assert_eq!(app.app_settings.data().theme, app.theme.kind);
    let reloaded = AppSettingsStore::load_from(app.app_settings.path().to_path_buf());
    assert_eq!(reloaded.data().theme, app.theme.kind);

    let before_route_gen = app.streamer.engine_snapshot().generation;
    app.handle_settings_action(SettingsAction::ToggleBufferingMode);
    let after_snap = app.streamer.engine_snapshot();
    assert_eq!(after_snap.policy.mode, BufferingMode::Manual);
    assert_eq!(
        after_snap.generation, before_route_gen,
        "Live buffering toggle from Settings must cause 0 hardware restarts"
    );

    let prev_game = app.streamer.is_game_mode_enabled();
    app.handle_settings_action(SettingsAction::ToggleGameMode);
    assert_ne!(app.streamer.is_game_mode_enabled(), prev_game);

    let prev_dac = app.streamer.current_dac_flavor();
    app.handle_settings_action(SettingsAction::CycleDacFlavor { forward: true });
    assert_ne!(app.streamer.current_dac_flavor(), prev_dac);

    let prev_limit = app.hearing_safety.config.safe_limit_db;
    app.handle_settings_action(SettingsAction::AdjustHearingSafeLimit(5));
    assert_eq!(
        app.hearing_safety.config.safe_limit_db,
        prev_limit.saturating_add(5).min(95)
    );

    let prev_policy = app.downloader.selected_policy;
    let prev_lyrics = app.downloader.download_lyrics;
    app.handle_settings_action(SettingsAction::CycleDownloadPolicy { forward: true });
    app.handle_settings_action(SettingsAction::ToggleDownloadLyrics);
    assert_ne!(app.downloader.selected_policy, prev_policy);
    assert_ne!(app.downloader.download_lyrics, prev_lyrics);

    let prev_viz = app.streaming_hub.viz_mode;
    let prev_shuffle = app.streaming_hub.shuffle;
    app.handle_settings_action(SettingsAction::CycleStreamVizMode { forward: true });
    app.handle_settings_action(SettingsAction::ToggleStreamShuffle);
    assert_ne!(app.streaming_hub.viz_mode, prev_viz);
    assert_ne!(app.streaming_hub.shuffle, prev_shuffle);

    // 6. Deep-linked modals open cleanly ON TOP of Settings and return to Settings on Esc
    app.handle_settings_action(SettingsAction::OpenHearingCalibration);
    assert_eq!(app.active_modal(), Some(ActiveModal::HearingSafety));
    let _ = routing_frame(&mut app, 110, 32);
    app.handle_key_event(KeyEvent::from(KeyCode::Esc)).await;
    assert_eq!(app.active_modal(), Some(ActiveModal::Settings));

    app.handle_settings_action(SettingsAction::OpenAudioDiagnostics);
    assert_eq!(app.active_modal(), Some(ActiveModal::AudioDiagnostics));
    app.handle_key_event(KeyEvent::from(KeyCode::Esc)).await;
    assert_eq!(app.active_modal(), Some(ActiveModal::Settings));

    app.handle_settings_action(SettingsAction::OpenLayoutEditor);
    assert_eq!(app.active_modal(), Some(ActiveModal::Layout));
    let _ = routing_frame(&mut app, 110, 32);
    app.handle_key_event(KeyEvent::from(KeyCode::Esc)).await;
    assert_eq!(app.active_modal(), Some(ActiveModal::Settings));

    // 7. `/` cross-tab filter finds Theme from any subtab and cycles it via Enter
    app.handle_key_event(KeyEvent::from(KeyCode::Char('4'))).await;
    let theme_before_filter = app.theme.kind;
    app.handle_key_event(KeyEvent::from(KeyCode::Char('/'))).await;
    for c in "theme".chars() {
        app.handle_key_event(KeyEvent::from(KeyCode::Char(c))).await;
    }
    app.handle_key_event(KeyEvent::from(KeyCode::Enter)).await;
    let _ = routing_frame(&mut app, 110, 32);
    app.handle_key_event(KeyEvent::from(KeyCode::Enter)).await;
    assert_ne!(app.theme.kind, theme_before_filter);
    assert_ne!(app.theme.kind, ThemeKind::CyberpunkNeon);

    // Clean up temp settings file created by test
    let _ = std::fs::remove_file(app.app_settings.path());
}
