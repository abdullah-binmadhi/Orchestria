use super::worker::events::JobEvent;
use super::*;
use crate::harvest::nicotine::NicotineCandidate;
use crossterm::event::KeyCode;

fn queue_job(id: usize, phase: JobPhase) -> DownloadJob {
    DownloadJob {
        search: Default::default(),
        id,
        request: DownloadRequest::from_text("jane remover - push"),
        attempt: 0,
        resolved: None,
        selected_file: None,
        display_name: format!("jane remover - push {id}"),
        output_path: None,
        quality: Mp3Quality::FlacLossless,
        policy: AcquisitionPolicy::LosslessOnly,
        phase,
        progress: 0.0,
        speed: "Searching".into(),
        eta: "--:--".into(),
        spectral_verdict: None,
    }
}

#[test]
fn queue_results_stay_with_each_job_and_reopen_at_the_saved_release() {
    let mut state = DownloaderState::new();
    for id in 1..=3 {
        state.queue.push(queue_job(id, JobPhase::Searching(0)));
    }
    assert_eq!(state.queue.selected_id, Some(3));
    assert_eq!(state.queue.list_state.selected(), Some(2));
    state.handle_key(KeyCode::Up);
    for id in [3, 2] {
        let results = (0..40)
            .map(|i| make_test_candidate(&format!("peer{i}"), "Album", &format!("push {i}.flac")))
            .collect();
        state
            .tx
            .try_send(JobEvent::Progress(
                id,
                0,
                JobPhase::AwaitingSelection(results, vec![]),
                25.0,
                "Select Quality".into(),
                "--:--".into(),
                None,
            ))
            .unwrap();
    }
    state.poll_updates();
    assert!(!state.is_capturing_input());
    assert_eq!(state.queue.selected_id, Some(2));
    state.handle_key(KeyCode::Enter);
    assert_eq!(state.picker.pending_job_id, Some(2));
    state.handle_key(KeyCode::Char('s'));
    state.handle_key(KeyCode::Char('/'));
    for c in "push".chars() {
        state.handle_key(KeyCode::Char(c));
    }
    state.handle_key(KeyCode::End);
    state.handle_key(KeyCode::Esc);
    let selected = state.selected_lossless_info().unwrap();
    state.picker.deep_search_swarm_count = 8;
    let sort = state.picker.album_sort_mode;
    draw_picker(&mut state, 120, 30);
    let offset = state.picker.list_state.offset();
    assert!(offset > 0);
    let (tx, rx) = std::sync::mpsc::channel();
    state.picker.deep_search_running = true;
    state.picker.deep_search_rx = Some(rx);
    let cancel = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    state.picker.deep_search_cancel = Some(cancel.clone());
    state
        .tx
        .try_send(JobEvent::Progress(
            1,
            0,
            JobPhase::AwaitingSelection(
                vec![make_test_candidate("other", "Other", "song.flac")],
                vec![],
            ),
            25.0,
            "Select".into(),
            "--:--".into(),
            None,
        ))
        .unwrap();
    state.poll_updates();
    assert!(state.picker.deep_search_running);
    assert!(!state.seed_expansion.is_open);
    assert_eq!(state.selected_lossless_info().unwrap(), selected);
    assert_eq!(state.picker.filter_text, "push");
    tx.send(DeepSearchUpdate::MergedBatch {
        gen: state.picker.deep_search_gen,
        job_id: Some(2),
        candidates: vec![make_test_candidate("new", "Other", "bonus.flac")],
        peer_files: vec![],
    })
    .unwrap();
    state.poll_updates();
    state.handle_key(KeyCode::Esc);
    assert!(cancel.load(std::sync::atomic::Ordering::Relaxed));
    assert!(!state.is_capturing_input());
    state.handle_key(KeyCode::Down);
    state.handle_key(KeyCode::Enter);
    assert_eq!(state.picker.pending_job_id, Some(3));
    assert!(state.picker.filter_text.is_empty());
    state.handle_key(KeyCode::Tab);
    state.handle_key(KeyCode::Esc);
    state.handle_key(KeyCode::Up);
    state.handle_key(KeyCode::Enter);
    assert_eq!(state.picker.pending_job_id, Some(2));
    assert!(!state.picker.download_entire_album);
    assert_eq!(state.picker.filter_text, "push");
    assert_eq!(state.picker.candidates.len(), 41);
    assert_eq!(state.selected_lossless_info().unwrap(), selected);
    assert_eq!(state.picker.list_state.offset(), offset);
    assert_eq!(state.picker.album_sort_mode, sort);
    assert_eq!(state.picker.deep_search_swarm_count, 8);
    assert_eq!(state.queue.jobs[1].attempt, 0);
    state.close_picker();
    state.delete_job(1);
    assert_eq!(state.queue.selected_id, Some(2));
    assert_eq!(state.queue.list_state.selected(), Some(0));
    state.open_job(1);
    assert_eq!(state.queue.selected_id, Some(2));
    assert!(state.status_message.contains("no longer"));
    state.open_job(3);
    assert!(state.picker.download_entire_album);
}

#[test]
fn queue_reopens_query_draft_and_ignores_superseded_or_removed_jobs() {
    let mut state = DownloaderState::new();
    state.queue.push(queue_job(10, JobPhase::Queued));
    state.queue.push(queue_job(20, JobPhase::Queued));
    state.queue.jobs[1].attempt = 3;
    state.delete_job(10);
    for (id, attempt) in [(10, 0), (20, 2)] {
        state
            .tx
            .try_send(JobEvent::Progress(
                id,
                attempt,
                JobPhase::Failed("stale".into()),
                0.0,
                "Failed".into(),
                "--:--".into(),
                None,
            ))
            .unwrap();
    }
    state.poll_updates();
    assert_eq!(state.queue.jobs.len(), 1);
    assert_eq!(state.queue.jobs[0].phase, JobPhase::Queued);
    state
        .tx
        .try_send(JobEvent::Progress(
            20,
            3,
            JobPhase::AwaitingSelection(vec![], vec![]),
            25.0,
            "Select".into(),
            "--:--".into(),
            None,
        ))
        .unwrap();
    state.poll_updates();
    assert!(state.show_query_override_modal);
    state.query_override_input = "push live".into();
    state.handle_key(KeyCode::Esc);
    assert!(!state.is_capturing_input());
    state.handle_key(KeyCode::Enter);
    assert_eq!(state.query_override_input, "push live");
    assert_eq!(state.queue.selected().unwrap().attempt, 3);
}

#[test]
fn failed_transfer_can_reopen_saved_alternatives_without_retrying() {
    let mut state = DownloaderState::new();
    let mut job = queue_job(1, JobPhase::Failed("Peer offline".into()));
    job.search.saved = Some(JobPhase::AwaitingSelection(
        vec![make_test_candidate("alternate", "Album", "push.flac")],
        vec![],
    ));
    job.search.target_seeds = 1;
    state.queue.push(job);
    state.handle_key(KeyCode::Enter);
    assert_eq!(state.details_job_id, Some(1));
    state.handle_key(KeyCode::Char('u'));
    assert_eq!(state.picker.pending_job_id, Some(1));
    assert_eq!(state.picker.candidates[0].username, "alternate");
    assert_eq!(state.queue.selected().unwrap().attempt, 0);
}

#[test]
fn queue_rebuilds_hitboxes_after_wrapped_errors_scroll_and_resize() {
    let mut state = DownloaderState::new();
    state.queue.push(queue_job(
        1,
        JobPhase::Failed("error with a long message ".repeat(4)),
    ));
    for id in 2..=9 {
        state.queue.push(queue_job(id, JobPhase::Queued));
    }
    let render = |state: &mut DownloaderState, width, height| {
        let mut terminal =
            ratatui::Terminal::new(ratatui::backend::TestBackend::new(width, height)).unwrap();
        terminal
            .draw(|f| state.render(f, f.area(), &crate::ui::theme::ThemePalette::default()))
            .unwrap();
    };
    state.queue.select(1);
    render(&mut state, 96, 18);
    assert!(state.hitboxes.queue_row_rects[0].0.height > 1);
    state.scroll_queue(8);
    render(&mut state, 48, 14);
    let (action, id) = *state.hitboxes.queue_actions.last().unwrap();
    assert_eq!(id, 9);
    assert!(state.queue.list_state.offset() > 0);
    assert_eq!(state.queue_row_at(action.x, action.y), Some(id));
    assert_eq!(state.queue_row_at(action.x, action.y + 1), None);
    let row = state.hitboxes.queue_row_rects.last().unwrap().0;
    state.click_queue(row.x, row.y);
    state.delete_job(9);
    render(&mut state, 48, 14);
    let (row, id) = *state.hitboxes.queue_row_rects.last().unwrap();
    assert_eq!(id, 8);
    state.click_queue(row.x, row.y);
    assert!(state.details_job_id.is_none());
    state.click_queue(row.x, row.y);
    assert_eq!(state.details_job_id, Some(8));
    state.handle_key(KeyCode::Esc);
    state.queue.push(queue_job(10, JobPhase::Queued));
    render(&mut state, 48, 14);
    let action = state.hitboxes.queue_actions.last().unwrap().0;
    state.click_queue(action.x, action.y);
    assert_eq!(state.details_job_id, Some(10));
    state.handle_key(KeyCode::Esc);
    state.active_tab = DownloaderTab::Library;
    render(&mut state, 48, 14);
    assert!(state.hitboxes.queue_row_rects.is_empty());
    assert!(state.hitboxes.queue_actions.is_empty());
}

#[test]
fn test_downloader_tab_switching() {
    let mut state = DownloaderState::new();
    assert_eq!(state.active_tab, DownloaderTab::Queue);

    // Switch through all 5 tabs via F1..F5 and '5'
    state.handle_key(KeyCode::F(2));
    assert_eq!(state.active_tab, DownloaderTab::Library);

    state.handle_key(KeyCode::F(3));
    assert_eq!(state.active_tab, DownloaderTab::Eq);

    state.handle_key(KeyCode::F(4));
    assert_eq!(state.active_tab, DownloaderTab::Editor);

    state.handle_key(KeyCode::Char('5'));
    assert_eq!(state.active_tab, DownloaderTab::Visuals);

    // Switch back to Queue via F1
    state.handle_key(KeyCode::F(1));
    assert_eq!(state.active_tab, DownloaderTab::Queue);

    // Switch via Tab from EQ -> Editor -> Visuals -> Queue
    state.active_tab = DownloaderTab::Eq;
    state.handle_key(KeyCode::Tab);
    assert_eq!(state.active_tab, DownloaderTab::Editor);
    state.handle_key(KeyCode::Tab);
    assert_eq!(state.active_tab, DownloaderTab::Visuals);
    state.handle_key(KeyCode::Tab);
    assert_eq!(state.active_tab, DownloaderTab::Queue);
}

#[test]
fn test_eq_band_navigation_and_gain_clamping() {
    let mut state = DownloaderState::new();
    state.active_tab = DownloaderTab::Eq;
    state.eq.selected_band = 5; // 1kHz

    // Navigate left
    state.handle_key(KeyCode::Left);
    assert_eq!(state.eq.selected_band, 4);

    // Boost gain
    state.handle_key(KeyCode::Up);
    assert!((state.eq.band_gains[4] - 0.5).abs() < 1e-4);

    // Boost to max limit (+12.0 dB)
    for _ in 0..30 {
        state.handle_key(KeyCode::Up);
    }
    assert!((state.eq.band_gains[4] - 12.0).abs() < 1e-4);

    // Zero band
    state.handle_key(KeyCode::Char('0'));
    assert!((state.eq.band_gains[4] - 0.0).abs() < 1e-4);

    // Cut to min limit (-12.0 dB)
    for _ in 0..30 {
        state.handle_key(KeyCode::Down);
    }
    assert!((state.eq.band_gains[4] - (-12.0)).abs() < 1e-4);

    // Reset all flat
    state.handle_key(KeyCode::Char('r'));
    for gain in state.eq.band_gains {
        assert!((gain - 0.0).abs() < 1e-4);
    }
}

#[test]
fn test_eq_toggles() {
    let mut state = DownloaderState::new();
    state.active_tab = DownloaderTab::Eq;

    assert!(!state.eq.hpf_30hz);
    state.handle_key(KeyCode::Char('h'));
    assert!(state.eq.hpf_30hz);

    assert!(!state.eq.air_boost);
    state.handle_key(KeyCode::Char('a'));
    assert!(state.eq.air_boost);

    assert!(!state.eq.bypass);
    state.handle_key(KeyCode::Char('b'));
    assert!(state.eq.bypass);
}

#[tokio::test]
async fn test_trigger_enhancement_empty_and_keyed() {
    let mut state = DownloaderState::new();
    state.focused_field = 1; // Unfocus text box so hotkeys work
    state.handle_key(KeyCode::Char('e'));
    assert!(state.status_message.contains("No jobs in queue"));

    // With job in queue
    state.queue.push(DownloadJob {
        search: Default::default(),
        id: 1,
        request: DownloadRequest::from_text("https://example.com/audio"),
        attempt: 0,
        resolved: None,
        selected_file: None,
        display_name: "Test Track".to_string(),
        output_path: None,
        quality: Mp3Quality::Mp3_320k,
        policy: AcquisitionPolicy::StandardMp3,
        phase: JobPhase::Completed,
        progress: 100.0,
        speed: "Done".to_string(),
        eta: "00:00".to_string(),
        spectral_verdict: None,
    });

    state.handle_key(KeyCode::Char('e'));
    assert!(state.status_message.contains("Enhancing track #1"));
}

#[test]
fn test_number_keys_switch_tabs_directly() {
    let mut state = DownloaderState::new();
    // User starts at Queue with focused_field == 0
    assert_eq!(state.active_tab, DownloaderTab::Queue);
    assert!(!state.is_editing_url);

    // Pressing '2' switches to Library, '3' to EQ Lab, '4' to Editor, '5' to Player
    state.handle_key(KeyCode::Char('2'));
    assert_eq!(state.active_tab, DownloaderTab::Library);

    state.handle_key(KeyCode::Char('3'));
    assert_eq!(state.active_tab, DownloaderTab::Eq);

    state.handle_key(KeyCode::Char('4'));
    assert_eq!(state.active_tab, DownloaderTab::Editor);

    state.handle_key(KeyCode::Char('5'));
    assert_eq!(state.active_tab, DownloaderTab::Visuals);

    // Pressing '1' switches back to Queue!
    state.handle_key(KeyCode::Char('1'));
    assert_eq!(state.active_tab, DownloaderTab::Queue);
}

#[test]
fn test_url_edit_mode_and_escape() {
    let mut state = DownloaderState::new();
    assert!(!state.adv_search.is_open);

    // Press Enter on empty queue opens the unified Search & Download modal on field 0
    state.handle_key(KeyCode::Enter);
    assert!(state.adv_search.is_open);
    assert_eq!(state.adv_search.focused_field, 0);

    // While inside modal, numbers type into Link / Quick Search instead of switching tabs
    state.handle_key(KeyCode::Char('2'));
    assert_eq!(state.input_text, "2");
    assert_eq!(state.active_tab, DownloaderTab::Queue);

    // Press Esc to close Search & Download modal
    state.handle_key(KeyCode::Esc);
    assert!(!state.adv_search.is_open);

    // Now pressing '3' switches to EQ Lab tab
    state.handle_key(KeyCode::Char('3'));
    assert_eq!(state.active_tab, DownloaderTab::Eq);
}

#[test]
fn test_paste_url_with_m_and_other_characters() {
    let mut state = DownloaderState::new();
    state.paste("https://music.youtube.com/watch?v=dQw4w9WgXcQ");
    assert!(state.adv_search.is_open);
    assert!(state.is_capturing_input());
    assert_eq!(state.adv_search.focused_field, 0);
    assert_eq!(
        state.input_text,
        "https://music.youtube.com/watch?v=dQw4w9WgXcQ"
    );
    assert_eq!(state.active_tab, DownloaderTab::Queue);
}

#[tokio::test]
async fn test_tab_navigation_out_of_url_editing() {
    let mut state = DownloaderState::new();
    state.paste("https://youtube.com/watch?v=example");
    assert!(state.adv_search.is_open);
    assert_eq!(state.adv_search.focused_field, 0);

    // Tab through Artist (1) -> Song (2) -> Album (3) -> Source Mode (4) -> Format & Lyrics (5)
    for expected in 1..=5 {
        state.handle_key(KeyCode::Tab);
        assert_eq!(state.adv_search.focused_field, expected);
    }

    // Right arrow changes Quality forward, Left arrow backward
    state.handle_key(KeyCode::Right);
    assert_eq!(state.selected_quality, Mp3Quality::Mp3_V0);
    state.handle_key(KeyCode::Left);
    assert_eq!(state.selected_quality, Mp3Quality::Mp3_320k);
    state.handle_key(KeyCode::Left);
    assert_eq!(state.selected_quality, Mp3Quality::Opus160k);

    // BackTab returns to Source Mode (Field 4)
    state.handle_key(KeyCode::BackTab);
    assert_eq!(state.adv_search.focused_field, 4);
    assert_eq!(
        state.adv_search.target_engine,
        AcquisitionPolicy::StandardMp3
    );

    // Right arrow cycles Policy: StandardMp3 -> LosslessOnly -> Fallback -> StandardMp3
    state.handle_key(KeyCode::Right);
    assert_eq!(
        state.adv_search.target_engine,
        AcquisitionPolicy::LosslessOnly
    );
    state.handle_key(KeyCode::Right);
    assert_eq!(state.adv_search.target_engine, AcquisitionPolicy::Fallback);
    state.handle_key(KeyCode::Right);
    assert_eq!(
        state.adv_search.target_engine,
        AcquisitionPolicy::StandardMp3
    );

    // Pressing Enter submits the job with the chosen Format & Source Mode!
    state.handle_key(KeyCode::Enter);
    assert!(!state.adv_search.is_open);
    assert_eq!(state.queue.jobs.len(), 1);
    let queued = &state.queue.jobs[0];
    assert_eq!(queued.quality, Mp3Quality::Opus160k);
    assert_eq!(queued.policy, AcquisitionPolicy::StandardMp3);
}

#[test]
fn test_backtab_navigation_from_editing() {
    let mut state = DownloaderState::new();
    state.paste("https://soundcloud.com/test/track");
    assert!(state.adv_search.is_open);
    assert_eq!(state.adv_search.focused_field, 0);

    // BackTab wraps around to Format & Lyrics (Field 5)
    state.handle_key(KeyCode::BackTab);
    assert_eq!(state.adv_search.focused_field, 5);
}

#[test]
fn test_lyrics_toggle_and_navigation() {
    let mut state = DownloaderState::new();
    assert!(state.download_lyrics);

    // Inside Search & Download modal on Field 5, Space toggles lyrics
    state.open_search_modal();
    state.adv_search.focused_field = 5;
    state.handle_key(KeyCode::Char(' '));
    assert!(!state.download_lyrics);

    // Close modal and toggle with 'l' hotkey on queue screen
    state.handle_key(KeyCode::Esc);
    state.handle_key(KeyCode::Char('l'));
    assert!(state.download_lyrics);
}

#[test]
fn test_bidirectional_cycling() {
    let q = Mp3Quality::Mp3_320k;
    assert_eq!(q.next(), Mp3Quality::Mp3_V0);
    assert_eq!(q.prev(), Mp3Quality::Opus160k);
    assert_eq!(Mp3Quality::FlacLossless.prev(), Mp3Quality::Aac_256k);

    let p = AcquisitionPolicy::StandardMp3;
    assert_eq!(p.next(), AcquisitionPolicy::LosslessOnly);
    assert_eq!(p.prev(), AcquisitionPolicy::Fallback);
    assert_eq!(
        AcquisitionPolicy::LosslessOnly.next(),
        AcquisitionPolicy::Fallback
    );
    assert_eq!(
        AcquisitionPolicy::Fallback.next(),
        AcquisitionPolicy::StandardMp3
    );
    assert_eq!(
        AcquisitionPolicy::Fallback.prev(),
        AcquisitionPolicy::LosslessOnly
    );
}

#[test]
fn test_nicotine_policy_renamed_label() {
    assert_eq!(AcquisitionPolicy::LosslessOnly.label(), "Lossless Only");
    assert_eq!(AcquisitionPolicy::Fallback.label(), "Fallback");
    assert_eq!(AcquisitionPolicy::StandardMp3.label(), "Standard MP3");
    assert!(AcquisitionPolicy::LosslessOnly
        .description()
        .contains("FLAC"));
    assert!(AcquisitionPolicy::Fallback
        .description()
        .contains("lossless"));
    assert!(AcquisitionPolicy::StandardMp3.description().contains("MP3"));
}

#[test]
fn test_lossless_selector_modal_navigation_and_toggle() {
    let mut state = DownloaderState::new();
    state.picker.candidates = vec![
        NicotineCandidate {
            username: "audiophile_peer1".to_string(),
            filename: "Music/Artist/Album 1995/01. Track.flac".to_string(),
            size_bytes: 40_000_000,
            bitrate_kbps: Some(1411),
            sample_rate: Some(44100),
            bit_depth: Some(16),
            speed_kbps: None,
            in_queue: 0,
            score: 95.0,
            probed_verdict: None,
        },
        NicotineCandidate {
            username: "hi_res_vault".to_string(),
            filename: "D:\\Shares\\Lossless\\Artist\\Album 1995 Hi-Res\\01. Track.flac".to_string(),
            size_bytes: 85_000_000,
            bitrate_kbps: Some(3200),
            sample_rate: Some(96000),
            bit_depth: Some(24),
            speed_kbps: None,
            in_queue: 0,
            score: 99.0,
            probed_verdict: None,
        },
    ];
    state.picker.is_open = true;
    state.picker.selected_idx = 0;
    state.picker.download_entire_album = false;

    // Down arrow advances to hi-res version
    state.handle_key(KeyCode::Down);
    assert_eq!(state.picker.selected_idx, 1);

    // Clamps at last item
    state.handle_key(KeyCode::Down);
    assert_eq!(state.picker.selected_idx, 1);

    // Up arrow moves back
    state.handle_key(KeyCode::Up);
    assert_eq!(state.picker.selected_idx, 0);

    // Tab toggles download scope to Entire Album
    state.handle_key(KeyCode::Tab);
    assert!(state.picker.download_entire_album);

    // Space toggles download scope back to Single Track
    state.handle_key(KeyCode::Char(' '));
    assert!(!state.picker.download_entire_album);

    // Esc cancels and closes modal
    state.handle_key(KeyCode::Esc);
    assert!(!state.picker.is_open);
}

#[test]
fn test_lossless_candidate_helpers() {
    let flac16 = NicotineCandidate {
        username: "peer1".to_string(),
        filename: "Music/Band/Album/01. Track.flac".to_string(),
        size_bytes: 35 * 1024 * 1024,
        bitrate_kbps: Some(1411),
        sample_rate: Some(44100),
        bit_depth: Some(16),
        speed_kbps: None,
        in_queue: 0,
        score: 90.0,
        probed_verdict: None,
    };
    assert_eq!(flac16.formatted_resolution(), "16-bit / 44.1 kHz");
    assert_eq!(flac16.directory_name(), "Album");

    let flac24 = NicotineCandidate {
        username: "peer2".to_string(),
        filename: "D:\\Lossless\\Master\\Track.flac".to_string(),
        size_bytes: 80 * 1024 * 1024,
        bitrate_kbps: Some(3000),
        sample_rate: Some(96000),
        bit_depth: Some(24),
        speed_kbps: None,
        in_queue: 0,
        score: 98.0,
        probed_verdict: None,
    };
    assert_eq!(flac24.formatted_resolution(), "24-bit / 96.0 kHz");
    assert_eq!(flac24.directory_name(), "Master");
}

#[test]
fn test_job_phase_labels() {
    assert_eq!(JobPhase::Queued.label(), "[QUEUING]");
    assert_eq!(JobPhase::Downloading.label(), "[DOWNLOADING]");
    assert_eq!(
        JobPhase::AwaitingQueryOverride("test".into()).label(),
        "[OVERRIDE QUERY]"
    );
    assert_eq!(JobPhase::Auditing.label(), "[AUDITING]");
    assert_eq!(JobPhase::Completed.label(), "[COMPLETE]");
    assert_eq!(JobPhase::Failed("Error".into()).label(), "[FAILED: Error]");
}

#[test]
fn test_query_override_modal_key_handling() {
    let mut state = DownloaderState::new();
    state.show_query_override_modal = true;
    state.query_override_input = "hang".to_string();
    state.query_override_job_id = Some(1);

    // Typing character 'a' and 'r'
    state.handle_key(KeyCode::Char('a'));
    state.handle_key(KeyCode::Char('r'));
    assert_eq!(state.query_override_input, "hangar");

    // Backspace removes last character
    state.handle_key(KeyCode::Backspace);
    assert_eq!(state.query_override_input, "hanga");

    // Esc cancels and closes modal
    state.handle_key(KeyCode::Esc);
    assert!(!state.show_query_override_modal);
}

fn make_test_candidate(peer: &str, dir: &str, file: &str) -> NicotineCandidate {
    NicotineCandidate {
        username: peer.to_string(),
        filename: format!("{}/{}", dir, file),
        size_bytes: 30 * 1024 * 1024,
        bitrate_kbps: Some(1411),
        sample_rate: Some(44100),
        bit_depth: Some(16),
        speed_kbps: Some(500.0),
        in_queue: 0,
        score: 95.0,
        probed_verdict: None,
    }
}

#[test]
fn test_lossless_selector_modal_scrolling() {
    let mut state = DownloaderState::new();
    state.picker.is_open = true;
    for i in 0..40 {
        state.picker.candidates.push(make_test_candidate(
            &format!("peer_{}", i),
            "Album",
            &format!("Track_{}.flac", i),
        ));
    }

    assert_eq!(state.picker.selected_idx, 0);

    // Down arrow advances by 1
    state.handle_key(KeyCode::Down);
    assert_eq!(state.picker.selected_idx, 1);
    assert_eq!(state.picker.list_state.selected(), Some(1));

    // PageDown jumps by 15
    state.handle_key(KeyCode::PageDown);
    assert_eq!(state.picker.selected_idx, 16);
    assert_eq!(state.picker.list_state.selected(), Some(16));

    // PageDown again jumps to 31
    state.handle_key(KeyCode::PageDown);
    assert_eq!(state.picker.selected_idx, 31);

    // PageDown again clamps to 39 (last item)
    state.handle_key(KeyCode::PageDown);
    assert_eq!(state.picker.selected_idx, 39);

    // PageUp jumps up by 15
    state.handle_key(KeyCode::PageUp);
    assert_eq!(state.picker.selected_idx, 24);

    // Home jumps to top
    state.handle_key(KeyCode::Home);
    assert_eq!(state.picker.selected_idx, 0);

    // End jumps to bottom
    state.handle_key(KeyCode::End);
    assert_eq!(state.picker.selected_idx, 39);
    assert_eq!(state.picker.list_state.selected(), Some(39));
}

#[test]
fn test_lossless_selector_modal_filtering() {
    let mut state = DownloaderState::new();
    state.picker.is_open = true;
    state.picker.candidates = vec![
        make_test_candidate(
            "megafan",
            "Megadeth - Rust in Peace (1990)",
            "02 - Hangar 18.flac",
        ),
        make_test_candidate("soundtrack", "Ryuichi Sakamoto - 1996", "08 - Hangar.flac"),
        make_test_candidate("indie", "SYML - Clean Eyes", "01 - Clean Eyes.flac"),
        make_test_candidate(
            "metal_head",
            "Megadeth - Rust in Peace (1990)",
            "01 - Holy Wars.flac",
        ),
    ];

    // Initially all 4 match
    assert_eq!(state.filtered_lossless_indices().len(), 4);

    // Activate filter mode with '/'
    state.handle_key(KeyCode::Char('/'));
    assert!(state.picker.is_filtering);

    // Type "megadeth"
    for c in "megadeth".chars() {
        state.handle_key(KeyCode::Char(c));
    }
    assert_eq!(state.picker.filter_text, "megadeth");
    let matches = state.filtered_lossless_indices();
    assert_eq!(matches.len(), 2);
    assert_eq!(matches, vec![0, 3]);

    // Add " 18" -> multi-token matches only Hangar 18
    for c in " 18".chars() {
        state.handle_key(KeyCode::Char(c));
    }
    let matches = state.filtered_lossless_indices();
    assert_eq!(matches.len(), 1);
    assert_eq!(matches[0], 0);

    // Backspace 3 times removes " 18"
    state.handle_key(KeyCode::Backspace);
    state.handle_key(KeyCode::Backspace);
    state.handle_key(KeyCode::Backspace);
    assert_eq!(state.filtered_lossless_indices().len(), 2);

    state.handle_key(KeyCode::Esc);
    assert_eq!(state.picker.filter_text, "megadeth");
    state.handle_key(KeyCode::Char('c'));
    assert!(state.picker.filter_text.is_empty());
    assert_eq!(state.filtered_lossless_indices().len(), 4);
    assert!(!state.picker.is_filtering);
}

#[test]
fn test_lossless_selector_manual_entry_navigation() {
    let mut state = DownloaderState::new();
    state.picker.is_open = true;
    state.picker.candidates = vec![
        make_test_candidate("peer1", "Megadeth - Rust in Peace", "02 - Hangar 18.flac"),
        make_test_candidate("peer2", "SYML - Clean Eyes", "01 - Clean Eyes.flac"),
    ];

    // Press 'e' to open manual entry modal
    state.handle_key(KeyCode::Char('e'));
    assert!(state.picker.show_manual_entry_modal);
    assert_eq!(state.picker.manual_entry_focused_field, 0);

    // Type "Megadeth" into field 0 (Artist)
    for c in "Megadeth".chars() {
        state.handle_key(KeyCode::Char(c));
    }
    assert_eq!(state.picker.manual_entry_artist, "Megadeth");

    // Tab moves to field 1 (Album)
    state.handle_key(KeyCode::Tab);
    assert_eq!(state.picker.manual_entry_focused_field, 1);
    for c in "Rust in Peace".chars() {
        state.handle_key(KeyCode::Char(c));
    }
    assert_eq!(state.picker.manual_entry_album, "Rust in Peace");

    // Tab moves to field 2 (Track)
    state.handle_key(KeyCode::Tab);
    assert_eq!(state.picker.manual_entry_focused_field, 2);
    for c in "Hangar 18".chars() {
        state.handle_key(KeyCode::Char(c));
    }
    assert_eq!(state.picker.manual_entry_track, "Hangar 18");

    // F1 applies the entered fields as an in-memory filter
    state.handle_key(KeyCode::F(1));
    assert!(!state.picker.show_manual_entry_modal);
    assert_eq!(state.picker.filter_text, "Megadeth Rust in Peace Hangar 18");
    assert_eq!(state.filtered_lossless_indices().len(), 1);
    assert_eq!(state.filtered_lossless_indices()[0], 0);
}

#[test]
fn test_album_release_clustering_and_target_identification() {
    let mut state = DownloaderState::new();
    state.picker.target_title = "Hangar 18".to_string();

    state.picker.candidates = vec![
        make_test_candidate(
            "metal_head",
            "Megadeth - Rust in Peace",
            "02 - Hangar 18.flac",
        ),
        make_test_candidate("single_peer", "Singles", "Hangar 18 (Single).flac"),
    ];

    state.picker.all_peer_files = vec![
        crate::harvest::slskd::SlskdFileResult {
            username: "metal_head".to_string(),
            filename: "Music/Megadeth - Rust in Peace/01 - Holy Wars.flac".to_string(),
            size: 45 * 1024 * 1024,
            bitrate: Some(1411),
            sample_rate: Some(44100),
            bit_depth: Some(16),
            upload_speed: Some(500 * 1024),
            queue_length: 0,
            probed_verdict: None,
        },
        crate::harvest::slskd::SlskdFileResult {
            username: "metal_head".to_string(),
            filename: "Music/Megadeth - Rust in Peace/02 - Hangar 18.flac".to_string(),
            size: 50 * 1024 * 1024,
            bitrate: Some(1411),
            sample_rate: Some(44100),
            bit_depth: Some(16),
            upload_speed: Some(500 * 1024),
            queue_length: 0,
            probed_verdict: None,
        },
        crate::harvest::slskd::SlskdFileResult {
            username: "metal_head".to_string(),
            filename: "Music/Megadeth - Rust in Peace/cover.jpg".to_string(),
            size: 1024 * 1024,
            bitrate: None,
            sample_rate: None,
            bit_depth: None,
            upload_speed: None,
            queue_length: 0,
            probed_verdict: None,
        },
        crate::harvest::slskd::SlskdFileResult {
            username: "single_peer".to_string(),
            filename: "Singles/Hangar 18 (Single).flac".to_string(),
            size: 48 * 1024 * 1024,
            bitrate: Some(1411),
            sample_rate: Some(44100),
            bit_depth: Some(16),
            upload_speed: None,
            queue_length: 0,
            probed_verdict: None,
        },
    ];

    let clusters = state.album_release_clusters();
    assert_eq!(clusters.len(), 2);

    // metal_head cluster is sorted first because it has 2 tracks
    let album_cluster = &clusters[0];
    assert_eq!(album_cluster.username, "metal_head");
    assert_eq!(album_cluster.directory, "Megadeth - Rust in Peace");
    assert_eq!(album_cluster.tracks.len(), 2);
    assert_eq!(album_cluster.companion_images.len(), 1);
    assert_eq!(
        album_cluster.companion_images[0].filename,
        "Music/Megadeth - Rust in Peace/cover.jpg"
    );
    assert_eq!(album_cluster.total_size_bytes, (45 + 50 + 1) * 1024 * 1024);

    // Target track index matches "02 - Hangar 18.flac"
    assert_eq!(album_cluster.target_track_idx, Some(1));
    assert!(album_cluster.tracks[1].filename.contains("Hangar 18"));

    // Single peer cluster
    let single_cluster = &clusters[1];
    assert_eq!(single_cluster.username, "single_peer");
    assert_eq!(single_cluster.tracks.len(), 1);
    assert_eq!(single_cluster.target_track_idx, Some(0));
}

#[test]
fn test_album_mode_toggle_and_navigation() {
    let mut state = DownloaderState::new();
    state.picker.is_open = true;
    state.picker.target_title = "Hangar 18".to_string();

    state.picker.candidates = vec![
        make_test_candidate(
            "metal_head",
            "Megadeth - Rust in Peace",
            "02 - Hangar 18.flac",
        ),
        make_test_candidate("single_peer", "Singles", "Hangar 18.flac"),
    ];

    state.picker.all_peer_files = vec![
        crate::harvest::slskd::SlskdFileResult {
            username: "metal_head".to_string(),
            filename: "Music/Megadeth - Rust in Peace/01 - Holy Wars.flac".to_string(),
            size: 45 * 1024 * 1024,
            bitrate: Some(1411),
            sample_rate: Some(44100),
            bit_depth: Some(16),
            upload_speed: None,
            queue_length: 0,
            probed_verdict: None,
        },
        crate::harvest::slskd::SlskdFileResult {
            username: "metal_head".to_string(),
            filename: "Music/Megadeth - Rust in Peace/02 - Hangar 18.flac".to_string(),
            size: 50 * 1024 * 1024,
            bitrate: Some(1411),
            sample_rate: Some(44100),
            bit_depth: Some(16),
            upload_speed: None,
            queue_length: 0,
            probed_verdict: None,
        },
        crate::harvest::slskd::SlskdFileResult {
            username: "single_peer".to_string(),
            filename: "Singles/Hangar 18.flac".to_string(),
            size: 48 * 1024 * 1024,
            bitrate: Some(1411),
            sample_rate: Some(44100),
            bit_depth: Some(16),
            upload_speed: None,
            queue_length: 0,
            probed_verdict: None,
        },
    ];

    // Initially in Single Track mode
    assert!(!state.picker.download_entire_album);
    assert_eq!(state.filtered_lossless_indices().len(), 2);

    // Tab toggles to Entire Album mode
    state.handle_key(KeyCode::Tab);
    assert!(state.picker.download_entire_album);
    assert_eq!(state.picker.selected_idx, 0);
    assert_eq!(state.filtered_lossless_indices().len(), 2);

    // Down navigates to next cluster
    state.handle_key(KeyCode::Down);
    assert_eq!(state.picker.selected_idx, 1);

    // Up navigates back
    state.handle_key(KeyCode::Up);
    assert_eq!(state.picker.selected_idx, 0);

    // Tab toggles back to Single Track mode
    state.handle_key(KeyCode::Tab);
    assert!(!state.picker.download_entire_album);
    assert_eq!(state.picker.selected_idx, 0);
}

#[test]
fn test_safe_truncate_unicode_and_em_dash() {
    // String shorter than max length is unmodified
    assert_eq!(safe_truncate("hello", 10), "hello");

    // String exactly at max length is unmodified
    assert_eq!(safe_truncate("hello world!", 12), "hello world!");

    // ASCII truncation
    assert_eq!(
        safe_truncate("this is a very long string", 10),
        "this is..."
    );

    // String with 3-byte UTF-8 em-dash: "Ken Carson — xperiment (2026)"
    // Previously panicked at byte index 13: "13 is not a char boundary; it is inside '-'"
    let title_with_dash = "Ken Carson — xperiment (2026)";
    let truncated = safe_truncate(title_with_dash, 16);
    assert_eq!(truncated, "Ken Carson — ...");
    assert!(truncated.ends_with("..."));

    // Multibyte CJK characters
    let japanese = "坂本龍一 - 1996 リマスター";
    let truncated_jp = safe_truncate(japanese, 8);
    assert_eq!(truncated_jp, "坂本龍一 ...");

    // Extreme short max_chars
    assert_eq!(safe_truncate("test", 2), "...");
}

#[test]
fn test_controls_labels_fit_horizontal_constraints() {
    // Quality select allocated Constraint::Length(30)
    let qualities = [
        Mp3Quality::Mp3_320k,
        Mp3Quality::Mp3_V0,
        Mp3Quality::Mp3_256k,
        Mp3Quality::Mp3_128k,
        Mp3Quality::Aac_256k,
        Mp3Quality::FlacLossless,
        Mp3Quality::Wav24,
        Mp3Quality::Opus160k,
    ];
    for q in &qualities {
        let text = format!(" Quality: < {} > ", q.label());
        assert!(
            text.chars().count() <= 30,
            "Quality text '{}' (len {}) exceeds constraint 30",
            text,
            text.chars().count()
        );
        let focused = format!("[► Quality: {} ◄]", q.label());
        assert!(
            focused.chars().count() <= 30,
            "Focused quality text '{}' (len {}) exceeds constraint 30",
            focused,
            focused.chars().count()
        );
    }

    // Policy select allocated Constraint::Length(33)
    let policies = [
        AcquisitionPolicy::LosslessOnly,
        AcquisitionPolicy::Fallback,
        AcquisitionPolicy::StandardMp3,
    ];
    for p in &policies {
        let text = format!(" Policy: < {} > ", p.label());
        assert!(
            text.chars().count() <= 33,
            "Policy text '{}' (len {}) exceeds constraint 33",
            text,
            text.chars().count()
        );
        let focused = format!("[► Policy: {} ◄]", p.label());
        assert!(
            focused.chars().count() <= 33,
            "Focused policy text '{}' (len {}) exceeds constraint 33",
            focused,
            focused.chars().count()
        );
    }
}

#[test]
fn test_album_release_clusters_deterministic_zero_shuffling() {
    let mut state = DownloaderState::new();
    state.picker.target_title = "None".to_string();

    // 10 peers with identical track count (2 tracks), equal queue (0), and no target track
    for i in 0..10 {
        state
            .picker
            .all_peer_files
            .push(crate::harvest::slskd::SlskdFileResult {
                username: format!("peer_{:02}", i),
                filename: format!("Album_{:02}/01.flac", i),
                size: 20 * 1024 * 1024,
                bitrate: Some(1411),
                sample_rate: Some(44100),
                bit_depth: Some(16),
                upload_speed: None,
                queue_length: 0,
                probed_verdict: None,
            });
        state
            .picker
            .all_peer_files
            .push(crate::harvest::slskd::SlskdFileResult {
                username: format!("peer_{:02}", i),
                filename: format!("Album_{:02}/02.flac", i),
                size: 20 * 1024 * 1024,
                bitrate: Some(1411),
                sample_rate: Some(44100),
                bit_depth: Some(16),
                upload_speed: None,
                queue_length: 0,
                probed_verdict: None,
            });
    }

    // Run 50 iterations to simulate 50 render frames
    let initial_order: Vec<String> = state
        .album_release_clusters()
        .into_iter()
        .map(|c| format!("{}|{}", c.directory, c.username))
        .collect();

    assert_eq!(initial_order.len(), 10);

    for _ in 0..50 {
        let next_order: Vec<String> = state
            .album_release_clusters()
            .into_iter()
            .map(|c| format!("{}|{}", c.directory, c.username))
            .collect();
        assert_eq!(
            initial_order, next_order,
            "Cluster order shuffled between render iterations!"
        );
    }
}

#[test]
fn test_album_release_clusters_filters_single_track_junk() {
    let mut state = DownloaderState::new();
    state.picker.target_title = "Target Song".to_string();

    // 1. Real album with 3 tracks
    for t in 1..=3 {
        state
            .picker
            .all_peer_files
            .push(crate::harvest::slskd::SlskdFileResult {
                username: "album_master".to_string(),
                filename: format!("Great Album/0{}.flac", t),
                size: 30 * 1024 * 1024,
                bitrate: Some(1411),
                sample_rate: Some(44100),
                bit_depth: Some(16),
                upload_speed: None,
                queue_length: 0,
                probed_verdict: None,
            });
    }

    // 2. Single-track that matches target song
    state
        .picker
        .all_peer_files
        .push(crate::harvest::slskd::SlskdFileResult {
            username: "single_ripper".to_string(),
            filename: "Loose/Target Song (Single).flac".to_string(),
            size: 25 * 1024 * 1024,
            bitrate: Some(1411),
            sample_rate: Some(44100),
            bit_depth: Some(16),
            upload_speed: None,
            queue_length: 0,
            probed_verdict: None,
        });

    // 3. Five random 1-track junk files from unrelated peers
    for i in 1..=5 {
        state
            .picker
            .all_peer_files
            .push(crate::harvest::slskd::SlskdFileResult {
                username: format!("random_peer_{}", i),
                filename: format!("UnrelatedFolder_{}/random_track_{}.flac", i, i),
                size: 15 * 1024 * 1024,
                bitrate: Some(1411),
                sample_rate: Some(44100),
                bit_depth: Some(16),
                upload_speed: None,
                queue_length: 0,
                probed_verdict: None,
            });
    }

    let clusters = state.album_release_clusters();
    // Only the real album and the matching target single track are retained (2 clusters); 5 junk folders are filtered out
    assert_eq!(clusters.len(), 2);
    let dir_names: Vec<&str> = clusters.iter().map(|c| c.directory.as_str()).collect();
    assert!(dir_names.contains(&"Great Album"));
    assert!(dir_names.contains(&"Loose"));
}

#[test]
fn test_seed_expansion_underflow_triggers_modal() {
    let mut state = DownloaderState::new();
    assert_eq!(state.seed_expansion.target_seeds, 20);
    state.queue.push(queue_job(1, JobPhase::Queued));

    // Create 5 fake lossless candidates (fewer than target 20)
    let mut candidates = Vec::new();
    for i in 0..5 {
        candidates.push(NicotineCandidate {
            username: format!("peer_{}", i),
            filename: format!("Track_{}.flac", i),
            size_bytes: 20 * 1024 * 1024,
            bitrate_kbps: Some(1411),
            sample_rate: Some(44100),
            bit_depth: Some(16),
            speed_kbps: Some(500.0),
            in_queue: 0,
            score: 50.0,
            probed_verdict: None,
        });
    }

    // Simulate receiving AwaitingSelection with 5 candidates
    state
        .tx
        .try_send(JobEvent::Progress(
            1,
            0,
            JobPhase::AwaitingSelection(candidates.clone(), Vec::new()),
            25.0,
            "Select Quality".into(),
            "--:--".into(),
            None,
        ))
        .unwrap();

    state.poll_updates();

    // Underflow: modal should activate, lossless selector should remain false
    assert!(state.seed_expansion.is_open);
    assert!(!state.picker.is_open);
    assert_eq!(state.seed_expansion.found_count, 5);
    assert!(
        matches!(&state.queue.jobs[0].phase, JobPhase::AwaitingSelection(c, _) if c.len() == 5)
    );
}

#[test]
fn test_seed_expansion_surplus_opens_selector_directly() {
    let mut state = DownloaderState::new();
    assert_eq!(state.seed_expansion.target_seeds, 20);
    state.queue.push(queue_job(1, JobPhase::Queued));

    // Create 20 fake lossless candidates (reaches target 20)
    let mut candidates = Vec::new();
    for i in 0..20 {
        candidates.push(NicotineCandidate {
            username: format!("peer_{}", i),
            filename: format!("Track_{}.flac", i),
            size_bytes: 20 * 1024 * 1024,
            bitrate_kbps: Some(1411),
            sample_rate: Some(44100),
            bit_depth: Some(16),
            speed_kbps: Some(500.0),
            in_queue: 0,
            score: 50.0,
            probed_verdict: None,
        });
    }

    state
        .tx
        .try_send(JobEvent::Progress(
            1,
            0,
            JobPhase::AwaitingSelection(candidates.clone(), Vec::new()),
            25.0,
            "Select Quality".into(),
            "--:--".into(),
            None,
        ))
        .unwrap();

    state.poll_updates();

    // Target reached: selector opens directly without expansion prompt
    assert!(!state.seed_expansion.is_open);
    assert!(state.picker.is_open);
    assert_eq!(state.picker.candidates.len(), 20);
}

#[test]
fn test_seed_expansion_key_actions() {
    let mut state = DownloaderState::new();
    state.seed_expansion.is_open = true;
    // Test 'p' key: increments target by 10 and closes modal
    state.handle_key(KeyCode::Char('p'));
    assert_eq!(state.seed_expansion.target_seeds, 30);
    assert!(!state.seed_expansion.is_open);

    state.queue.push(queue_job(
        1,
        JobPhase::AwaitingSelection(
            vec![make_test_candidate("peer1", "Album", "song.flac")],
            vec![],
        ),
    ));
    state.open_job(1);
    state.handle_key(KeyCode::Char('u'));
    assert!(!state.seed_expansion.is_open);
    assert!(state.picker.is_open);
    assert_eq!(state.picker.candidates.len(), 1);

    state.handle_key(KeyCode::Esc);
    state.queue.push(queue_job(
        2,
        JobPhase::AwaitingSelection(
            vec![make_test_candidate("peer2", "Album", "song.flac")],
            vec![],
        ),
    ));
    state.open_job(2);
    state.handle_key(KeyCode::Esc);
    assert!(!state.seed_expansion.is_open);
    assert!(matches!(
        state.queue.jobs[1].phase,
        JobPhase::AwaitingSelection(..)
    ));
    state.open_job(2);
    state.handle_key(KeyCode::Char('a'));
    assert!(matches!(state.queue.jobs[1].phase, JobPhase::Failed(_)));
}

#[test]
fn test_seed_expansion_duration_adjustments() {
    let mut state = DownloaderState::new();
    assert_eq!(state.seed_expansion.search_duration_secs, 30);
    assert_eq!(state.seed_expansion.duration_secs, 30);

    state.seed_expansion.is_open = true;

    // 1. Right arrow bumps +5s -> 35s
    state.handle_key(KeyCode::Right);
    assert_eq!(state.seed_expansion.duration_secs, 35);

    // 2. Left arrow drops -5s -> 30s, and again -> 25s
    state.handle_key(KeyCode::Left);
    state.handle_key(KeyCode::Left);
    assert_eq!(state.seed_expansion.duration_secs, 25);

    // 3. Drop past minimum -> clamps to 10s
    for _ in 0..10 {
        state.handle_key(KeyCode::Left);
    }
    assert_eq!(state.seed_expansion.duration_secs, 10);

    // 4. Test direct numeric typing mode: press 't', type '4', '5', Enter
    state.handle_key(KeyCode::Char('t'));
    assert!(state.seed_expansion.editing_time);

    // Clear existing buffer with backspaces
    state.handle_key(KeyCode::Backspace);
    state.handle_key(KeyCode::Backspace);
    state.handle_key(KeyCode::Char('4'));
    state.handle_key(KeyCode::Char('5'));
    state.handle_key(KeyCode::Enter);

    assert!(!state.seed_expansion.editing_time);
    assert_eq!(state.seed_expansion.duration_secs, 45);

    // 5. Proceed with 'p': updates state.seed_expansion.search_duration_secs to 45 and target_seeds to 30
    state.handle_key(KeyCode::Char('p'));
    assert_eq!(state.seed_expansion.search_duration_secs, 45);
    assert_eq!(state.seed_expansion.target_seeds, 30);
    assert!(!state.seed_expansion.is_open);
}

#[test]
fn test_advanced_search_modal_key_navigation_and_engine_cycling() {
    let mut state = DownloaderState::new();
    state.selected_policy = AcquisitionPolicy::LosslessOnly;
    assert!(!state.adv_search.is_open);

    // Press 's' to open unified Search & Download modal on field 0 (Link / Quick Search)
    state.handle_key(KeyCode::Char('s'));
    assert!(state.adv_search.is_open);
    assert_eq!(state.adv_search.focused_field, 0);

    // Tab to Artist (field 1)
    state.handle_key(KeyCode::Tab);
    assert_eq!(state.adv_search.focused_field, 1);
    for c in "Radiohead".chars() {
        state.handle_key(KeyCode::Char(c));
    }
    assert_eq!(state.adv_search.artist, "Radiohead");

    // Tab to Song (field 2)
    state.handle_key(KeyCode::Tab);
    assert_eq!(state.adv_search.focused_field, 2);
    for c in "Weird Fishes".chars() {
        state.handle_key(KeyCode::Char(c));
    }
    assert_eq!(state.adv_search.track, "Weird Fishes");

    // Tab to Album (field 3)
    state.handle_key(KeyCode::Tab);
    assert_eq!(state.adv_search.focused_field, 3);
    for c in "In Rainbows".chars() {
        state.handle_key(KeyCode::Char(c));
    }
    assert_eq!(state.adv_search.album, "In Rainbows");

    // Tab to Source Mode (field 4)
    state.handle_key(KeyCode::Tab);
    assert_eq!(state.adv_search.focused_field, 4);
    assert_eq!(
        state.adv_search.target_engine,
        SearchTargetEngine::LosslessOnly
    );

    // Right arrow cycles: LosslessOnly -> Fallback -> StandardMp3 -> LosslessOnly
    state.handle_key(KeyCode::Right);
    assert_eq!(state.adv_search.target_engine, SearchTargetEngine::Fallback);
    state.handle_key(KeyCode::Right);
    assert_eq!(
        state.adv_search.target_engine,
        SearchTargetEngine::StandardMp3
    );
    state.handle_key(KeyCode::Right);
    assert_eq!(
        state.adv_search.target_engine,
        SearchTargetEngine::LosslessOnly
    );

    // Esc closes modal
    state.handle_key(KeyCode::Esc);
    assert!(!state.adv_search.is_open);
}

#[tokio::test]
async fn test_advanced_search_modal_submit_and_policy_selection() {
    let mut state = DownloaderState::new();
    state.adv_search.is_open = true;
    state.adv_search.artist = "Kendrick Lamar".to_string();
    state.adv_search.track = "Not Like Us".to_string();
    state.adv_search.target_engine = SearchTargetEngine::LosslessOnly;

    // Press Enter to submit search
    state.handle_key(KeyCode::Enter);
    assert!(!state.adv_search.is_open);
    assert_eq!(state.selected_policy, AcquisitionPolicy::LosslessOnly);
    assert_eq!(state.queue.jobs.len(), 1);
    assert_eq!(
        state.queue.jobs[0].display_name,
        "Kendrick Lamar - Not Like Us"
    );
}

#[tokio::test]
async fn test_structured_request_keeps_identity_across_metadata_and_picker() {
    let mut state = DownloaderState::new();
    state.adv_search.is_open = true;
    state.adv_search.artist = " jane remover ".into();
    state.adv_search.track = " push ".into();
    state.adv_search.album = "Album Context".into();
    state.handle_key(KeyCode::Enter);
    let job = &state.queue.jobs[0];
    assert_eq!(job.display_name, "jane remover - push");
    assert_eq!(job.request.source, "jane remover push");
    assert_eq!(job.target().title(), "push");
    assert_eq!(job.target().scope, DownloadScope::Track);
    assert!(state.adv_search.artist.is_empty());
    let id = job.id;
    let attempt = job.attempt;

    for (event_attempt, metadata) in [
        (attempt, "Unknown - jane remover push"),
        (attempt, "Jane Remover - Push (Remastered)"),
        (attempt + 1, "Other - Track"),
    ] {
        state
            .tx
            .try_send(JobEvent::Metadata {
                id,
                attempt: event_attempt,
                target: DownloadTarget::from_title(metadata),
            })
            .unwrap();
        state.poll_updates();
        let job = &state.queue.jobs[0];
        assert_eq!(job.display_name, "jane remover - push");
        assert_eq!(job.target().query(), "jane remover push");
        assert_eq!(job.target().album, "Album Context");
        assert!(job.spectral_verdict.is_none());
    }
    state.queue.jobs[0].phase = JobPhase::AwaitingSelection(
        vec![make_test_candidate("peer", "Album", "01 - Push.flac")],
        vec![],
    );
    state.picker.download_entire_album = true;
    assert!(state.open_picker_for_job(1));
    assert_eq!(state.picker.target_artist, "jane remover");
    assert_eq!(state.picker.target_title, "push");
    assert!(!state.picker.download_entire_album);
    state.handle_key(KeyCode::Enter);
    let job = &state.queue.jobs[0];
    assert_eq!(job.display_name, "jane remover - push");
    assert!(job
        .selected_file
        .as_ref()
        .unwrap()
        .ends_with("01 - Push.flac"));
}

#[test]
fn test_request_labels_queries_and_scope() {
    let album = DownloadRequest::from_fields("Radiohead", "", "In Rainbows");
    assert_eq!(album.label(), "[ALBUM] Radiohead - In Rainbows");
    assert_eq!(album.source, "Radiohead In Rainbows");
    assert_eq!(album.target.scope, DownloadScope::Album);
    let track = DownloadRequest::from_fields("", "push", "");
    assert_eq!(track.label(), "push");
    assert_eq!(track.target.query(), "push");
    let phrase = DownloadRequest::from_text("jane remover push");
    assert_eq!(phrase.label(), "jane remover push");
    assert!(phrase.target.artist.is_empty());
    let delimited = DownloadRequest::from_text("jane remover - push");
    assert_eq!(delimited.target.query(), "jane remover push");
    let url = "https://www.youtube.com/playlist?list=abc123";
    let playlist = DownloadRequest::from_text(url);
    assert_eq!(playlist.source, url);
    assert_eq!(playlist.kind, RequestKind::Url);
    assert_eq!(playlist.target.scope, DownloadScope::Album);
}

#[tokio::test]
async fn test_smart_omnibox_plain_text_query() {
    let mut state = DownloaderState::new();
    state.input_text = "Deftones - Change".to_string();
    state.submit_current();

    assert_eq!(state.queue.jobs.len(), 1);
    assert_eq!(state.queue.jobs[0].display_name, "Deftones - Change");
    assert!(state.input_text.is_empty());
}

#[test]
fn test_is_capturing_input_all_states() {
    let mut state = DownloaderState::new();
    assert!(!state.is_capturing_input());

    state.is_editing_url = true;
    assert!(state.is_capturing_input());
    state.is_editing_url = false;

    state.picker.is_open = true;
    assert!(state.is_capturing_input());
    state.picker.is_open = false;

    state.picker.show_manual_entry_modal = true;
    assert!(state.is_capturing_input());
    state.picker.show_manual_entry_modal = false;

    state.show_query_override_modal = true;
    assert!(state.is_capturing_input());
    state.show_query_override_modal = false;

    state.seed_expansion.is_open = true;
    assert!(state.is_capturing_input());
    state.seed_expansion.is_open = false;

    state.adv_search.is_open = true;
    assert!(state.is_capturing_input());
    state.adv_search.is_open = false;

    assert!(!state.is_capturing_input());
}

#[test]
fn test_paste_into_advanced_search_modal() {
    let mut state = DownloaderState::new();
    state.adv_search.is_open = true;

    state.adv_search.focused_field = 1;
    state.paste("Radiohead");
    assert_eq!(state.adv_search.artist, "Radiohead");

    state.adv_search.focused_field = 2;
    state.paste("Creep");
    assert_eq!(state.adv_search.track, "Creep");

    state.adv_search.focused_field = 3;
    state.paste("Pablo Honey");
    assert_eq!(state.adv_search.album, "Pablo Honey");

    // Field 0 pastes into link / quick search
    state.adv_search.focused_field = 0;
    state.paste("https://youtu.be/abc");
    assert_eq!(state.input_text, "https://youtu.be/abc");
}

#[test]
fn test_delete_selected_job_middle_and_index_adjustment() {
    let mut state = DownloaderState::new();
    for id in 1..=3 {
        state.queue.push(DownloadJob {
            search: Default::default(),
            id,
            request: DownloadRequest::from_text(&format!("track-{}", id)),
            attempt: 0,
            resolved: None,
            selected_file: None,
            display_name: format!("Track #{}", id),
            output_path: None,
            quality: Mp3Quality::FlacLossless,
            policy: AcquisitionPolicy::LosslessOnly,
            phase: JobPhase::Queued,
            progress: 0.0,
            speed: "--".to_string(),
            eta: "--:--".to_string(),
            spectral_verdict: None,
        });
    }
    state.queue.select(state.queue.jobs[1].id);

    state.delete_selected_job();

    assert_eq!(state.queue.jobs.len(), 2);
    assert_eq!(state.queue.jobs[0].id, 1);
    assert_eq!(state.queue.jobs[1].id, 3);
    assert_eq!(state.queue.selected_index(), Some(1));
    assert_eq!(state.queue.list_state.selected(), Some(1));
    assert!(state.status_message.contains("Deleted job #2"));
}

#[test]
fn test_delete_selected_job_last() {
    let mut state = DownloaderState::new();
    for id in 1..=3 {
        state.queue.push(DownloadJob {
            search: Default::default(),
            id,
            request: DownloadRequest::from_text(&format!("track-{}", id)),
            attempt: 0,
            resolved: None,
            selected_file: None,
            display_name: format!("Track #{}", id),
            output_path: None,
            quality: Mp3Quality::FlacLossless,
            policy: AcquisitionPolicy::LosslessOnly,
            phase: JobPhase::Queued,
            progress: 0.0,
            speed: "--".to_string(),
            eta: "--:--".to_string(),
            spectral_verdict: None,
        });
    }
    state.queue.select(state.queue.jobs[2].id);

    state.delete_selected_job();

    assert_eq!(state.queue.jobs.len(), 2);
    assert_eq!(state.queue.selected_index(), Some(1)); // clamps to last remaining item
    assert_eq!(state.queue.list_state.selected(), Some(1));
    assert!(state.status_message.contains("Deleted job #3"));
}

#[test]
fn test_delete_selected_job_only_one_clears_selection() {
    let mut state = DownloaderState::new();
    state.queue.push(DownloadJob {
        search: Default::default(),
        id: 1,
        request: DownloadRequest::from_text("single"),
        attempt: 0,
        resolved: None,
        selected_file: None,
        display_name: "Single Track".to_string(),
        output_path: None,
        quality: Mp3Quality::FlacLossless,
        policy: AcquisitionPolicy::LosslessOnly,
        phase: JobPhase::Queued,
        progress: 0.0,
        speed: "--".to_string(),
        eta: "--:--".to_string(),
        spectral_verdict: None,
    });
    state.queue.select(state.queue.jobs[0].id);

    state.delete_selected_job();

    assert!(state.queue.jobs.is_empty());
    assert_eq!(state.queue.selected_index(), None);
    assert_eq!(state.queue.list_state.selected(), None);
    assert!(state.status_message.contains("Deleted job #1"));

    // Deleting when empty reports no jobs
    state.delete_selected_job();
    assert!(state.status_message.contains("No search or download jobs"));
}

#[test]
fn test_delete_selected_job_clears_pending_modal() {
    let mut state = DownloaderState::new();
    state.queue.push(DownloadJob {
        search: Default::default(),
        id: 42,
        request: DownloadRequest::from_text("track-42"),
        attempt: 0,
        resolved: None,
        selected_file: None,
        display_name: "Track 42".to_string(),
        output_path: None,
        quality: Mp3Quality::FlacLossless,
        policy: AcquisitionPolicy::LosslessOnly,
        phase: JobPhase::Queued,
        progress: 25.0,
        speed: "--".to_string(),
        eta: "--:--".to_string(),
        spectral_verdict: None,
    });
    state.picker.pending_job_id = Some(42);
    state.picker.is_open = true;
    state.seed_expansion.job_id = Some(42);
    state.seed_expansion.is_open = true;

    state.delete_selected_job();

    assert!(!state.picker.is_open);
    assert_eq!(state.picker.pending_job_id, None);
    assert!(!state.seed_expansion.is_open);
    assert_eq!(state.seed_expansion.job_id, None);
}

#[test]
fn test_delete_keys_in_queue_tab() {
    let mut state = DownloaderState::new();
    state.queue.push(DownloadJob {
        search: Default::default(),
        id: 10,
        request: DownloadRequest::from_text("track-10"),
        attempt: 0,
        resolved: None,
        selected_file: None,
        display_name: "Track 10".to_string(),
        output_path: None,
        quality: Mp3Quality::FlacLossless,
        policy: AcquisitionPolicy::LosslessOnly,
        phase: JobPhase::Queued,
        progress: 0.0,
        speed: "--".to_string(),
        eta: "--:--".to_string(),
        spectral_verdict: None,
    });
    state.queue.push(DownloadJob {
        search: Default::default(),
        id: 20,
        request: DownloadRequest::from_text("track-20"),
        attempt: 0,
        resolved: None,
        selected_file: None,
        display_name: "Track 20".to_string(),
        output_path: None,
        quality: Mp3Quality::FlacLossless,
        policy: AcquisitionPolicy::LosslessOnly,
        phase: JobPhase::Queued,
        progress: 0.0,
        speed: "--".to_string(),
        eta: "--:--".to_string(),
        spectral_verdict: None,
    });

    state.queue.select(10);
    // 'd' key deletes selected job (index 0)
    state.handle_key(KeyCode::Char('d'));
    assert_eq!(state.queue.jobs.len(), 1);
    assert_eq!(state.queue.jobs[0].id, 20);

    // 'Delete' key deletes remaining job
    state.handle_key(KeyCode::Delete);
    assert!(state.queue.jobs.is_empty());
}

#[tokio::test]
async fn test_audio_player_workflow_and_eq_persistence() {
    let mut state = DownloaderState::new();
    state.focused_field = 1; // Unfocus text box so hotkeys work

    // Add a mock completed job
    state.queue.push(DownloadJob {
        search: Default::default(),
        id: 1,
        request: DownloadRequest::from_text("mock_track.flac"),
        attempt: 0,
        resolved: None,
        selected_file: None,
        display_name: "Mock Track".to_string(),
        output_path: None,
        quality: Mp3Quality::FlacLossless,
        policy: AcquisitionPolicy::LosslessOnly,
        phase: JobPhase::Completed,
        progress: 100.0,
        speed: "Done".to_string(),
        eta: "00:00".to_string(),
        spectral_verdict: None,
    });

    // Load mock audio samples so Space toggle has real audio frames to play
    state.player.load_test_samples(vec![[0.1, 0.1]; 48000 * 10]);

    // 1. Switch to Tab 5 (Audio Player) via '5'
    state.handle_key(KeyCode::Char('5'));
    assert_eq!(state.active_tab, DownloaderTab::Visuals);
    assert_eq!(DownloaderTab::Visuals.label(), "[5] Player");

    // 2. Audio Player hotkeys
    // Space toggles playback
    assert!(!state.player.is_playing());
    state.handle_key(KeyCode::Char(' '));
    assert!(state.player.is_playing());
    assert!(state.status_message.contains("[PLAYING]"));

    // Seek
    state.handle_key(KeyCode::Right);
    assert!(state.status_message.contains("Seek +5s"));
    state.handle_key(KeyCode::Left);
    assert!(state.status_message.contains("Seek -5s"));

    // Restart
    state.handle_key(KeyCode::Char('r'));
    assert!(state.status_message.contains("Restarted from beginning"));

    // 3. Option A: Switch to Tab 3 (EQ Lab) while playback remains active
    state.handle_key(KeyCode::Char('3'));
    assert_eq!(state.active_tab, DownloaderTab::Eq);
    // Playback remains active during live auditioning of EQ rails
    assert!(state.player.is_playing());

    // 4. Save enhanced master via 's' in EQ Lab
    state.handle_key(KeyCode::Char('s'));
    assert!(state.status_message.contains("Enhancing track #1"));
}

#[tokio::test]
async fn test_dynamic_title_replacement_and_saved_path_binding() {
    let mut state = DownloaderState::new();
    state.queue.push(DownloadJob {
        search: Default::default(),
        id: 99,
        request: DownloadRequest::from_text("https://www.youtube.com/watch?v=3_soA123456"),
        attempt: 0,
        resolved: None,
        selected_file: None,
        display_name: "https://www.youtube.com/watch?v=3_soA...".to_string(),
        output_path: None,
        quality: Mp3Quality::Mp3_320k,
        policy: AcquisitionPolicy::Fallback,
        phase: JobPhase::Queued,
        progress: 0.0,
        speed: "--".to_string(),
        eta: "--:--".to_string(),
        spectral_verdict: None,
    });

    // 1. Worker sends resolved title
    state
        .tx
        .send(JobEvent::Metadata {
            id: 99,
            attempt: 0,
            target: DownloadTarget::from_title("Daft Punk - One More Time"),
        })
        .await
        .unwrap();

    state.poll_updates();
    assert_eq!(
        state.queue.jobs[0].display_name,
        "Daft Punk - One More Time"
    );

    // 2. Create a temporary dummy audio file to simulate successful download
    let temp_dir = std::env::temp_dir();
    let dummy_audio = temp_dir.join("orchestria_test_daft_punk.flac");
    let _ = std::fs::write(&dummy_audio, b"fLaC dummy content");

    // 3. Worker sends completed status with Saved to path
    let _ = state
        .tx
        .send(JobEvent::Progress(
            99,
            0,
            JobPhase::Completed,
            100.0,
            "Done".into(),
            "00:00".into(),
            Some(format!(
                "LOSSLESS VERIFIED: True Lossless (Saved to {})",
                dummy_audio.display()
            )),
        ))
        .await;

    state.poll_updates();
    assert_eq!(state.queue.jobs[0].output_path, Some(dummy_audio.clone()));
    assert_eq!(state.queue.jobs[0].phase, JobPhase::Completed);

    // Cleanup
    let _ = std::fs::remove_file(dummy_audio);
}

#[tokio::test]
async fn test_lossless_selector_immediate_name_and_quality_update() {
    let mut state = DownloaderState::new();
    state.queue.push(DownloadJob {
        search: Default::default(),
        id: 7,
        request: DownloadRequest::from_text("https://www.youtube.com/watch?v=sample123"),
        attempt: 0,
        resolved: None,
        selected_file: None,
        display_name: "https://www.youtube.com/watch?v=sample...".to_string(),
        output_path: None,
        quality: Mp3Quality::Mp3_320k,
        policy: AcquisitionPolicy::Fallback,
        phase: JobPhase::AwaitingSelection(vec![], vec![]),
        progress: 30.0,
        speed: "--".to_string(),
        eta: "--:--".to_string(),
        spectral_verdict: None,
    });

    state.picker.candidates = vec![NicotineCandidate {
        username: "audiophile_peer".to_string(),
        filename: "Shared/Music/Daft Punk/Discovery/01 - Daft Punk - One More Time (Lossless).flac"
            .to_string(),
        size_bytes: 45_000_000,
        speed_kbps: Some(1500.0),
        in_queue: 0,
        score: 100.0,
        bitrate_kbps: Some(1411),
        sample_rate: Some(44100),
        bit_depth: Some(16),
        probed_verdict: None,
    }];
    state.queue.jobs[0].phase =
        JobPhase::AwaitingSelection(std::mem::take(&mut state.picker.candidates), vec![]);
    state.open_picker_for_job(7);

    // User hits Enter to select candidate 0
    state.handle_key(KeyCode::Enter);

    // Selector closes and job immediately updates
    assert!(!state.picker.is_open);
    assert_eq!(state.queue.jobs[0].quality, Mp3Quality::FlacLossless);
    assert_eq!(state.queue.jobs[0].policy, AcquisitionPolicy::LosslessOnly);
    assert!(state.queue.jobs[0].display_name.contains("One More Time"));
    assert!(!state.queue.jobs[0].display_name.contains("http"));
}

#[test]
fn test_wrap_text_to_chunks() {
    let err = "Search failed: Failed to initiate search: error sending request for url (http://localhost:5030/api/v0/search)";
    let chunks = wrap_text_to_chunks(err, 40);
    assert!(chunks.len() >= 2);
    for c in &chunks {
        assert!(c.len() <= 40, "Chunk exceeded max_width: '{}'", c);
    }
    let joined = chunks.join(" ");
    assert!(joined.contains("Search failed:"));
    assert!(joined.contains("http://localhost:5030"));

    // Single word longer than limit breaks cleanly without panic
    let long_word = "abcdefghijklmnopqrstuvwxyz1234567890";
    let word_chunks = wrap_text_to_chunks(long_word, 10);
    assert_eq!(word_chunks.len(), 4);
    assert_eq!(word_chunks[0], "abcdefghij");
}

#[test]
fn test_job_phase_short_label_and_full_label() {
    let long_err = "Soulseek daemon unreachable (slskd daemon unreachable: error sending request for url (http://localhost:5030))";
    let phase = JobPhase::Failed(long_err.to_string());
    assert_eq!(phase.short_label(), "[FAILED]");
    assert!(phase
        .label()
        .starts_with("[FAILED: Soulseek daemon unreachable"));
}

#[test]
fn test_dynamic_spectrum_width_and_markers() {
    let num_bands = 32;
    let inner_w = 175;
    let col_width = (inner_w / num_bands).max(3);
    assert_eq!(col_width, 5);
    let total_graph_w = col_width * num_bands;
    assert_eq!(total_graph_w, 160);
    let excess = inner_w - total_graph_w;
    assert_eq!(excess, 15);
    let left_pad = excess / 2;
    assert_eq!(left_pad, 7);
    let bar_w = col_width - 1;
    assert_eq!(bar_w, 4);

    // Marker position test
    let center_band0 = left_pad + (bar_w / 2);
    assert_eq!(center_band0, 9);
    let center_band31 = left_pad + 31 * col_width + (bar_w / 2);
    assert_eq!(center_band31, 7 + 155 + 2); // 164
    assert!(center_band31 < inner_w);
}

#[test]
fn test_audio_player_volume_keybindings() {
    let mut state = DownloaderState::new();
    state.active_tab = DownloaderTab::Visuals;
    state.player.set_volume_pct(80);
    assert_eq!(state.player.volume_pct(), 80);

    // 1. Up key increases volume by 5%
    state.handle_key(KeyCode::Up);
    assert_eq!(state.player.volume_pct(), 85);
    assert!(state.status_message.contains("85%"));

    // 2. Down key decreases volume by 5%
    state.handle_key(KeyCode::Down);
    assert_eq!(state.player.volume_pct(), 80);

    // 3. Plus/Minus keys
    state.handle_key(KeyCode::Char('+'));
    assert_eq!(state.player.volume_pct(), 85);
    state.handle_key(KeyCode::Char('-'));
    assert_eq!(state.player.volume_pct(), 80);

    // 4. Mute toggle ('m')
    state.handle_key(KeyCode::Char('m'));
    assert_eq!(state.player.volume_pct(), 0);
    assert!(state.status_message.contains("MUTED"));

    // 5. Unmute restores to 100%
    state.handle_key(KeyCode::Char('m'));
    assert_eq!(state.player.volume_pct(), 100);
    assert!(state.status_message.contains("UNMUTED"));
}

#[test]
fn test_queue_titles_are_stable_and_fit_terminal_cells() {
    let mut state = DownloaderState::new();
    let mut job = queue_job(1, JobPhase::Queued);
    job.display_name = "東京 ♫ — Cyber City [Lossless 24-bit/96kHz]".repeat(4);
    state.queue.push(job);
    let backend = ratatui::backend::TestBackend::new(42, 18);
    let mut terminal = ratatui::Terminal::new(backend).unwrap();
    let theme = crate::ui::theme::ThemePalette::default();
    let mut render = || {
        terminal
            .draw(|f| state.render(f, f.area(), &theme))
            .unwrap();
        let row = state.hitboxes.queue_row_rects[0].0;
        let buf = terminal.backend().buffer();
        let title = (row.x..row.right())
            .map(|x| buf[(x, row.y)].symbol())
            .collect::<String>();
        assert!(title.starts_with("> #1 東"), "{title}");
        assert!(title.contains('京'));
        assert!(title.contains('…'));
        assert_eq!(row.height, 2);
        assert_eq!(state.hitboxes.queue_actions[0].0.right(), row.right());
        title
    };
    assert_eq!(render(), render());
}

#[test]
fn test_album_sort_mode_cycling_and_hotkey() {
    let mut state = DownloaderState::new();
    assert_eq!(state.picker.album_sort_mode, AlbumSortMode::FastestPeer);
    assert_eq!(
        state.picker.album_sort_mode.label(),
        "Fastest Peer (Speed ↓)"
    );

    state.picker.is_open = true;
    state.picker.download_entire_album = true;

    state.handle_key(KeyCode::Char('s'));
    assert_eq!(
        state.picker.album_sort_mode,
        AlbumSortMode::TargetAndTrackCount
    );

    state.handle_key(KeyCode::Char('s'));
    assert_eq!(state.picker.album_sort_mode, AlbumSortMode::ShortestQueue);

    state.handle_key(KeyCode::Char('s'));
    assert_eq!(state.picker.album_sort_mode, AlbumSortMode::HighestQuality);

    state.handle_key(KeyCode::Char('s'));
    assert_eq!(state.picker.album_sort_mode, AlbumSortMode::ReleaseTitle);

    state.handle_key(KeyCode::Char('s'));
    assert_eq!(state.picker.album_sort_mode, AlbumSortMode::FastestPeer);
}

#[test]
fn test_album_release_clusters_sorting_fastest_peer() {
    let mut state = DownloaderState::new();
    state.picker.download_entire_album = true;
    state.picker.all_peer_files = vec![
        crate::harvest::slskd::SlskdFileResult {
            username: "peerA".to_string(),
            filename: "Album/01.flac".to_string(),
            size: 20_000_000,
            bitrate: Some(900),
            sample_rate: Some(44100),
            bit_depth: Some(16),
            upload_speed: Some(102_400),
            queue_length: 0,
            probed_verdict: None,
        },
        crate::harvest::slskd::SlskdFileResult {
            username: "peerA".to_string(),
            filename: "Album/02.flac".to_string(),
            size: 20_000_000,
            bitrate: Some(900),
            sample_rate: Some(44100),
            bit_depth: Some(16),
            upload_speed: Some(102_400),
            queue_length: 0,
            probed_verdict: None,
        },
        crate::harvest::slskd::SlskdFileResult {
            username: "peerB".to_string(),
            filename: "Album/01.flac".to_string(),
            size: 25_000_000,
            bitrate: Some(1000),
            sample_rate: Some(48000),
            bit_depth: Some(24),
            upload_speed: Some(1_536_000),
            queue_length: 0,
            probed_verdict: None,
        },
        crate::harvest::slskd::SlskdFileResult {
            username: "peerB".to_string(),
            filename: "Album/02.flac".to_string(),
            size: 25_000_000,
            bitrate: Some(1000),
            sample_rate: Some(48000),
            bit_depth: Some(24),
            upload_speed: Some(1_536_000),
            queue_length: 0,
            probed_verdict: None,
        },
    ];

    state.picker.album_sort_mode = AlbumSortMode::FastestPeer;
    let clusters = state.album_release_clusters();
    assert_eq!(clusters.len(), 2);
    assert_eq!(clusters[0].username, "peerB");
    assert_eq!(clusters[1].username, "peerA");
    assert_eq!(clusters[0].formatted_resolution(), "24-bit/48kHz");
    assert_eq!(clusters[1].formatted_resolution(), "16-bit/44.1kHz");

    state.picker.album_sort_mode = AlbumSortMode::ReleaseTitle;
    let clusters_title = state.album_release_clusters();
    assert_eq!(clusters_title[0].username, "peerA");
}

#[test]
fn test_single_file_sorting_modes() {
    let mut state = DownloaderState::new();
    state.picker.download_entire_album = false;

    let cand_slow_hires = NicotineCandidate {
        username: "peer_slow".to_string(),
        filename: "Jane Remover - 05 eyes off the wheel (24-192).flac".to_string(),
        size_bytes: 110_000_000,
        bitrate_kbps: Some(5600),
        sample_rate: Some(192000),
        bit_depth: Some(24),
        speed_kbps: Some(200.0),
        in_queue: 5,
        score: 70.0,
        probed_verdict: None,
    };

    let cand_fast_cd = NicotineCandidate {
        username: "peer_fast".to_string(),
        filename: "Jane Remover - 05 eyes off the wheel (CD).flac".to_string(),
        size_bytes: 35_000_000,
        bitrate_kbps: Some(900),
        sample_rate: Some(44100),
        bit_depth: Some(16),
        speed_kbps: Some(2500.0),
        in_queue: 0,
        score: 85.0,
        probed_verdict: None,
    };

    let cand_short_queue_mid = NicotineCandidate {
        username: "peer_queue0".to_string(),
        filename: "Jane Remover - 05 eyes off the wheel.flac".to_string(),
        size_bytes: 50_000_000,
        bitrate_kbps: Some(1411),
        sample_rate: Some(48000),
        bit_depth: Some(24),
        speed_kbps: Some(1200.0),
        in_queue: 0,
        score: 90.0,
        probed_verdict: None,
    };

    state.picker.candidates = vec![cand_slow_hires, cand_fast_cd, cand_short_queue_mid];

    // 1. FastestPeer sorting: peer_fast (2500 KB/s) must be first
    state.picker.album_sort_mode = AlbumSortMode::FastestPeer;
    let indices_fast = state.filtered_lossless_indices();
    assert_eq!(indices_fast[0], 1); // peer_fast

    // 2. HighestQuality sorting: 24/192 FLAC must be first
    state.picker.album_sort_mode = AlbumSortMode::HighestQuality;
    let indices_quality = state.filtered_lossless_indices();
    assert_eq!(indices_quality[0], 0); // peer_slow (24/192)

    // 3. ShortestQueue sorting: queue 0 items first
    state.picker.album_sort_mode = AlbumSortMode::ShortestQueue;
    let indices_queue = state.filtered_lossless_indices();
    assert_eq!(state.picker.candidates[indices_queue[0]].in_queue, 0);
    assert_eq!(indices_queue[2], 0); // peer_slow has queue 5, so last

    // 4. ReleaseTitle sorting: alphabetical by filename
    state.picker.album_sort_mode = AlbumSortMode::ReleaseTitle;
    let indices_title = state.filtered_lossless_indices();
    let name0 = &state.picker.candidates[indices_title[0]].filename;
    let name1 = &state.picker.candidates[indices_title[1]].filename;
    assert!(name0 <= name1);
}

#[tokio::test]
async fn test_authenticity_heuristics_and_safeguard() {
    let mut state = DownloaderState::new();
    state.picker.download_entire_album = false;

    let genuine_hires = NicotineCandidate {
        username: "audiophile".to_string(),
        filename: "Album/Track [24-192 FLAC].flac".to_string(),
        size_bytes: 109_900_000,
        bitrate_kbps: Some(5622),
        sample_rate: Some(192000),
        bit_depth: Some(24),
        speed_kbps: Some(1100.0),
        in_queue: 0,
        score: 95.0,
        probed_verdict: None,
    };
    assert_eq!(
        genuine_hires.evaluate_authenticity(),
        crate::harvest::nicotine::AuthenticityBadge::GenuineHiRes(24, 192)
    );
    assert!(!genuine_hires.evaluate_authenticity().is_suspect_or_fake());

    let fake_transcode = NicotineCandidate {
        username: "fake_uploader".to_string(),
        filename: "Album/Track (Transcode from 128k).flac".to_string(),
        size_bytes: 109_900_000,
        bitrate_kbps: Some(128),
        sample_rate: Some(192000),
        bit_depth: Some(24),
        speed_kbps: Some(1100.0),
        in_queue: 0,
        score: 80.0,
        probed_verdict: None,
    };
    assert!(fake_transcode.evaluate_authenticity().is_suspect_or_fake());

    state.queue.push(queue_job(
        1,
        JobPhase::AwaitingSelection(vec![fake_transcode], vec![]),
    ));
    state.open_picker_for_job(1);
    state.picker.selected_idx = 0;

    // First Enter key hits the fake lossless warning safeguard
    state.handle_key(KeyCode::Enter);
    assert!(state.picker.is_open); // Did not close selector
    assert!(state.picker.bypass_fake_warning); // Warning triggered
    assert!(state.status_message.contains("WARNING:"));

    // Second Enter key confirms user override
    state.handle_key(KeyCode::Enter);
    assert!(!state.picker.is_open); // Now closed/queued
    assert!(!state.picker.bypass_fake_warning);
}

#[test]
fn test_probe_authenticity_key_v() {
    let mut state = DownloaderState::new();
    state.picker.download_entire_album = false;

    let hires_cand = NicotineCandidate {
        username: "peer1".to_string(),
        filename: "Track.flac".to_string(),
        size_bytes: 100_000_000,
        bitrate_kbps: Some(5000),
        sample_rate: Some(192000),
        bit_depth: Some(24),
        speed_kbps: Some(1000.0),
        in_queue: 0,
        score: 90.0,
        probed_verdict: None,
    };

    state.picker.candidates = vec![hires_cand];
    state.picker.is_open = true;
    state.picker.selected_idx = 0;

    // Press 'V' to probe authenticity
    state.handle_key(KeyCode::Char('v'));
    let probed = state.picker.candidates[0]
        .probed_verdict
        .as_ref()
        .expect("Candidate should be probed");
    assert_eq!(
        probed.verdict,
        crate::harvest::spectral::QualityVerdict::TrueLosslessHiRes
    );
    assert!(state.status_message.contains("Probed authenticity"));
    let auth = state.picker.candidates[0].evaluate_authenticity();
    assert_eq!(auth.label(), "[VERIFIED HI-RES]");
    assert_eq!(auth.compact_label(), "[HI-RES]");
    assert!(!auth.is_suspect_or_fake());
}

#[test]
fn test_album_track_inspection_all_tracks_and_simplified_labels() {
    let mut state = DownloaderState::new();
    state.picker.download_entire_album = true;
    state.picker.is_open = true;
    state.picker.selected_idx = 0;

    // Album with 3 tracks: 2 genuine CD tracks, 1 suspect transcode (128 kbps fake FLAC)
    state.picker.all_peer_files = vec![
        crate::harvest::slskd::SlskdFileResult {
            username: "audiophile_peer".to_string(),
            filename: "Music/Pink Floyd - The Wall/01 - In the Flesh.flac".to_string(),
            size: 35 * 1024 * 1024,
            bitrate: Some(950),
            sample_rate: Some(44100),
            bit_depth: Some(16),
            upload_speed: Some(1500 * 1024),
            queue_length: 0,
            probed_verdict: None,
        },
        crate::harvest::slskd::SlskdFileResult {
            username: "audiophile_peer".to_string(),
            filename: "Music/Pink Floyd - The Wall/02 - The Thin Ice.flac".to_string(),
            size: 28 * 1024 * 1024,
            bitrate: Some(920),
            sample_rate: Some(44100),
            bit_depth: Some(16),
            upload_speed: Some(1500 * 1024),
            queue_length: 0,
            probed_verdict: None,
        },
        crate::harvest::slskd::SlskdFileResult {
            username: "audiophile_peer".to_string(),
            filename: "Music/Pink Floyd - The Wall/03 - Another Brick in the Wall (youtube transcode).flac".to_string(),
            size: 12 * 1024 * 1024,
            bitrate: Some(128),
            sample_rate: Some(44100),
            bit_depth: Some(16),
            upload_speed: Some(1500 * 1024),
            queue_length: 0,
            probed_verdict: None,
        },
    ];

    let clusters = state.album_release_clusters();
    assert_eq!(clusters.len(), 1);
    assert_eq!(clusters[0].tracks.len(), 3);
    assert!(!clusters[0].has_probed_tracks());

    // Press 'V' to inspect ALL tracks in the album
    state.handle_key(KeyCode::Char('v'));

    // Verify status message warns user about the fake transcode
    assert!(state
        .status_message
        .contains("Album inspection WARNING: 1 FAKE LOSSLESS transcode(s) detected"));
    assert!(state
        .status_message
        .contains("(2 verified) out of 3 tracks"));

    // Refresh clusters and verify probed verdicts were saved to all tracks
    let refreshed_clusters = state.album_release_clusters();
    let album = &refreshed_clusters[0];
    assert!(album.has_probed_tracks());
    let (total, verified, fakes) = album.inspected_counts();
    assert_eq!(total, 3);
    assert_eq!(verified, 2);
    assert_eq!(fakes, 1);

    // Verify individual track badges
    assert_eq!(
        album.tracks[0].evaluate_authenticity().compact_label(),
        "[VERIFIED]"
    );
    assert_eq!(
        album.tracks[1].evaluate_authenticity().compact_label(),
        "[VERIFIED]"
    );
    // Unmeasured heuristic fake stays Suspect (with evidence), never overclaiming ConfirmedFake.
    assert_eq!(
        album.tracks[2].evaluate_authenticity().compact_label(),
        "[SUSPECT]"
    );
    assert_eq!(
        album.tracks[2].evaluate_authenticity().label(),
        "[SUSPECT FAKE]"
    );
    assert!(
        album.tracks[2]
            .evaluate_authenticity()
            .explanation()
            .contains("Metadata heuristic only"),
        "expected metadata heuristic evidence, got: {}",
        album.tracks[2].evaluate_authenticity().explanation()
    );
}

#[tokio::test]
async fn test_trigger_direct_cdn_ingest_modal_hotkey_and_state() {
    let mut state = DownloaderState::new();
    state.input_text = "Daft Punk - Get Lucky".to_string();
    state.submit_current();
    let job_id = state.queue.jobs[0].id;

    let cand = NicotineCandidate {
        username: "peer1".to_string(),
        filename: "Get Lucky.flac".to_string(),
        size_bytes: 50_000_000,
        bitrate_kbps: Some(1411),
        sample_rate: Some(44100),
        bit_depth: Some(16),
        speed_kbps: Some(800.0),
        in_queue: 1,
        score: 85.0,
        probed_verdict: None,
    };
    state.queue.jobs[0].phase = JobPhase::AwaitingSelection(vec![cand], vec![]);
    state.open_picker_for_job(job_id);

    // Press 'T'  to trigger line-rate direct CDN ingest
    state.handle_key(KeyCode::Char('t'));
    assert!(!state.picker.is_open);
    assert_eq!(state.queue.jobs[0].policy, AcquisitionPolicy::Fallback);
    assert!(state.status_message.contains("Direct Line-Rate CDN Ingest"));
}

#[test]
fn test_speed_tier_and_eta_diagnostics() {
    use crate::harvest::nicotine::SpeedTier;

    // 1. High-speed peer: 2500 KB/s, 0 queue
    let fast_cand = NicotineCandidate {
        username: "fast_box".to_string(),
        filename: "Track.flac".to_string(),
        size_bytes: 50_000_000,
        bitrate_kbps: Some(1411),
        sample_rate: Some(44100),
        bit_depth: Some(16),
        speed_kbps: Some(2500.0),
        in_queue: 0,
        score: 95.0,
        probed_verdict: None,
    };
    assert_eq!(fast_cand.evaluate_speed_tier(), SpeedTier::HighSpeedPeer);
    assert_eq!(fast_cand.formatted_eta(), "ETA: ~20s");

    // 2. Congested queue: 8 in queue, with speed
    let queued_cand = NicotineCandidate {
        username: "slow_peer".to_string(),
        filename: "Track.flac".to_string(),
        size_bytes: 50_000_000,
        bitrate_kbps: Some(1411),
        sample_rate: Some(44100),
        bit_depth: Some(16),
        speed_kbps: Some(300.0),
        in_queue: 8,
        score: 40.0,
        probed_verdict: None,
    };
    assert_eq!(queued_cand.evaluate_speed_tier(), SpeedTier::CongestedQueue);
    assert_eq!(queued_cand.formatted_eta(), "ETA: ~2m 43s (Q:8)");

    // 2b. Queued candidate without active speed sample
    let queued_no_speed = NicotineCandidate {
        username: "slow_peer2".to_string(),
        filename: "Track.flac".to_string(),
        size_bytes: 50_000_000,
        bitrate_kbps: Some(1411),
        sample_rate: Some(44100),
        bit_depth: Some(16),
        speed_kbps: None,
        in_queue: 8,
        score: 40.0,
        probed_verdict: None,
    };
    assert_eq!(
        queued_no_speed.evaluate_speed_tier(),
        SpeedTier::CongestedQueue
    );
    assert_eq!(queued_no_speed.formatted_eta(), "ETA: ~49s (Q:8)");

    // 3. Standard peer: 400 KB/s, 1 in queue
    let std_cand = NicotineCandidate {
        username: "norm_peer".to_string(),
        filename: "Track.flac".to_string(),
        size_bytes: 30_000_000,
        bitrate_kbps: Some(1411),
        sample_rate: Some(44100),
        bit_depth: Some(16),
        speed_kbps: Some(400.0),
        in_queue: 1,
        score: 70.0,
        probed_verdict: None,
    };
    assert_eq!(std_cand.evaluate_speed_tier(), SpeedTier::StandardPeer);
    assert_eq!(std_cand.formatted_eta(), "ETA: ~1m 13s (Q:1)");

    // 4. SlskdFileResult parity
    let slskd_fast = crate::harvest::slskd::SlskdFileResult {
        username: "fast_box".to_string(),
        filename: "Track.flac".to_string(),
        size: 50_000_000,
        bitrate: Some(1411),
        sample_rate: Some(44100),
        bit_depth: Some(16),
        upload_speed: Some(2500 * 1024),
        queue_length: 0,
        probed_verdict: None,
    };
    assert_eq!(slskd_fast.evaluate_speed_tier(), SpeedTier::HighSpeedPeer);
    assert_eq!(slskd_fast.formatted_eta(), "ETA: ~20s");
}

#[tokio::test]
async fn test_f5_and_w_hotkey_triggers_daemon_refresh() {
    let mut state = DownloaderState::new();
    state.focused_field = 1;
    state.is_editing_url = false;

    state.handle_key(KeyCode::F(5));
    assert!(state.status_message.contains("Reconnecting to Soulseek"));

    state.handle_key(KeyCode::Char('w'));
    assert!(state.status_message.contains("Reconnecting to Soulseek"));
}

#[test]
fn test_disc_subfolder_resolution_preserves_album_name() {
    use crate::harvest::slskd::SlskdFileResult;
    let mut state = DownloaderState::new();
    state.selected_policy = AcquisitionPolicy::LosslessOnly;
    state.picker.all_peer_files = vec![
        SlskdFileResult {
            username: "peer1".to_string(),
            filename: "/Music/Radiohead - OK Computer (1997)/CD1/01 Airbag.flac".to_string(),
            size: 30_000_000,
            bitrate: Some(1411),
            sample_rate: Some(44100),
            bit_depth: Some(16),
            upload_speed: Some(500 * 1024),
            queue_length: 0,
            probed_verdict: None,
        },
        SlskdFileResult {
            username: "peer1".to_string(),
            filename: "/Music/Radiohead - OK Computer (1997)/CD2/01 Polyethylene.flac".to_string(),
            size: 32_000_000,
            bitrate: Some(1411),
            sample_rate: Some(44100),
            bit_depth: Some(16),
            upload_speed: Some(500 * 1024),
            queue_length: 0,
            probed_verdict: None,
        },
    ];

    let clusters = state.album_release_clusters();
    assert_eq!(
        clusters.len(),
        1,
        "Both CD1 and CD2 tracks should be grouped under a single parent release"
    );
    assert_eq!(clusters[0].directory, "Radiohead - OK Computer (1997)");
    assert_eq!(clusters[0].tracks.len(), 2);
}

#[test]
fn test_full_context_filtering_matches_across_release_hierarchy() {
    use crate::harvest::slskd::SlskdFileResult;
    let mut state = DownloaderState::new();
    state.selected_policy = AcquisitionPolicy::LosslessOnly;
    state.picker.all_peer_files = vec![
        SlskdFileResult {
            username: "flac_collector".to_string(),
            filename: "/Music/Radiohead/(2007) In Rainbows/01 15 Step.flac".to_string(),
            size: 25_000_000,
            bitrate: Some(1411),
            sample_rate: Some(44100),
            bit_depth: Some(16),
            upload_speed: Some(1000 * 1024),
            queue_length: 0,
            probed_verdict: None,
        },
        SlskdFileResult {
            username: "flac_collector".to_string(),
            filename: "/Music/Radiohead/(2007) In Rainbows/02 Bodysnatchers.flac".to_string(),
            size: 28_000_000,
            bitrate: Some(1411),
            sample_rate: Some(44100),
            bit_depth: Some(16),
            upload_speed: Some(1000 * 1024),
            queue_length: 0,
            probed_verdict: None,
        },
    ];
    state.picker.candidates = vec![NicotineCandidate {
        username: "flac_collector".to_string(),
        filename: "/Music/Radiohead/(2007) In Rainbows/01 15 Step.flac".to_string(),
        size_bytes: 25_000_000,
        bitrate_kbps: Some(1411),
        sample_rate: Some(44100),
        bit_depth: Some(16),
        speed_kbps: Some(1000.0),
        in_queue: 0,
        score: 90.0,
        probed_verdict: None,
    }];

    // Filtering for 'Radiohead In Rainbows' (artist in parent dir, album in sub dir)
    state.picker.filter_text = "Radiohead In Rainbows".to_string();
    let clusters = state.album_release_clusters();
    assert_eq!(
        clusters.len(),
        1,
        "Should match release across full directory hierarchy"
    );

    let indices = state.filtered_lossless_indices();
    assert_eq!(
        indices.len(),
        1,
        "Track list filtering should also match full context"
    );

    // Negative test: unrelated filter
    state.picker.filter_text = "Pink Floyd The Wall".to_string();
    let empty_clusters = state.album_release_clusters();
    assert_eq!(empty_clusters.len(), 0);
    let empty_indices = state.filtered_lossless_indices();
    assert_eq!(empty_indices.len(), 0);
}

#[test]
fn test_relevance_scoring_ranks_matching_album_above_fast_unrelated_peer() {
    use crate::harvest::slskd::SlskdFileResult;
    let mut state = DownloaderState::new();
    state.selected_policy = AcquisitionPolicy::LosslessOnly;
    state.picker.target_artist = "Radiohead".to_string();
    state.picker.target_title = "In Rainbows".to_string();

    state.picker.all_peer_files = vec![
        // Unrelated album from an ultra-fast peer (10 MB/s, 2 tracks)
        SlskdFileResult {
            username: "fast_peer".to_string(),
            filename: "/Music/Other Artist/Super Hits 2020/01 Hit.flac".to_string(),
            size: 40_000_000,
            bitrate: Some(1411),
            sample_rate: Some(44100),
            bit_depth: Some(16),
            upload_speed: Some(10000 * 1024),
            queue_length: 0,
            probed_verdict: None,
        },
        SlskdFileResult {
            username: "fast_peer".to_string(),
            filename: "/Music/Other Artist/Super Hits 2020/02 Hit.flac".to_string(),
            size: 40_000_000,
            bitrate: Some(1411),
            sample_rate: Some(44100),
            bit_depth: Some(16),
            upload_speed: Some(10000 * 1024),
            queue_length: 0,
            probed_verdict: None,
        },
        // Relevant album from a moderate peer (500 KB/s, 2 tracks)
        SlskdFileResult {
            username: "indie_peer".to_string(),
            filename: "/Music/Radiohead/In Rainbows (FLAC)/01 15 Step.flac".to_string(),
            size: 25_000_000,
            bitrate: Some(1411),
            sample_rate: Some(44100),
            bit_depth: Some(16),
            upload_speed: Some(500 * 1024),
            queue_length: 0,
            probed_verdict: None,
        },
        SlskdFileResult {
            username: "indie_peer".to_string(),
            filename: "/Music/Radiohead/In Rainbows (FLAC)/02 Bodysnatchers.flac".to_string(),
            size: 28_000_000,
            bitrate: Some(1411),
            sample_rate: Some(44100),
            bit_depth: Some(16),
            upload_speed: Some(500 * 1024),
            queue_length: 0,
            probed_verdict: None,
        },
    ];

    let clusters = state.album_release_clusters();
    assert_eq!(clusters.len(), 2);
    assert_eq!(
        clusters[0].directory, "In Rainbows (FLAC)",
        "Relevant album should rank #1 despite lower peer speed"
    );
    assert!(clusters[0].relevance_score("Radiohead", "In Rainbows") >= 100_000);
    assert_eq!(clusters[1].relevance_score("Radiohead", "In Rainbows"), 0);
}

#[test]
fn test_lossless_picker_close_and_clear_stale_data() {
    let mut state = DownloaderState::new();
    state.picker.is_open = true;
    state.picker.is_filtering = true;
    state.picker.show_manual_entry_modal = true;
    state.picker.show_swarm_dropdown = true;
    state.picker.bypass_fake_warning = true;
    state.picker.deep_search_running = true;
    state.picker.deep_search_progress = "Searching...".to_string();
    state.picker.filter_text = "flac".to_string();
    state.picker.pending_job_id = Some(42);
    state.picker.selected_idx = 3;
    state
        .picker
        .candidates
        .push(make_test_candidate("peer1", "Artist/Album", "01.flac"));
    let gen_before = state.picker.deep_search_gen;

    state.picker.close();
    assert!(!state.picker.is_open);
    assert!(!state.picker.is_filtering);
    assert!(!state.picker.show_manual_entry_modal);
    assert!(!state.picker.show_swarm_dropdown);
    assert!(!state.picker.bypass_fake_warning);
    assert!(!state.picker.deep_search_running);
    assert!(state.picker.deep_search_progress.is_empty());
    assert!(state.picker.deep_search_gen > gen_before);
    assert_eq!(state.picker.candidates.len(), 1);

    state.picker.clear_stale_data();
    assert!(state.picker.candidates.is_empty());
    assert!(state.picker.all_peer_files.is_empty());
    assert!(state.picker.filter_text.is_empty());
    assert_eq!(state.picker.pending_job_id, None);
    assert_eq!(state.picker.selected_idx, 0);
}

#[test]
fn test_seed_expansion_close_and_clear_resets_state() {
    let mut state = DownloaderState::new();
    state.seed_expansion.is_open = true;
    state.seed_expansion.editing_time = true;
    state.seed_expansion.job_id = Some(7);
    state.seed_expansion.found_count = 5;
    state.seed_expansion.close_and_clear();
    assert!(!state.seed_expansion.is_open);
    assert!(!state.seed_expansion.editing_time);
    assert_eq!(state.seed_expansion.job_id, None);
    assert_eq!(state.seed_expansion.found_count, 0);
}

#[test]
fn test_editor_timeline_styles_cycle_and_render_full_height_transparent() {
    use crate::ui::theme::ThemePalette;
    use ratatui::backend::TestBackend;
    use ratatui::style::{Color, Modifier};
    use ratatui::Terminal;

    let mut state = DownloaderState::new();
    state.active_tab = DownloaderTab::Editor;

    // Generate 2 seconds of dynamic stereo audio so peaks, RMS, and brightness vary across columns
    let sr = 8000.0f32;
    let total = 16000usize;
    let mut pcm = Vec::with_capacity(total);
    for i in 0..total {
        let t = i as f32 / sr;
        let env = (t * std::f32::consts::PI * 1.5)
            .sin()
            .abs()
            .clamp(0.08, 0.98);
        let l = (t * std::f32::consts::TAU * (120.0 + 3000.0 * (t / 2.0))).sin() * env;
        let r = (t * std::f32::consts::TAU * (240.0 + 1800.0 * (1.0 - t / 2.0))).sin() * env * 0.8;
        pcm.push([l, r]);
    }
    state
        .editor
        .load_buffer(None, "Dynamic Test Track".to_string(), pcm.clone(), sr);
    state.editor.set_in_at_frame(2000);
    state.editor.set_out_at_frame(12000);
    state.player.load_pcm_buffer(
        pcm,
        crate::dsp::TrackInfo {
            file_path: std::path::PathBuf::from("dyn.wav"),
            title: "Dynamic Test Track".to_string(),
            artist: "Test".to_string(),
            duration_secs: 2.0,
            sample_rate: sr as u32,
            channels: 2,
            format: "WAV".to_string(),
        },
    );
    state.player.seek_to_secs(0.75);

    let theme = ThemePalette::default();
    let start_style = state.editor.timeline_style;

    for (w, h) in [(140u16, 40u16), (80u16, 24u16), (22u16, 16u16)] {
        for &style in TimelineVisualStyle::all() {
            state.editor.timeline_style = style;
            let backend = TestBackend::new(w, h);
            let mut terminal = Terminal::new(backend).unwrap();
            terminal
                .draw(|f| {
                    state.render_editor_tab(f, f.area(), &theme);
                })
                .unwrap();

            let buf = terminal.backend().buffer();
            // Guarantee transparent backgrounds and zero underlines across every single cell
            for y in 0..h {
                for x in 0..w {
                    let cell = &buf[(x, y)];
                    assert_eq!(
                        cell.bg,
                        Color::Reset,
                        "Style {:?} at {}x{} leaked colored bg {:?} at ({},{})",
                        style,
                        w,
                        h,
                        cell.bg,
                        x,
                        y
                    );
                    assert!(
                        !cell.modifier.contains(Modifier::UNDERLINED),
                        "Style {:?} at {}x{} set UNDERLINED at ({},{})",
                        style,
                        w,
                        h,
                        x,
                        y
                    );
                }
            }

            // At 140x40, confirm waveform fills past the old 7-row clamp
            if w == 140 && h == 40 {
                let wf = state.hitboxes.editor_waveform_area;
                assert!(
                    wf.height >= 20,
                    "Expected full-height waveform area >= 20 rows at 140x40, got {}",
                    wf.height
                );
                assert!(state.hitboxes.editor_style_btn.width > 0);
                // Ensure non-empty glyphs appear in lower waveform rows (beyond row + 9)
                let deep_y = wf.y + 12;
                let non_empty_deep = (wf.x..wf.x + wf.width)
                    .filter(|&x| buf[(x, deep_y)].symbol() != " ")
                    .count();
                assert!(
                    non_empty_deep > 0,
                    "Style {:?} left lower waveform row {} empty!",
                    style,
                    deep_y
                );
            }
        }
    }

    // Verify v / Shift+V cycling wraps cleanly around all 6 styles
    state.editor.timeline_style = start_style;
    for _ in 0..TimelineVisualStyle::count() {
        state.handle_key(KeyCode::Char('v'));
    }
    assert_eq!(state.editor.timeline_style, start_style);
    state.handle_key(KeyCode::Char('V'));
    assert_eq!(state.editor.timeline_style, start_style.prev());

    // Verify undo/redo invalidates cached buckets cleanly
    let b_before = state.editor.waveform_buckets(40).to_vec();
    assert!(state.editor.apply_trim().is_ok());
    let b_after_trim = state.editor.waveform_buckets(40).to_vec();
    assert_ne!(b_before, b_after_trim);
    assert!(state.editor.undo());
    let b_after_undo = state.editor.waveform_buckets(40).to_vec();
    assert_eq!(b_before, b_after_undo);
}

fn draw_picker(state: &mut DownloaderState, width: u16, height: u16) -> ratatui::buffer::Buffer {
    use ratatui::{backend::TestBackend, Terminal};
    let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
    terminal
        .draw(|f| {
            state.render_lossless_selector_modal(
                f,
                f.area(),
                &crate::ui::theme::ThemePalette::default(),
            );
        })
        .unwrap();
    terminal.backend().buffer().clone()
}

#[test]
fn picker_filtered_rows_and_overlays_after_resize() {
    let mut state = DownloaderState::new();
    state.picker.is_open = true;
    state
        .picker
        .candidates
        .push(make_test_candidate("skip", "Other", "Other.flac"));
    for i in 0..40 {
        state.picker.candidates.push(make_test_candidate(
            &format!("peer{i}"),
            "東京",
            &format!("Song {i:02}.flac"),
        ));
    }
    state.picker.filter_text = "Song".into();
    state.picker.selected_idx = 39;
    state.picker.deep_search_running = true;
    state.picker.deep_search_progress = "東京の音楽".repeat(16);
    let buffer = draw_picker(&mut state, 140, 36);
    let stop = state.hitboxes.picker_stop_search_btn;
    let label: String = (stop.x..stop.right())
        .map(|x| buffer[(x, stop.y)].symbol())
        .collect();
    assert_eq!(label, "[ Stop ]");
    let list = state.hitboxes.picker_list_area;
    let offset = state.picker.list_state.offset();
    assert!(offset > 0);
    let row = state.picker_row_at(list.x, list.y).unwrap();
    assert_eq!(row, offset);
    state.picker.selected_idx = row;
    let actual = state.filtered_lossless_indices()[row];
    assert_eq!(
        state.selected_lossless_info().unwrap().0,
        state.picker.candidates[actual].filename
    );

    state.picker.filter_text = "unmatched".into();
    state.picker.show_swarm_dropdown = true;
    draw_picker(&mut state, 140, 36);
    let old = state.hitboxes.picker_swarm_dropdown_rect;
    draw_picker(&mut state, 54, 18);
    let dropdown = state.hitboxes.picker_swarm_dropdown_rect;
    assert_ne!(old, dropdown);
    assert!(dropdown.width > 0 && dropdown.right() <= 54 && dropdown.bottom() <= 18);
    assert_eq!(state.picker.list_state.selected(), None);
    let list = state.hitboxes.picker_list_area;
    assert_eq!(state.picker_row_at(list.x, list.y), None);
    state.picker.show_swarm_dropdown = false;
    state.picker.show_manual_entry_modal = true;
    draw_picker(&mut state, 80, 24);
    assert_eq!(state.hitboxes.picker_swarm_dropdown_rect.width, 0);
    assert!(state.hitboxes.manual_fields[0].width > 0);
}

#[test]
fn picker_filtered_track_opens_matching_album_and_rows() {
    let mut state = DownloaderState::new();
    state.picker.is_open = true;
    for peer in ["alpha", "beta"] {
        state
            .picker
            .candidates
            .push(make_test_candidate(peer, "Album", "01 Song.flac"));
        for track in 1..=3 {
            state
                .picker
                .all_peer_files
                .push(crate::harvest::slskd::SlskdFileResult {
                    username: peer.into(),
                    filename: format!("Album/{track:02} Song.flac"),
                    size: 30_000_000,
                    bitrate: Some(950),
                    sample_rate: Some(44100),
                    bit_depth: Some(16),
                    upload_speed: None,
                    queue_length: 0,
                    probed_verdict: None,
                });
        }
    }
    state.picker.filter_text = "beta".into();
    assert!(state.jump_to_matching_album_for_selected_track());
    let buffer = draw_picker(&mut state, 140, 36);
    assert_eq!(state.selected_lossless_info().unwrap().1, "beta");
    assert_eq!(state.hitboxes.picker_album_track_rows.len(), 3);
    for (index, &(rect, _)) in state.hitboxes.picker_album_track_rows.iter().enumerate() {
        assert_eq!(state.picker_album_track_at(rect.x, rect.y), Some(index));
        assert!((rect.x..rect.right()).any(|x| buffer[(x, rect.y)].symbol() != " "));
    }
    state.picker.download_entire_album = false;
    draw_picker(&mut state, 60, 20);
    assert!(state.hitboxes.picker_album_track_rows.is_empty());
}

#[test]
fn editor_cancel_export_preserves_buffer_and_merge_order() {
    let mut state = DownloaderState::new();
    state.active_tab = DownloaderTab::Editor;
    state
        .editor
        .load_buffer(None, "Song".into(), vec![[0.5; 2]; 128], 8000.0);
    for name in ["B", "A"] {
        state
            .editor
            .add_to_merge_queue(name.into(), name.into(), 1.0);
    }
    state.open_export_modal_for_context();
    assert!(state.export_modal.is_open);
    state.handle_key(KeyCode::Esc);
    assert!(!state.export_modal.is_open);
    assert_eq!(state.status_message, "Export cancelled.");
    assert_eq!(state.editor.samples.len(), 128);
    assert_eq!(state.editor.merge_queue[0].title, "B");
    assert_eq!(state.editor.merge_queue[1].title, "A");
}

#[test]
fn failover_skips_used_blocked_and_busy_peers_in_order() {
    use super::worker::policy::select_failover_candidate;
    let mut peers = ["used", "blocked", "busy", "ready"]
        .map(|name| make_test_candidate(name, "Album", "Song.flac"));
    peers[2].in_queue = 1;
    let attempted = vec!["used".to_string()];
    let choose = |idle| {
        select_failover_candidate(&peers, &attempted, idle, |name| name == "blocked")
            .unwrap()
            .username
            .as_str()
    };
    assert_eq!(choose(true), "ready");
    assert_eq!(choose(false), "busy");
}

#[tokio::test]
async fn picker_empty_filter_enter_offers_and_clears_filter_and_album_refine_keeps_scope() {
    let mut state = DownloaderState::new();
    state.picker.is_open = true;
    state
        .picker
        .candidates
        .push(make_test_candidate("peer1", "Album", "01 - Push.flac"));
    state.picker.pending_job_id = Some(1);
    state.queue.push(queue_job(1, JobPhase::Choosing(1)));

    // 1. Filter to 0 matches while typing -> Enter exits typing mode and offers Clear filter
    state.handle_key(KeyCode::Char('/'));
    for ch in "no_match".chars() {
        state.handle_key(KeyCode::Char(ch));
    }
    assert!(state.picker.is_filtering);
    assert!(state.filtered_lossless_indices().is_empty());

    state.handle_key(KeyCode::Enter);
    assert!(!state.picker.is_filtering);
    assert!(state.status_message.to_lowercase().contains("clear filter"));

    // Pressing Enter again on the empty filtered view clears the filter and restores results
    state.handle_key(KeyCode::Enter);
    assert!(state.picker.filter_text.is_empty());
    assert_eq!(state.filtered_lossless_indices().len(), 1);
    state.close_picker();

    // 2. Album zero-result query override pre-fills clean query (never `[ALBUM] `) and keeps Album scope
    let req = DownloadRequest::from_fields("Radiohead", "", "In Rainbows");
    assert_eq!(req.label(), "[ALBUM] Radiohead - In Rainbows");
    state.queue.push(DownloadJob {
        search: super::types::JobSearch {
            query: req.target.query(),
            ..Default::default()
        },
        id: 2,
        request: req,
        attempt: 1,
        resolved: None,
        selected_file: None,
        display_name: "[ALBUM] Radiohead - In Rainbows".into(),
        output_path: None,
        quality: Mp3Quality::FlacLossless,
        policy: AcquisitionPolicy::LosslessOnly,
        phase: JobPhase::AwaitingSelection(vec![], vec![]),
        progress: 25.0,
        speed: "No results".into(),
        eta: "--:--".into(),
        spectral_verdict: None,
    });
    state.open_job(2);
    assert!(state.show_query_override_modal);
    assert_eq!(state.query_override_input, "Radiohead In Rainbows");
    state.query_override_input = "Radiohead - In Rainbows Disk 2".into();
    state.handle_key(KeyCode::Enter);
    let refined = state.queue.job(2).unwrap();
    assert_eq!(refined.target().scope, DownloadScope::Album);
    assert_eq!(
        refined.display_name,
        "[ALBUM] Radiohead - In Rainbows Disk 2"
    );

    // 3. Ultra-narrow viewport rendering of modals and queue never panics
    state.seed_expansion.is_open = true;
    state.seed_expansion.job_id = Some(2);
    state.seed_expansion.found_count = 3;
    for (w, h) in [(16u16, 8u16), (24u16, 10u16)] {
        let mut terminal =
            ratatui::Terminal::new(ratatui::backend::TestBackend::new(w, h)).unwrap();
        terminal
            .draw(|f| state.render(f, f.area(), &crate::ui::theme::ThemePalette::default()))
            .unwrap();
    }
    state.seed_expansion.close_and_clear();
    state.details_job_id = Some(2);
    for (w, h) in [(16u16, 8u16), (24u16, 10u16)] {
        let mut terminal =
            ratatui::Terminal::new(ratatui::backend::TestBackend::new(w, h)).unwrap();
        terminal
            .draw(|f| state.render(f, f.area(), &crate::ui::theme::ThemePalette::default()))
            .unwrap();
    }
}

#[tokio::test]
async fn downloader_reopen_is_local_and_confirmation_queues_once() {
    use crate::harvest::soulseek::tests::{temp_guard, MockSoulseekBackend};
    use crate::harvest::soulseek::{SoulseekBackendKind, SoulseekOrchestrator};
    use std::sync::{Arc, Mutex};
    use std::time::Duration;

    let log = Arc::new(Mutex::new(Vec::new()));
    let native = MockSoulseekBackend::new(SoulseekBackendKind::Native, log.clone());
    let slskd = MockSoulseekBackend::new(SoulseekBackendKind::Slskd, log.clone());
    let mut state = DownloaderState::new();
    state.soulseek = Arc::new(SoulseekOrchestrator::with_backends(
        native.clone(),
        slskd,
        temp_guard("queue_reopen"),
        Duration::ZERO,
    ));
    let candidate = NicotineCandidate {
        username: "peer".into(),
        filename: "album/push.flac".into(),
        size_bytes: 30_000_000,
        bitrate_kbps: Some(1411),
        sample_rate: Some(44100),
        bit_depth: Some(16),
        speed_kbps: Some(500.0),
        in_queue: 0,
        score: 90.0,
        probed_verdict: None,
    };
    state.queue.push(DownloadJob {
        id: 1,
        search: Default::default(),
        request: DownloadRequest::from_text("jane remover - push"),
        attempt: 1,
        resolved: None,
        selected_file: None,
        display_name: "jane remover - push".into(),
        output_path: None,
        quality: Mp3Quality::FlacLossless,
        policy: AcquisitionPolicy::LosslessOnly,
        phase: JobPhase::AwaitingSelection(vec![candidate], vec![]),
        progress: 25.0,
        speed: "Select".into(),
        eta: "--:--".into(),
        spectral_verdict: None,
    });
    state.handle_key(KeyCode::Enter);
    state.handle_key(KeyCode::Char('u'));
    for _ in 0..3 {
        state.handle_key(KeyCode::Esc);
        state.handle_key(KeyCode::Enter);
        assert_eq!(state.picker.pending_job_id, Some(1));
    }
    tokio::task::yield_now().await;
    assert!(log.lock().unwrap().is_empty());
    assert!(native.queued_filenames.lock().unwrap().is_empty());
    state.confirm_lossless_selection();
    state.confirm_lossless_selection();
    assert_eq!(state.queue.jobs[0].phase, JobPhase::Queued);
    tokio::task::yield_now().await;
    assert_eq!(native.queued_filenames.lock().unwrap().len(), 1);
    assert!(log.lock().unwrap().is_empty());
}

#[test]
fn test_deep_swarm_queries_preserve_artist_and_picker_displays_artist_column() {
    let queries = build_deep_swarm_queries("Jane Remover", "Push", "", 8);
    assert_eq!(queries.len(), 8);
    assert!(
        queries
            .iter()
            .all(|q| q.to_lowercase().contains("jane remover")),
        "Every swarm query must preserve the artist when specified: {queries:?}"
    );

    let mut state = DownloaderState::new();
    state.picker.is_open = true;
    state.picker.target_artist = "Jane Remover".into();
    state.picker.target_title = "Push".into();
    state.picker.candidates = vec![NicotineCandidate {
        username: "indie_peer".into(),
        filename: r"@@music\Jane Remover\2026 - Push\01 - Push.flac".into(),
        size_bytes: 31_900_000,
        bitrate_kbps: Some(1411),
        sample_rate: Some(44100),
        bit_depth: Some(16),
        speed_kbps: Some(415.0),
        in_queue: 0,
        score: 120.0,
        probed_verdict: None,
    }];
    state.picker.selected_idx = 0;
    state.picker.list_state.select(Some(0));

    let buf = draw_picker(&mut state, 140, 32);
    let mut rendered = String::new();
    for y in 0..buf.area.height {
        for x in 0..buf.area.width {
            rendered.push_str(buf[(x, y)].symbol());
        }
        rendered.push('\n');
    }
    assert!(
        rendered.contains("Artist / Folder"),
        "Picker table must include Artist / Folder column:\n{rendered}"
    );
    assert!(
        rendered.contains("Jane Remover"),
        "Picker must display inferred artist name:\n{rendered}"
    );
    assert!(
        rendered.contains("Folder  :") && rendered.contains("File    :"),
        "Track Details must display Folder and File lines:\n{rendered}"
    );
}
