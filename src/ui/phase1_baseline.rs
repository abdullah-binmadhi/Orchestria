//! Offline playback probes for the v1.5.2 reliability plan.
use super::{DownloaderState, StreamingHubState};
use crate::dsp::player::test_support::{
    wait_for_result, wait_for_workers_idle, write_wav, DecodeGate,
};
use crate::dsp::player::{
    AsyncLoadResult, MAX_ASYNC_LOAD_RESULTS, MAX_DECODE_WORKERS, STREAM_RING_CAPACITY,
};
use crate::dsp::{AudioPipeline, PlaybackErrorKind, PlaybackOwner, TrackInfo, TrackPlayer};
use crate::harvest::stream_resolver::{AudioQualityTier, MediaProperties};
use crate::queue::{
    LoopMode, StreamItemStatus, StreamOperationKind, StreamQueueItem, StreamWorkerEvent,
};
use std::path::PathBuf;
use std::sync::{mpsc, Arc};
use std::time::{Duration, Instant};

fn play_hub_and_wait(hub: &mut StreamingHubState, idx: usize) {
    hub.play_track_at_index(idx);
    let player = Arc::clone(hub.player.as_ref().expect("player attached"));
    let gen = hub
        .active_playback_gen
        .expect("async playback generation tracked");
    let res = wait_for_result(&player, gen);
    assert!(
        res.result.is_ok(),
        "expected track {idx} load success, got {:?}",
        res.result
    );
    hub.poll_stream_worker();
    assert_eq!(hub.queue[idx].status, StreamItemStatus::Playing);
}

struct MediaDir(PathBuf);

impl MediaDir {
    fn new(label: &str) -> Self {
        let path = std::env::temp_dir().join(format!("orch-{label}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&path);
        std::fs::create_dir_all(&path).unwrap();
        Self(path)
    }
}

impl Drop for MediaDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[test]
fn phase1_b1_superseded_results() {
    let dir = MediaDir::new("switch");
    let a = dir.0.join("A.wav");
    let b = dir.0.join("B.wav");
    write_wav(&a, 48_000, &[8192; 12_000]);
    write_wav(&b, 48_000, &[-8192; 12_000]);
    let mut failures = Vec::new();
    for (case, path) in [("success", a), ("error", dir.0.join("missing.wav"))] {
        let mut ui = DownloaderState::new();
        ui.player = Arc::new(TrackPlayer::new(48_000.0));
        ui.player.set_volume(1.0);
        let generation = ui.player.start_streaming_file(path, true);
        let queued = wait_for_result(&ui.player, generation);
        assert_eq!(queued.result.is_ok(), case == "success");
        let info = ui.player.load_file(&b).unwrap();
        ui.player.play();
        ui.active_lab_track = Some(b.clone());
        ui.status_message = format!("Playing: '{}'", info.title);
        let expected_status = ui.status_message.clone();
        ui.poll_updates();
        let current = ui.player.track_info().unwrap();
        let mut frames = [[0.0; 2]; 256];
        assert_eq!(ui.player.read_frames(&mut frames), frames.len());
        println!(
            "B1 case={case} queued_generation={generation} replacement=B engine={} \
             selected={:?} status={:?} first_sample={}",
            current.title,
            ui.active_lab_track.as_ref().and_then(|p| p.file_name()),
            ui.status_message,
            frames[0][0]
        );
        assert_eq!(current.file_path, b);
        let expected = -0.25 * ui.player.volume();
        assert!(
            expected < 0.0,
            "use a disposable profile with audible volume"
        );
        assert!(frames.iter().all(|frame| *frame == [expected; 2]));
        if ui.active_lab_track.as_ref() != Some(&b) || ui.status_message != expected_status {
            failures.push(case);
        }
    }
    assert!(failures.is_empty(), "B1 stale UI results {failures:?}");
}

#[test]
fn phase1_b2_shared_completion() {
    let dir = MediaDir::new("completion");
    let album = dir.0.join("album");
    std::fs::create_dir(&album).unwrap();
    let first = album.join("A.wav");
    write_wav(&first, 48_000, &[8192; 12_000]);
    write_wav(&album.join("B.wav"), 48_000, &[4096; 12_000]);
    let stream = dir.0.join("stream.wav");
    write_wav(&stream, 48_000, &[-8192; 131]);
    let mut library = DownloaderState::new();
    library.player = Arc::new(TrackPlayer::new(48_000.0));
    library.library.scan_directory(&dir.0);
    assert!(library.load_path_into_player(&first, true));
    assert!(wait_for_result(&library.player, 1).result.is_ok());
    library.poll_updates();
    assert_eq!(library.active_album_context, Some((0, 0)));
    let mut hub = StreamingHubState::new_clean();
    hub.player = Some(library.player.clone());
    hub.loop_mode = LoopMode::Single;
    hub.queue.push(StreamQueueItem {
        audio_file_path: Some(stream),
        media_info: Some(MediaProperties::default()),
        ..Default::default()
    });
    play_hub_and_wait(&mut hub, 0);
    let mut block = [[1.0; 2]; 256];
    assert_eq!(library.player.read_frames(&mut block), 131);
    assert!(block[131..].iter().all(|frame| *frame == [0.0; 2]));
    assert!(library.player.is_finished());
    // Dispatch through the single authoritative completion handler with the album context still present.
    crate::ui::app::dispatch_playback_completion(&mut library, &mut hub);
    let library_took_event = library.active_album_context != Some((0, 0));
    hub.poll_stream_worker();
    println!(
        "B2 stream_eof=131 library_took_event={library_took_event} album_position={:?} \
         stream_status={:?}",
        library.active_album_context, hub.status_message
    );
    library.player.cancel_decode();
    assert_eq!(library.active_album_context, Some((0, 0)));
    assert!(hub.status_message.starts_with("Looping Track"));
}

#[test]
fn phase1_b3_decode_thread() {
    use crossterm::event::KeyCode;
    use ratatui::backend::TestBackend;
    use ratatui::Terminal;

    let dir = MediaDir::new("decode");
    let path_a = dir.0.join("track_a.wav");
    let path_b = dir.0.join("track_b.wav");
    write_wav(&path_a, 48_000, &[8192; 12_000]);
    write_wav(&path_b, 48_000, &[-8192; 12_000]);

    for cached in [true, false] {
        let mut hub = StreamingHubState::new_clean();
        let player = Arc::new(TrackPlayer::new(48_000.0));
        hub.player = Some(Arc::clone(&player));
        let mut item_a = StreamQueueItem {
            title: "Track A".into(),
            artist: "Test".into(),
            media_info: Some(MediaProperties::default()),
            ..Default::default()
        };
        let item_b = StreamQueueItem {
            title: "Track B".into(),
            artist: "Test".into(),
            audio_file_path: Some(path_b.clone()),
            media_info: Some(MediaProperties::default()),
            ..Default::default()
        };
        let branch = if cached {
            item_a.audio_file_path = Some(path_a.clone());
            "cached"
        } else {
            let operation_id = hub.allocate_operation_id();
            hub.active_play_op_id = Some(operation_id);
            item_a.active_op_id = Some(operation_id);
            hub.stream_tx
                .send(StreamWorkerEvent {
                    operation_id,
                    queue_generation: hub.queue_generation,
                    entry_id: item_a.entry_id,
                    kind: StreamOperationKind::Play,
                    outcome: Ok((
                        path_a.clone(),
                        MediaProperties::default(),
                        AudioQualityTier::Unknown,
                        "WAV".into(),
                    )),
                })
                .unwrap();
            "resolved"
        };
        hub.queue.push(item_a);
        hub.queue.push(item_b);

        let (entered, ready) = mpsc::sync_channel(1);
        let (release, resume) = mpsc::channel();
        *player.async_gate.lock().unwrap() = Some(DecodeGate { entered, resume });

        let ui_thread_id = std::thread::current().id();
        let tick_start = Instant::now();
        if cached {
            hub.play_track_at_index(0);
        } else {
            hub.poll_stream_worker();
        }
        let ui_tick_elapsed = tick_start.elapsed();

        let decoder_id = ready
            .recv_timeout(Duration::from_secs(10))
            .expect("decoder watchdog");
        assert_ne!(
            decoder_id, ui_thread_id,
            "B3 branch {branch} must decode off the UI thread"
        );
        assert_eq!(hub.queue[0].status, StreamItemStatus::Resolving);

        // While A is held behind the barrier: input, redraw, cancel, and selecting B must all succeed.
        hub.handle_key(KeyCode::Down);
        assert_eq!(hub.selected_idx, 1);

        let backend = TestBackend::new(120, 36);
        let mut terminal = Terminal::new(backend).unwrap();
        let theme =
            crate::ui::theme::ThemePalette::for_kind(crate::ui::theme::ThemeKind::CyberpunkNeon);
        terminal
            .draw(|f| hub.render(f, f.area(), &theme))
            .expect("redraw while decoder held");

        let cancelled_gen = player.cancel_decode();
        assert!(cancelled_gen > 0);

        play_hub_and_wait(&mut hub, 1);
        assert_eq!(hub.currently_playing_idx, Some(1));
        assert_eq!(player.track_info().unwrap().file_path, path_b);
        assert!(player.is_playing());
        assert!(player.active_decode_workers() <= MAX_DECODE_WORKERS);

        // Release A's barrier only AFTER input, redraw, cancel, and selecting B completed.
        release.send(()).unwrap();
        let deadline = Instant::now() + Duration::from_secs(10);
        while player.active_decode_workers() > 0 && Instant::now() < deadline {
            std::thread::yield_now();
        }
        assert_eq!(player.active_decode_workers(), 0);

        hub.poll_stream_worker();
        assert_eq!(hub.currently_playing_idx, Some(1));
        assert_eq!(hub.queue[1].status, StreamItemStatus::Playing);
        assert_eq!(player.track_info().unwrap().file_path, path_b);
        assert!(player.streaming_buffered_frames() <= STREAM_RING_CAPACITY);
        println!(
            "B3 branch={branch} ui_tick_us={} on_ui_thread=false selected_b_before_release=true \
             workers_after={} buffered={}",
            ui_tick_elapsed.as_micros(),
            player.active_decode_workers(),
            player.streaming_buffered_frames()
        );
    }
}

fn next_seed(state: &mut u64) -> u64 {
    let mut x = *state;
    x ^= x << 13;
    x ^= x >> 7;
    x ^= x << 17;
    *state = x;
    x
}

fn make_track_info(path: &std::path::Path, title: &str) -> TrackInfo {
    TrackInfo {
        file_path: path.to_path_buf(),
        title: title.to_string(),
        artist: "Test".to_string(),
        duration_secs: 0.25,
        sample_rate: 48_000,
        channels: 2,
        format: "WAV".to_string(),
    }
}

#[test]
fn b1_ten_thousand_seeded_switches_and_stale_guards() {
    let dir = MediaDir::new("b1-seeded");
    let album_a = dir.0.join("AlbumA");
    let album_b = dir.0.join("AlbumB");
    std::fs::create_dir(&album_a).unwrap();
    std::fs::create_dir(&album_b).unwrap();
    let a = album_a.join("A.wav");
    let b = album_b.join("B.wav");
    let missing = dir.0.join("missing.wav");
    write_wav(&a, 48_000, &[8192; 12_000]);
    write_wav(&b, 48_000, &[-8192; 12_000]);

    let mut ui = DownloaderState::new();
    ui.player = Arc::new(TrackPlayer::new(48_000.0));
    ui.library.scan_directory(&dir.0);

    // 1. Stale worker cannot inject audio samples into a replacement stream's ring.
    let stale_gen =
        ui.player
            .start_streaming_session(a.clone(), 0.0, false, PlaybackOwner::Library, 0, 0);
    let _ = wait_for_result(&ui.player, stale_gen);
    let current_gen =
        ui.player
            .start_streaming_session(b.clone(), 0.0, false, PlaybackOwner::Library, 0, 0);
    let _ = wait_for_result(&ui.player, current_gen);
    // Wait for `current_gen`'s decode worker to finish pushing the remaining chunks of `B.wav`
    // so `before_buf` observes a quiescent ring buffer rather than racing the active worker.
    wait_for_workers_idle(&ui.player);
    let before_buf = ui.player.streaming_buffered_frames();
    assert!(
        ui.player
            .push_streaming_chunk_for_test(stale_gen, &[[0.99; 2]; 256])
            .is_none(),
        "superseded generation must not write samples into replacement ring"
    );
    assert_eq!(ui.player.streaming_buffered_frames(), before_buf);
    let _ = ui.player.poll_async_load();

    // 2. Pause state is preserved across async completion when user pauses while decoding.
    let (entered, ready) = mpsc::sync_channel(1);
    let (release, resume) = mpsc::channel();
    *ui.player.async_gate.lock().unwrap() = Some(DecodeGate { entered, resume });
    assert!(ui.load_path_into_player(&a, true));
    let pause_gen = ui.player.current_generation();
    let _ = ready
        .recv_timeout(Duration::from_secs(10))
        .expect("async gate enter");
    ui.player.pause();
    release.send(()).unwrap();
    let pause_res = wait_for_result(&ui.player, pause_gen);
    assert!(!pause_res.autoplay);
    assert!(!ui.player.is_playing());
    ui.poll_updates();
    assert!(ui.status_message.starts_with("Loaded: 'A'"));
    assert!(!ui.player.is_playing());

    // 3. Cancel immediately before publication rejects late worker output.
    let (entered2, ready2) = mpsc::sync_channel(1);
    let (release2, resume2) = mpsc::channel();
    *ui.player.async_gate.lock().unwrap() = Some(DecodeGate {
        entered: entered2,
        resume: resume2,
    });
    let cancelled_gen =
        ui.player
            .start_streaming_session(a.clone(), 0.0, true, PlaybackOwner::Library, 0, 0);
    let _ = ready2
        .recv_timeout(Duration::from_secs(10))
        .expect("cancel gate enter");
    let after_cancel_gen = ui.player.cancel_decode();
    assert!(after_cancel_gen > cancelled_gen);
    release2.send(()).unwrap();
    wait_for_workers_idle(&ui.player);
    assert!(ui.player.poll_async_load().is_none());
    assert!(!ui.player.is_playing());
    assert!(ui.player.track_info().is_none());

    // 4. Stale queue flood never starves the active generation's result.
    let flood_gen = ui
        .player
        .load_file_for_session(&b, PlaybackOwner::Library, 0, 0)
        .map(|_| ui.player.current_generation())
        .unwrap();
    for i in 0..500u64 {
        ui.player
            .inject_stale_async_result_for_test(AsyncLoadResult {
                generation: flood_gen.saturating_sub(1).saturating_sub(i % 5),
                owner: PlaybackOwner::Library,
                owner_entry_id: 0,
                owner_context_id: 0,
                path: a.clone(),
                autoplay: true,
                error_kind: None,
                result: Ok(make_track_info(&a, "A")),
            });
    }
    ui.player
        .inject_stale_async_result_for_test(AsyncLoadResult {
            generation: flood_gen,
            owner: PlaybackOwner::Library,
            owner_entry_id: 0,
            owner_context_id: 0,
            path: b.clone(),
            autoplay: false,
            error_kind: None,
            result: Ok(make_track_info(&b, "B")),
        });
    ui.poll_updates();
    assert_eq!(ui.active_lab_track.as_ref(), Some(&b));
    assert!(ui.status_message.starts_with("Loaded: 'B'"));
    assert_eq!(ui.player.async_result_queue_len_for_test(), 0);
    let _ = MAX_ASYNC_LOAD_RESULTS;

    // 5. 10,000 seeded switch operations across A -> B -> A, duplicate hub entries,
    //    out-of-order completion, stop/clear/seek/restart/cancel invalidation.
    let mut hub = StreamingHubState::new_clean();
    hub.player = Some(Arc::clone(&ui.player));
    let dup1 = StreamQueueItem {
        title: "Dup".into(),
        artist: "Test".into(),
        source_query: "Test - Dup".into(),
        audio_file_path: Some(a.clone()),
        media_info: Some(MediaProperties::default()),
        ..Default::default()
    };
    let dup2 = StreamQueueItem {
        title: "Dup".into(),
        artist: "Test".into(),
        source_query: "Test - Dup".into(),
        audio_file_path: Some(a.clone()),
        media_info: Some(MediaProperties::default()),
        ..Default::default()
    };
    let dup1_id = dup1.entry_id;
    let dup2_id = dup2.entry_id;
    assert_ne!(dup1_id, dup2_id);
    hub.queue.push(dup1);
    hub.queue.push(dup2);

    let mut rng = 0xB15E_ED20_2612_2801u64;
    let mut requested = 0usize;
    let mut cancelled = 0usize;
    let mut completed = 0usize;
    let mut accepted = 0usize;
    let mut accepted_stale_ok = 0usize;
    let mut accepted_stale_err = 0usize;
    let mut last_path = a.clone();
    let mut prev_gens: Vec<(u64, PathBuf, bool)> = Vec::new();

    for step in 0..10_000usize {
        requested += 1;
        let pick = next_seed(&mut rng) % 10;
        // Alternate A -> B -> A deterministically on every 3rd step to cover identical-path ABA.
        let path = if step % 3 == 0 {
            a.clone()
        } else if step % 3 == 1 {
            b.clone()
        } else {
            a.clone()
        };
        let is_err = pick == 9;
        let sent_path = if is_err {
            missing.clone()
        } else {
            path.clone()
        };
        last_path = path.clone();

        // Advance session via stop / clear / seek / restart / cancel / hub duplicate switch.
        let gen = match pick {
            0..=2 => {
                // Cancel previous in-flight session and start a replacement.
                if !prev_gens.is_empty() {
                    cancelled += 1;
                }
                let g = ui.player.cancel_decode();
                prev_gens.push((g, sent_path.clone(), is_err));
                g
            }
            3 => {
                ui.player.stop();
                ui.player.current_generation()
            }
            4 => {
                ui.player.clear();
                ui.player.current_generation()
            }
            5 => {
                ui.player.seek_to_secs(0.05);
                ui.player.current_generation()
            }
            6 => {
                ui.player.restart();
                ui.player.current_generation()
            }
            7 => {
                // Queue a duplicate-entry hub resolver event for the superseded entry_id
                // and verify active_play_op_id rejects stale completions.
                let op1 = hub.allocate_operation_id();
                let op2 = hub.allocate_operation_id();
                hub.active_play_op_id = Some(op2);
                hub.queue[0].active_op_id = None;
                hub.queue[1].active_op_id = Some(op2);
                hub.stream_tx
                    .send(StreamWorkerEvent {
                        operation_id: op1,
                        queue_generation: hub.queue_generation,
                        entry_id: dup1_id,
                        kind: StreamOperationKind::Play,
                        outcome: Err("stale duplicate err".into()),
                    })
                    .unwrap();
                hub.poll_stream_worker();
                assert_ne!(
                    hub.queue[0].status,
                    crate::queue::StreamItemStatus::Failed("stale duplicate err".into())
                );
                ui.player.cancel_decode()
            }
            _ => ui.player.cancel_decode(),
        };

        // Inject out-of-order stale success/error from earlier generations.
        if let Some(&(old_gen, ref old_path, old_err)) = prev_gens.last() {
            if old_gen != gen {
                completed += 1;
                ui.player
                    .inject_stale_async_result_for_test(AsyncLoadResult {
                        generation: old_gen,
                        owner: PlaybackOwner::Library,
                        owner_entry_id: 0,
                        owner_context_id: 0,
                        path: old_path.clone(),
                        autoplay: true,
                        error_kind: if old_err {
                            Some(PlaybackErrorKind::DecoderFailed)
                        } else {
                            None
                        },
                        result: if old_err {
                            Err("stale error".into())
                        } else {
                            Ok(make_track_info(old_path, "STALE"))
                        },
                    });
            }
        }
        let sentinel_status = format!("sentinel-{step}");
        ui.active_lab_track = Some(path.clone());
        ui.status_message = sentinel_status.clone();
        ui.poll_updates();
        if ui.status_message != sentinel_status {
            if ui.status_message.starts_with("Failed to load") {
                accepted_stale_err += 1;
            } else {
                accepted_stale_ok += 1;
            }
            accepted += 1;
        }
        if prev_gens.len() > 16 {
            prev_gens.drain(..8);
        }
    }

    // Final valid request must complete cleanly with matching metadata, album context, and audio.
    let final_path = if last_path == a { b } else { a };
    let expected_album = ui.library.find_album_track_context(&final_path);
    let expected_sample = if final_path.file_name().unwrap() == "A.wav" {
        0.25 * ui.player.volume()
    } else {
        -0.25 * ui.player.volume()
    };
    assert!(ui.load_path_into_player(&final_path, true));
    let final_gen = ui.player.current_generation();
    let final_res = wait_for_result(&ui.player, final_gen);
    assert!(final_res.result.is_ok());
    completed += 1;
    ui.poll_updates();
    accepted += 1;

    assert_eq!(requested, 10_000);
    assert_eq!(accepted_stale_ok, 0);
    assert_eq!(accepted_stale_err, 0);
    assert_eq!(ui.active_lab_track.as_ref(), Some(&final_path));
    assert_eq!(ui.active_album_context, expected_album);
    let info = ui.player.track_info().unwrap();
    assert_eq!(info.file_path, final_path);
    let mut frames = [[0.0f32; 2]; 128];
    assert_eq!(ui.player.read_frames(&mut frames), 128);
    assert!(frames
        .iter()
        .all(|f| (f[0] - expected_sample).abs() < 1e-3 && (f[1] - expected_sample).abs() < 1e-3));
    println!(
        "B1 seeded: requested={requested} cancelled={cancelled} completed={completed} \
         accepted={accepted} stale_ok={accepted_stale_ok} stale_err={accepted_stale_err}"
    );
}

#[test]
fn b2_all_completion_sequences_both_poll_orders() {
    let dir = MediaDir::new("b2-sequences");
    let album = dir.0.join("album");
    std::fs::create_dir(&album).unwrap();
    let lib_a = album.join("A.wav");
    let lib_b = album.join("B.wav");
    let stream1 = dir.0.join("S1.wav");
    let stream2 = dir.0.join("S2.wav");
    write_wav(&lib_a, 48_000, &[8192; 12_000]);
    write_wav(&lib_b, 48_000, &[4096; 12_000]);
    write_wav(&stream1, 48_000, &[-8192; 131]);
    write_wav(&stream2, 48_000, &[-4096; 131]);

    let run_polls = |lib: &mut DownloaderState, hub: &mut StreamingHubState, reversed: bool| {
        for _ in 0..3 {
            if reversed {
                hub.poll_stream_worker();
                lib.poll_updates();
                crate::ui::app::dispatch_playback_completion(lib, hub);
            } else {
                lib.poll_updates();
                crate::ui::app::dispatch_playback_completion(lib, hub);
                hub.poll_stream_worker();
            }
        }
    };

    for reversed in [false, true] {
        // Row 1: Library album -> stream -> end of stream
        let mut lib = DownloaderState::new();
        lib.player = Arc::new(TrackPlayer::new(48_000.0));
        lib.library.scan_directory(&dir.0);
        assert!(lib.load_path_into_player(&lib_a, true));
        let gen_a = lib.player.current_generation();
        assert!(wait_for_result(&lib.player, gen_a).result.is_ok());
        lib.poll_updates();
        assert_eq!(lib.active_album_context, Some((0, 0)));

        let mut hub = StreamingHubState::new_clean();
        hub.player = Some(Arc::clone(&lib.player));
        hub.queue.push(StreamQueueItem {
            title: "S1".into(),
            artist: "Hub".into(),
            audio_file_path: Some(stream1.clone()),
            media_info: Some(MediaProperties::default()),
            ..Default::default()
        });
        hub.queue.push(StreamQueueItem {
            title: "S2".into(),
            artist: "Hub".into(),
            audio_file_path: Some(stream2.clone()),
            media_info: Some(MediaProperties::default()),
            ..Default::default()
        });
        play_hub_and_wait(&mut hub, 0);
        let mut tail = [[1.0; 2]; 256];
        assert_eq!(lib.player.read_frames(&mut tail), 131);
        assert!(tail[131..].iter().all(|f| *f == [0.0; 2]));
        run_polls(&mut lib, &mut hub, reversed);
        assert_eq!(lib.active_album_context, Some((0, 0)));
        assert_eq!(hub.currently_playing_idx, Some(1));
        assert_eq!(
            hub.queue[0].status,
            crate::queue::StreamItemStatus::Completed
        );

        // Row 2: Stream -> library -> delayed stream end
        let old_stream_gen = lib.player.current_generation();
        assert!(lib.load_path_into_player(&lib_a, true));
        let lib_gen = lib.player.current_generation();
        assert!(wait_for_result(&lib.player, lib_gen).result.is_ok());
        lib.poll_updates();
        assert!(lib.player.is_playing());
        // Simulate delayed EOF from the superseded stream session.
        lib.player
            .set_raw_pending_completion_for_test(old_stream_gen);
        run_polls(&mut lib, &mut hub, reversed);
        assert!(lib.player.is_playing());
        assert_eq!(hub.currently_playing_idx, Some(1));

        // Row 3: Track finishes while another workspace has focus (simulated by tab change).
        play_hub_and_wait(&mut hub, 0);
        lib.active_tab = crate::ui::downloader::DownloaderTab::Eq;
        assert_eq!(lib.player.read_frames(&mut tail), 131);
        assert_eq!(
            lib.player.current_session().owner,
            PlaybackOwner::StreamingHub
        );
        run_polls(&mut lib, &mut hub, reversed);
        assert_eq!(hub.currently_playing_idx, Some(1));
        assert_eq!(lib.active_album_context, Some((0, 0)));

        // Row 4: Seek -> cancel -> replacement -> old end
        play_hub_and_wait(&mut hub, 0);
        let old_s1_gen = lib.player.current_generation();
        lib.player.seek_to_frame(64);
        let _ = lib.player.cancel_decode();
        let _ = lib
            .player
            .load_file_for_session(&lib_b, PlaybackOwner::Library, 0, 0)
            .unwrap();
        lib.player.seek_to_frame(500);
        lib.player.play();
        lib.player.set_raw_pending_completion_for_test(old_s1_gen);
        run_polls(&mut lib, &mut hub, reversed);
        assert!(lib.player.is_playing());
        assert_eq!(lib.player.position_frame().0, 500);
        assert_eq!(hub.currently_playing_idx, Some(0));

        // Row 5a: Repeat one
        hub.loop_mode = LoopMode::Single;
        play_hub_and_wait(&mut hub, 0);
        assert_eq!(lib.player.read_frames(&mut tail), 131);
        run_polls(&mut lib, &mut hub, reversed);
        assert_eq!(hub.currently_playing_idx, Some(0));
        assert!(hub.status_message.starts_with("Looping Track"));

        // Row 5b: Repeat all wraps final item -> index 0
        hub.loop_mode = LoopMode::All;
        play_hub_and_wait(&mut hub, 1);
        assert_eq!(lib.player.read_frames(&mut tail), 131);
        run_polls(&mut lib, &mut hub, reversed);
        assert_eq!(hub.currently_playing_idx, Some(0));

        // Row 5c: Final item with LoopMode::Off stops cleanly
        hub.loop_mode = LoopMode::Off;
        play_hub_and_wait(&mut hub, 1);
        assert_eq!(lib.player.read_frames(&mut tail), 131);
        run_polls(&mut lib, &mut hub, reversed);
        assert!(!lib.player.is_playing());
        assert!(hub.status_message.contains("Queue finished"));

        // Row 5d: Empty queue ignores stale/stray completion cleanly
        hub.queue.clear();
        hub.currently_playing_idx = None;
        hub.queue_generation = hub.queue_generation.wrapping_add(1);
        lib.player.set_finished(true);
        run_polls(&mut lib, &mut hub, reversed);
        assert!(hub.currently_playing_idx.is_none());

        // Row 6: Stop at the last frame or duplicate completion -> no restart or second advance
        hub.queue.push(StreamQueueItem {
            title: "S1".into(),
            artist: "Hub".into(),
            audio_file_path: Some(stream1.clone()),
            media_info: Some(MediaProperties::default()),
            ..Default::default()
        });
        hub.queue.push(StreamQueueItem {
            title: "S2".into(),
            artist: "Hub".into(),
            audio_file_path: Some(stream2.clone()),
            media_info: Some(MediaProperties::default()),
            ..Default::default()
        });
        hub.loop_mode = LoopMode::Single;
        play_hub_and_wait(&mut hub, 0);
        let gen_before_stop = lib.player.current_generation();
        lib.player.seek_to_frame(130);
        lib.player.stop();
        lib.player
            .set_raw_pending_completion_for_test(gen_before_stop);
        run_polls(&mut lib, &mut hub, reversed);
        assert!(!lib.player.is_playing());
        assert_eq!(hub.currently_playing_idx, Some(0));
        // Duplicate completion after single delivery must not advance twice.
        hub.loop_mode = LoopMode::Off;
        play_hub_and_wait(&mut hub, 0);
        let completed_s1_gen = lib.player.current_generation();
        assert_eq!(lib.player.read_frames(&mut tail), 131);
        run_polls(&mut lib, &mut hub, reversed);
        assert_eq!(hub.currently_playing_idx, Some(1));
        lib.player
            .set_raw_pending_completion_for_test(completed_s1_gen);
        run_polls(&mut lib, &mut hub, reversed);
        assert_eq!(hub.currently_playing_idx, Some(1));
        assert!(hub.player.is_some());
    }
}

fn read_vm_hwm_kb() -> Option<u64> {
    let status = std::fs::read_to_string("/proc/self/status").ok()?;
    for line in status.lines() {
        if let Some(rest) = line.strip_prefix("VmHWM:") {
            return rest.split_whitespace().next()?.parse::<u64>().ok();
        }
    }
    None
}

#[test]
fn b3_large_96khz_flac_truncated_corrupt_and_missing_decoder() {
    let dir = MediaDir::new("b3-media");
    let cache_dir = dir.0.join("cache");
    let user_dir = dir.0.join("user");
    std::fs::create_dir_all(&cache_dir).unwrap();
    std::fs::create_dir_all(&user_dir).unwrap();

    // 1. Generate a 5-second 96 kHz stereo FLAC when `ffmpeg` is available (required on Linux CI
    // via `ORCHESTRIA_REQUIRE_FFMPEG=1`), or fall back to a 5-second 96 kHz stereo WAV on hosts
    // without `ffmpeg` so cross-OS CI still exercises 480,000-frame (> STREAM_RING_CAPACITY) streaming.
    let require_ffmpeg = std::env::var("ORCHESTRIA_REQUIRE_FFMPEG")
        .map(|v| v == "1" || v.eq_ignore_ascii_case("true"))
        .unwrap_or(false);
    let has_ffmpeg = std::process::Command::new("ffmpeg")
        .arg("-version")
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        .map(|s| s.success())
        .unwrap_or(false);
    if require_ffmpeg {
        assert!(
            has_ffmpeg,
            "ORCHESTRIA_REQUIRE_FFMPEG=1 requires ffmpeg for 96 kHz FLAC fixture"
        );
    }

    let (hi_res_96k, trunc_ext, trunc_bytes) = if has_ffmpeg {
        let flac_96k = user_dir.join("hi_res_96k.flac");
        let status = std::process::Command::new("ffmpeg")
            .args([
                "-nostdin",
                "-v",
                "error",
                "-y",
                "-f",
                "lavfi",
                "-i",
                "sine=frequency=440:sample_rate=96000:duration=5",
                "-ac",
                "2",
                "-sample_fmt",
                "s32",
                flac_96k.to_str().unwrap(),
            ])
            .status()
            .expect("ffmpeg must be available for 96 kHz FLAC fixture");
        assert!(status.success(), "ffmpeg failed generating 96 kHz FLAC");
        (flac_96k, "flac", 512usize)
    } else {
        let wav_96k = user_dir.join("hi_res_96k.wav");
        let frames = 96_000usize * 5;
        let samples: Vec<i16> = (0..frames)
            .map(|i| {
                let phase = 2.0 * std::f32::consts::PI * 440.0 * (i as f32 / 96_000.0);
                (phase.sin() * 12_000.0) as i16
            })
            .collect();
        write_wav(&wav_96k, 96_000, &samples);
        (wav_96k, "wav", 24usize)
    };

    let mut hub = StreamingHubState::new_clean();
    hub.cache_dir_override = Some(cache_dir.clone());
    let player = Arc::new(TrackPlayer::new(96_000.0));
    hub.player = Some(Arc::clone(&player));
    hub.queue.push(StreamQueueItem {
        title: "96k Hi-Res".into(),
        artist: "Test".into(),
        audio_file_path: Some(hi_res_96k.clone()),
        ..Default::default()
    });
    hub.queue.push(StreamQueueItem {
        title: "Second".into(),
        artist: "Test".into(),
        audio_file_path: Some(hi_res_96k.clone()),
        ..Default::default()
    });

    let t0 = Instant::now();
    hub.play_track_at_index(0);
    let mut max_ui_tick_us = t0.elapsed().as_micros();
    let gen_flac = hub.active_playback_gen.expect("flac async gen");
    let res_flac = wait_for_result(&player, gen_flac);
    assert!(res_flac.result.is_ok(), "{:?}", res_flac.result);
    let t1 = Instant::now();
    hub.poll_stream_worker();
    max_ui_tick_us = max_ui_tick_us.max(t1.elapsed().as_micros());
    assert_eq!(hub.queue[0].status, StreamItemStatus::Playing);

    let max_buffered = player.streaming_buffered_frames();
    assert!(max_buffered <= STREAM_RING_CAPACITY);
    assert!(player.active_decode_workers() <= MAX_DECODE_WORKERS);
    let (_, total_secs) = player.progress();
    assert!(
        (total_secs - 5.0).abs() < 0.2,
        "expected ~5.0s duration, got {total_secs}"
    );

    // Verify DSP pipeline processes streaming frames cleanly without silence/NaN.
    let mut buf = [[0.0f32; 2]; 512];
    assert_eq!(player.read_frames(&mut buf), 512);
    let mut dsp = AudioPipeline::new(96_000.0);
    dsp.process(&mut buf);
    assert!(buf.iter().all(|f| f[0].is_finite() && f[1].is_finite()));

    // Verify async seek and restart parity on streaming mode.
    player.seek_to_secs(2.0);
    let seek_gen = player.current_generation();
    assert!(wait_for_result(&player, seek_gen).result.is_ok());
    let (pos_after_seek, _) = player.progress();
    assert!(
        (pos_after_seek - 2.0).abs() < 0.25,
        "expected ~2.0s after seek, got {pos_after_seek}"
    );

    player.restart();
    let restart_gen = player.current_generation();
    assert!(wait_for_result(&player, restart_gen).result.is_ok());
    let (pos_after_restart, _) = player.progress();
    assert!(pos_after_restart < 0.5, "got {pos_after_restart}");

    // Cancel and verify worker + buffer bounds return cleanly.
    let _ = player.cancel_decode();
    player.clear();
    let deadline = Instant::now() + Duration::from_secs(10);
    while player.active_decode_workers() > 0 && Instant::now() < deadline {
        std::thread::yield_now();
    }
    assert_eq!(player.active_decode_workers(), 0);
    assert_eq!(player.streaming_buffered_frames(), 0);

    // 2. Truncated file inside user directory (even with app prefix) must be preserved.
    let trunc_user = user_dir.join(format!("orchestria_stream_user_truncated.{trunc_ext}"));
    let raw_bytes = std::fs::read(&hi_res_96k).unwrap();
    std::fs::write(&trunc_user, &raw_bytes[..trunc_bytes.min(raw_bytes.len())]).unwrap();
    hub.queue.push(StreamQueueItem {
        title: "TruncUser".into(),
        artist: "Test".into(),
        audio_file_path: Some(trunc_user.clone()),
        ..Default::default()
    });
    let trunc_idx = hub.queue.len() - 1;
    hub.play_track_at_index(trunc_idx);
    let g_trunc = hub.active_playback_gen.unwrap();
    let r_trunc = wait_for_result(&player, g_trunc);
    assert_eq!(r_trunc.error_kind, Some(PlaybackErrorKind::DecoderFailed));
    hub.poll_stream_worker();
    assert!(
        matches!(hub.queue[trunc_idx].status, StreamItemStatus::Failed(ref m) if m.starts_with("Decoder error:")),
        "unexpected status: {:?}",
        hub.queue[trunc_idx].status
    );
    assert!(
        trunc_user.exists(),
        "user file must NEVER be deleted on decode failure"
    );

    // 3. Corrupt file strictly inside app cache directory is removed cleanly.
    let corrupt_cache = cache_dir.join("orchestria_stream_corrupt.flac");
    std::fs::write(&corrupt_cache, b"NOT_A_REAL_FLAC_HEADER_BYTES").unwrap();
    hub.queue.push(StreamQueueItem {
        title: "CorruptCache".into(),
        artist: "Test".into(),
        audio_file_path: Some(corrupt_cache.clone()),
        ..Default::default()
    });
    let cc_idx = hub.queue.len() - 1;
    hub.play_track_at_index(cc_idx);
    let g_cc = hub.active_playback_gen.unwrap();
    assert_eq!(
        wait_for_result(&player, g_cc).error_kind,
        Some(PlaybackErrorKind::DecoderFailed)
    );
    hub.poll_stream_worker();
    assert!(
        !corrupt_cache.exists(),
        "confirmed app-owned corrupt cache file must be removed"
    );
    assert!(hub.queue[cc_idx].audio_file_path.is_none());
    assert!(
        matches!(hub.queue[cc_idx].status, StreamItemStatus::Failed(ref m) if m.starts_with("Corrupt cache removed:")),
        "unexpected status: {:?}",
        hub.queue[cc_idx].status
    );

    // 4. Stale error referencing a fresh cache entry must NEVER delete the newer entry.
    let fresh_cache = cache_dir.join(format!("orchestria_stream_fresh.{trunc_ext}"));
    std::fs::copy(&hi_res_96k, &fresh_cache).unwrap();
    hub.queue.push(StreamQueueItem {
        title: "Fresh".into(),
        artist: "Test".into(),
        audio_file_path: Some(fresh_cache.clone()),
        ..Default::default()
    });
    let fresh_idx = hub.queue.len() - 1;
    hub.play_track_at_index(fresh_idx);
    let g_fresh = hub.active_playback_gen.unwrap();
    player.inject_stale_async_result_for_test(AsyncLoadResult {
        generation: g_fresh.saturating_sub(1),
        owner: PlaybackOwner::StreamingHub,
        owner_entry_id: hub.queue[fresh_idx].entry_id,
        owner_context_id: hub.queue_generation,
        path: fresh_cache.clone(),
        autoplay: true,
        error_kind: Some(PlaybackErrorKind::DecoderFailed),
        result: Err("stale corrupt error".into()),
    });
    hub.poll_stream_worker();
    assert!(
        fresh_cache.exists(),
        "stale error must NEVER delete a fresh cache file"
    );
    let _ = wait_for_result(&player, g_fresh);
    hub.poll_stream_worker();
    assert_eq!(hub.queue[fresh_idx].status, StreamItemStatus::Playing);

    // 5. Missing file is reported separately as MissingFile.
    let missing = cache_dir.join("orchestria_stream_missing.flac");
    hub.queue.push(StreamQueueItem {
        title: "Missing".into(),
        artist: "Test".into(),
        audio_file_path: Some(missing),
        ..Default::default()
    });
    let miss_idx = hub.queue.len() - 1;
    hub.play_track_at_index(miss_idx);
    let g_miss = hub.active_playback_gen.unwrap();
    assert_eq!(
        wait_for_result(&player, g_miss).error_kind,
        Some(PlaybackErrorKind::MissingFile)
    );
    hub.poll_stream_worker();
    assert!(
        matches!(hub.queue[miss_idx].status, StreamItemStatus::Failed(ref m) if m.starts_with("Missing file:")),
        "unexpected status: {:?}",
        hub.queue[miss_idx].status
    );

    // 6. Missing decoder (nonexistent ffmpeg binary) preserves cache file and reports MissingDecoder.
    let opus_cache = cache_dir.join("orchestria_stream_needs_ffmpeg.opus");
    std::fs::write(&opus_cache, b"OggS\x00\x02fake_opus_payload").unwrap();
    *player.ffmpeg_bin_override.lock().unwrap() =
        Some(std::ffi::OsString::from("orchestria-missing-ffmpeg-bin"));
    hub.queue.push(StreamQueueItem {
        title: "NeedsFfmpeg".into(),
        artist: "Test".into(),
        audio_file_path: Some(opus_cache.clone()),
        ..Default::default()
    });
    let md_idx = hub.queue.len() - 1;
    hub.play_track_at_index(md_idx);
    let g_md = hub.active_playback_gen.unwrap();
    assert_eq!(
        wait_for_result(&player, g_md).error_kind,
        Some(PlaybackErrorKind::MissingDecoder)
    );
    hub.poll_stream_worker();
    assert!(
        opus_cache.exists(),
        "MissingDecoder must NEVER delete a cached audio file"
    );
    assert!(
        matches!(hub.queue[md_idx].status, StreamItemStatus::Failed(ref m) if m.starts_with("Missing decoder:")),
        "unexpected status: {:?}",
        hub.queue[md_idx].status
    );
    *player.ffmpeg_bin_override.lock().unwrap() = None;

    let _ = player.cancel_decode();
    let deadline = Instant::now() + Duration::from_secs(10);
    while player.active_decode_workers() > 0 && Instant::now() < deadline {
        std::thread::yield_now();
    }
    assert_eq!(player.active_decode_workers(), 0);
    let peak_rss_kb = read_vm_hwm_kb().unwrap_or(0);
    println!(
        "B3 metrics: max_ui_tick_us={max_ui_tick_us} max_buffered_frames={max_buffered} \
         ring_cap={STREAM_RING_CAPACITY} max_workers={MAX_DECODE_WORKERS} \
         final_workers={} peak_rss_kb={peak_rss_kb}",
        player.active_decode_workers()
    );
}

#[test]
fn b3_hung_ffmpeg_reaped_off_ui_and_prefetch_policy() {
    let dir = MediaDir::new("b3-reap");
    let wav_a = dir.0.join("A.wav");
    let wav_b = dir.0.join("B.wav");
    let needs_ff = dir.0.join("needs_ff.opus");
    write_wav(&wav_a, 48_000, &[8192; 12_000]);
    write_wav(&wav_b, 48_000, &[-8192; 12_000]);
    std::fs::write(&needs_ff, b"OggS\x00\x02fake_opus_payload").unwrap();

    // 1. Prefetch only runs after accepted playback and never initiates playback.
    let mut hub = StreamingHubState::new_clean();
    let player = Arc::new(TrackPlayer::new(48_000.0));
    hub.player = Some(Arc::clone(&player));
    hub.queue.push(StreamQueueItem {
        title: "Track A".into(),
        artist: "Test".into(),
        audio_file_path: Some(wav_a),
        media_info: Some(MediaProperties::default()),
        ..Default::default()
    });
    hub.queue.push(StreamQueueItem {
        title: "Track B".into(),
        artist: "Test".into(),
        ..Default::default()
    });
    let b_id = hub.queue[1].entry_id;
    let (entered, ready) = mpsc::sync_channel(1);
    let (release, resume) = mpsc::channel();
    *player.async_gate.lock().unwrap() = Some(DecodeGate { entered, resume });
    hub.play_track_at_index(0);
    let _ = ready
        .recv_timeout(Duration::from_secs(10))
        .expect("async gate");
    assert_eq!(hub.queue[0].status, StreamItemStatus::Resolving);
    assert!(hub.queue[1].active_op_id.is_none());
    release.send(()).unwrap();
    let gen_a = hub.active_playback_gen.unwrap();
    assert!(wait_for_result(&player, gen_a).result.is_ok());
    hub.poll_stream_worker();
    assert_eq!(hub.queue[0].status, StreamItemStatus::Playing);

    // Deliver a prefetch result for Track B and confirm it never starts playback.
    let prefetch_op = hub.allocate_operation_id();
    hub.queue[1].active_op_id = Some(prefetch_op);
    hub.stream_tx
        .send(StreamWorkerEvent {
            operation_id: prefetch_op,
            queue_generation: hub.queue_generation,
            entry_id: b_id,
            kind: StreamOperationKind::Prefetch,
            outcome: Ok((
                wav_b.clone(),
                MediaProperties::default(),
                AudioQualityTier::Unknown,
                "WAV".into(),
            )),
        })
        .unwrap();
    hub.poll_stream_worker();
    assert_eq!(hub.currently_playing_idx, Some(0));
    assert_eq!(hub.queue[1].audio_file_path.as_ref(), Some(&wav_b));
    assert_eq!(hub.queue[1].status, StreamItemStatus::Queued);

    // 2. Hung ffmpeg child process is cancelled & reaped outside the UI loop without stalling.
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let fake_ff = dir.0.join("fake_ffmpeg.sh");
        std::fs::write(&fake_ff, "#!/bin/sh\nexec sleep 60\n").unwrap();
        let mut perms = std::fs::metadata(&fake_ff).unwrap().permissions();
        perms.set_mode(0o755);
        std::fs::set_permissions(&fake_ff, perms).unwrap();
        *player.ffmpeg_bin_override.lock().unwrap() = Some(fake_ff.into_os_string());

        let _ =
            player.start_streaming_session(needs_ff, 0.0, true, PlaybackOwner::StreamingHub, 0, 0);
        let spawn_deadline = Instant::now() + Duration::from_secs(5);
        while player.active_ffmpeg_children() == 0 && Instant::now() < spawn_deadline {
            std::thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(player.active_ffmpeg_children(), 1, "hung child registered");

        let cancel_t0 = Instant::now();
        let _ = player.cancel_decode();
        let cancel_ms = cancel_t0.elapsed().as_millis();
        assert!(
            cancel_ms < 2000,
            "cancel_decode must not block waiting on child: took {cancel_ms}ms"
        );

        let reap_deadline = Instant::now() + Duration::from_secs(5);
        while (player.active_ffmpeg_children() > 0 || player.active_decode_workers() > 0)
            && Instant::now() < reap_deadline
        {
            std::thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(player.active_ffmpeg_children(), 0);
        assert_eq!(player.active_decode_workers(), 0);
        *player.ffmpeg_bin_override.lock().unwrap() = None;
        println!("B3 hung ffmpeg cancel_ms={cancel_ms} reaped=true");
    }
}
