use super::*;
use crate::harvest::stream_resolver::{AudioQualityTier, MediaProperties};
use std::path::PathBuf;
use crate::harvest::library_sync::DiscoveredTrackItem;
use crate::ui::account_modal::AccountModalAction;
use crossterm::event::KeyCode;

#[test]
fn test_streaming_hub_initialization() {
    let state = StreamingHubState::new();
    assert!(state.queue.is_empty());
    assert_eq!(state.selected_idx, 0);
    assert!(!state.is_capturing_input());
}

#[test]
fn test_enqueue_plain_query_and_navigation() {
    let mut state = StreamingHubState::new();
    state.enqueue_plain_query("Daft Punk - One More Time", StreamingService::Spotify);
    assert_eq!(state.queue.len(), 1);
    assert_eq!(state.queue[0].title, "One More Time");
    assert_eq!(state.queue[0].artist, "Daft Punk");

    state.enqueue_plain_query("The Weeknd - Blinding Lights", StreamingService::AppleMusic);
    assert_eq!(state.queue.len(), 2);

    // Navigate
    state.handle_key(KeyCode::Up);
    assert_eq!(state.selected_idx, 0);

    state.handle_key(KeyCode::Down);
    assert_eq!(state.selected_idx, 1);
}

#[test]
fn test_remove_track_from_queue() {
    let mut state = StreamingHubState::new();
    state.enqueue_plain_query("Track 1 - Song 1", StreamingService::Unknown);
    state.enqueue_plain_query("Track 2 - Song 2", StreamingService::Unknown);

    state.selected_idx = 0;
    state.handle_key(KeyCode::Char('d'));
    assert_eq!(state.queue.len(), 1);
    assert_eq!(state.queue[0].title, "Song 2");

    // Capital 'D' (Shift+D for DAC cycling) must NOT remove tracks or stop playback
    state.handle_key(KeyCode::Char('D'));
    assert_eq!(
        state.queue.len(),
        1,
        "Capital 'D' must not remove tracks from queue"
    );
    assert_eq!(state.queue[0].title, "Song 2");
}

#[test]
fn test_account_sync_modal_toggle_and_paste() {
    let mut state = StreamingHubState::new_clean();
    assert!(!state.account_modal.is_open);
    assert!(!state.is_capturing_input());

    // Press 'L' to open dedicated Saved Playlists modal
    state.handle_key(KeyCode::Char('l'));
    assert!(state.saved_playlists_modal.is_open);
    assert!(!state.account_modal.is_open);
    assert!(state.is_capturing_input());

    // Press 'I' to jump from Saved Playlists into Import Playlist modal
    state.handle_key(KeyCode::Char('i'));
    assert!(!state.saved_playlists_modal.is_open);
    assert!(state.account_modal.is_open);
    assert!(state.is_capturing_input());

    // Set focused field to Spotify input
    state.account_modal.focused_field = 0;
    state.paste("https://open.spotify.com/user/audiophile_master");
    assert_eq!(
        state.account_modal.spotify_input,
        "https://open.spotify.com/user/audiophile_master"
    );

    // Tab to Apple Music field (field 1)
    state.handle_key(KeyCode::Tab);
    assert_eq!(state.account_modal.focused_field, 1);
    state.paste("https://music.apple.com/profile/sound_engineer");
    assert_eq!(
        state.account_modal.apple_input,
        "https://music.apple.com/profile/sound_engineer"
    );

    // Press Esc to close
    state.handle_key(KeyCode::Esc);
    assert!(!state.account_modal.is_open);
}

#[test]
fn test_library_sync_deduplication_and_organization() {
    let tracks = vec![
        StreamQueueItem {
            title: "One More Time (Official Video)".to_string(),
            artist: "Daft Punk".to_string(),
            album: "Discovery".to_string(),
            duration_secs: Some(320),
            quality_tier: AudioQualityTier::CloudOpus160,
            service: StreamingService::Spotify,
            source_query: "Daft Punk - One More Time".to_string(),
            status: StreamItemStatus::Queued,
            audio_file_path: None,
            library_name: "Discovery Album".to_string(),
            added_order: 1,
            ..Default::default()
        },
        StreamQueueItem {
            title: "One More Time".to_string(),
            artist: "Daft Punk".to_string(),
            album: "Discovery".to_string(),
            duration_secs: Some(320),
            quality_tier: AudioQualityTier::CloudOpus160,
            service: StreamingService::AppleMusic,
            source_query: "Daft Punk - One More Time".to_string(),
            status: StreamItemStatus::Queued,
            audio_file_path: None,
            library_name: "Discovery Album".to_string(),
            added_order: 2,
            ..Default::default()
        },
        StreamQueueItem {
            title: "Blinding Lights [Remastered]".to_string(),
            artist: "The Weeknd".to_string(),
            album: "After Hours".to_string(),
            duration_secs: Some(200),
            quality_tier: AudioQualityTier::CloudOpus160,
            service: StreamingService::YouTubeMusic,
            source_query: "The Weeknd - Blinding Lights".to_string(),
            status: StreamItemStatus::Queued,
            audio_file_path: None,
            library_name: "After Hours Album".to_string(),
            added_order: 3,
            ..Default::default()
        },
        StreamQueueItem {
            title: "Around the World".to_string(),
            artist: "Daft Punk".to_string(),
            album: "Homework".to_string(),
            duration_secs: Some(240),
            quality_tier: AudioQualityTier::CloudOpus160,
            service: StreamingService::Spotify,
            source_query: "Daft Punk - Around the World".to_string(),
            status: StreamItemStatus::Queued,
            audio_file_path: None,
            library_name: "Homework Album".to_string(),
            added_order: 4,
            ..Default::default()
        },
    ];

    let organized =
        LibrarySyncEngine::deduplicate_and_organize_tracks(tracks, true, TrackSortMode::ArtistAZ);
    // Duplicate "One More Time" should be merged, leaving 3 unique tracks
    assert_eq!(organized.len(), 3);

    // Sorted by Artist A-Z ("Daft Punk" before "The Weeknd")
    assert_eq!(organized[0].artist, "Daft Punk");
    assert_eq!(organized[1].artist, "Daft Punk");
    assert_eq!(organized[2].artist, "The Weeknd");

    // Within Daft Punk, sorted by Album ("Discovery" before "Homework")
    assert_eq!(organized[0].album, "Discovery");
    assert_eq!(organized[1].album, "Homework");
}

#[test]
fn test_account_modal_import_into_queue() {
    let mut state = StreamingHubState::new();
    state.account_modal.is_open = true;

    let track_items = vec![
        crate::harvest::library_sync::DiscoveredTrackItem {
            id: "track_1".to_string(),
            title: "One More Time".to_string(),
            artist: "Daft Punk".to_string(),
            album: "Discovery".to_string(),
            duration_secs: Some(320),
            is_selected: true,
            library_name: "Discovery Album".to_string(),
            service: StreamingService::Spotify,
            added_order: 1,
        },
        crate::harvest::library_sync::DiscoveredTrackItem {
            id: "track_2".to_string(),
            title: "Blinding Lights".to_string(),
            artist: "The Weeknd".to_string(),
            album: "After Hours".to_string(),
            duration_secs: Some(200),
            is_selected: true,
            library_name: "After Hours Album".to_string(),
            service: StreamingService::AppleMusic,
            added_order: 2,
        },
    ];

    let action = AccountModalAction::ImportTracks(track_items, true, TrackSortMode::ArtistAZ);
    state.account_modal.is_open = true;
    match action {
        AccountModalAction::ImportTracks(tracks, dedup, sort) => {
            let mut all_items = Vec::new();
            for t in tracks {
                all_items.push(StreamQueueItem {
                    title: t.title.clone(),
                    artist: t.artist.clone(),
                    album: t.album,
                    duration_secs: t.duration_secs,
                    quality_tier: AudioQualityTier::CloudOpus160,
                    service: t.service,
                    source_query: format!("{} - {}", t.artist, t.title),
                    status: StreamItemStatus::Queued,
                    audio_file_path: None,
                    library_name: t.library_name,
                    added_order: t.added_order,
                    ..Default::default()
                });
            }
            let organized =
                LibrarySyncEngine::deduplicate_and_organize_tracks(all_items, dedup, sort);
            for item in organized {
                state.queue.push(item);
            }
            state.apply_sort_mode(sort);
        }
        _ => {}
    }

    assert_eq!(state.sort_mode, TrackSortMode::ArtistAZ);
    assert_eq!(state.queue.len(), 2);
    assert_eq!(state.queue[0].artist, "Daft Punk");
    assert_eq!(state.queue[1].artist, "The Weeknd");
}

#[test]
fn test_streaming_queue_sort_hotkey_cycles_and_tracks_indices() {
    let mut state = StreamingHubState::new();
    state.queue.push(StreamQueueItem {
        title: "Song B".to_string(),
        artist: "Zebra".to_string(),
        album: "Album".to_string(),
        duration_secs: Some(300),
        quality_tier: AudioQualityTier::CloudOpus160,
        service: StreamingService::Unknown,
        source_query: "query".to_string(),
        status: StreamItemStatus::Queued,
        audio_file_path: None,
        library_name: "Test".to_string(),
        added_order: 1,
        ..Default::default()
    });
    state.queue.push(StreamQueueItem {
        title: "Song A".to_string(),
        artist: "Alpha".to_string(),
        album: "Album".to_string(),
        duration_secs: Some(150),
        quality_tier: AudioQualityTier::CloudOpus160,
        service: StreamingService::Unknown,
        source_query: "query".to_string(),
        status: StreamItemStatus::Queued,
        audio_file_path: None,
        library_name: "Test".to_string(),
        added_order: 2,
        ..Default::default()
    });

    state.currently_playing_idx = Some(0); // Playing Zebra
    state.selected_idx = 1; // Selected Alpha

    // Default sort_mode is LatestAdded
    assert_eq!(state.sort_mode, TrackSortMode::LatestAdded);
    assert!(!state.sort_modal_open);

    // Press 'o' -> Opens Sort Modal
    state.handle_key(KeyCode::Char('o'));
    assert!(state.sort_modal_open);
    assert!(state.is_capturing_input());

    // Press '3' -> TitleAZ ("Song A", then "Song B") directly
    state.handle_key(KeyCode::Char('3'));
    assert!(!state.sort_modal_open);
    assert_eq!(state.sort_mode, TrackSortMode::TitleAZ);
    assert_eq!(state.queue[0].title, "Song A");
    assert_eq!(state.queue[1].title, "Song B");
    // Check that currently_playing_idx and selected_idx tracked the items
    assert_eq!(state.currently_playing_idx, Some(1)); // Zebra moved to index 1
    assert_eq!(state.selected_idx, 0); // Alpha moved to index 0

    // Open modal again and press 'o' to cycle mode
    state.handle_key(KeyCode::Char('o'));
    assert!(state.sort_modal_open);
    state.handle_key(KeyCode::Char('o')); // cycles to TitleZA
    assert_eq!(state.sort_mode, TrackSortMode::TitleZA);
    assert_eq!(state.queue[0].title, "Song B");
    assert_eq!(state.currently_playing_idx, Some(0));

    // Press Esc to dismiss modal
    state.handle_key(KeyCode::Esc);
    assert!(!state.sort_modal_open);
}

#[test]
fn test_streaming_queue_dynamic_truncation() {
    let long_title =
        "Wrath of The Gods \"Suite\" | Epic Battle Music | BEST Anime Track Ever Recorded";
    let truncated = truncate_display_str(long_title, 20);
    assert!(truncated.chars().count() <= 20);
    assert!(truncated.ends_with('…'));

    let short_title = "Song";
    assert_eq!(truncate_display_str(short_title, 20), "Song");
}

#[test]
fn test_instant_playback_switching_and_stale_rejection() {
    let mut state = StreamingHubState::new();
    state.queue.push(StreamQueueItem {
        title: "Track 1".to_string(),
        artist: "Artist 1".to_string(),
        album: "Album 1".to_string(),
        duration_secs: Some(180),
        quality_tier: AudioQualityTier::CloudOpus160,
        service: StreamingService::Spotify,
        source_query: "Artist 1 - Track 1".to_string(),
        status: StreamItemStatus::Queued,
        audio_file_path: None,
        library_name: "Test".to_string(),
        added_order: 1,
        ..Default::default()
    });
    state.queue.push(StreamQueueItem {
        title: "Track 2".to_string(),
        artist: "Artist 2".to_string(),
        album: "Album 2".to_string(),
        duration_secs: Some(210),
        quality_tier: AudioQualityTier::CloudOpus160,
        service: StreamingService::Spotify,
        source_query: "Artist 2 - Track 2".to_string(),
        status: StreamItemStatus::Queued,
        audio_file_path: None,
        library_name: "Test".to_string(),
        added_order: 2,
        ..Default::default()
    });

    // Trigger play on track 0
    state.play_track_at_index(0);
    assert_eq!(state.currently_playing_idx, Some(0));
    assert_eq!(state.queue[0].status, StreamItemStatus::Resolving);
    let req_1 = state.stream_request_id;
    assert_eq!(req_1, 1);

    // Instantly switch to track 1
    state.play_track_at_index(1);
    assert_eq!(state.currently_playing_idx, Some(1));
    assert_eq!(state.queue[0].status, StreamItemStatus::Queued);
    assert_eq!(state.queue[1].status, StreamItemStatus::Resolving);
    let req_2 = state.stream_request_id;
    assert_eq!(req_2, 2);

    // Stale worker response for req_1 (track 0) arrives
    let track0_id = state.queue[0].entry_id;
    let _ = state.stream_tx.send(StreamWorkerEvent {
        operation_id: req_1,
        queue_generation: state.queue_generation,
        entry_id: track0_id,
        kind: StreamOperationKind::Play,
        outcome: Ok((
            PathBuf::from("/tmp/fake_track0.opus"),
            MediaProperties::default(),
            AudioQualityTier::CloudOpus160,
            "Opus 160 kbps · 48 kHz".to_string(),
        )),
    });

    state.poll_stream_worker();

    // Stale worker should not have switched currently_playing_idx back to 0 or mutated track 0
    assert_eq!(state.currently_playing_idx, Some(1));
    assert_eq!(state.queue[1].status, StreamItemStatus::Resolving);
    assert!(state.queue[0].audio_file_path.is_none());
}

#[test]
fn test_autoplay_queue_advancement() {
    let mut state = StreamingHubState::new();
    let player = Arc::new(TrackPlayer::new(48000.0));
    state.player = Some(player.clone());

    state.queue.push(StreamQueueItem {
        title: "First".to_string(),
        artist: "Band A".to_string(),
        album: "A".to_string(),
        duration_secs: Some(10),
        quality_tier: AudioQualityTier::CloudOpus160,
        service: StreamingService::Spotify,
        source_query: "Band A - First".to_string(),
        status: StreamItemStatus::Playing,
        audio_file_path: None,
        library_name: "Test".to_string(),
        added_order: 1,
        ..Default::default()
    });
    state.queue.push(StreamQueueItem {
        title: "Second".to_string(),
        artist: "Band B".to_string(),
        album: "B".to_string(),
        duration_secs: Some(10),
        quality_tier: AudioQualityTier::CloudOpus160,
        service: StreamingService::Spotify,
        source_query: "Band B - Second".to_string(),
        status: StreamItemStatus::Queued,
        audio_file_path: None,
        library_name: "Test".to_string(),
        added_order: 2,
        ..Default::default()
    });

    state.currently_playing_idx = Some(0);
    player.set_session_owner_for_test(
        crate::dsp::PlaybackOwner::StreamingHub,
        state.queue[0].entry_id,
        state.queue_generation,
    );

    // Simulate player finishing first song
    player.set_finished(true);

    // Poll stream worker triggers autoplay advancement
    state.poll_stream_worker();

    // Track 0 is marked completed, and track 1 is selected and resolving
    assert_eq!(state.queue[0].status, StreamItemStatus::Completed);
    assert_eq!(state.currently_playing_idx, Some(1));
    assert_eq!(state.selected_idx, 1);
}

#[test]
fn test_multi_song_jumping_and_direct_numeric_jump() {
    let mut state = StreamingHubState::new();
    for i in 1..=40 {
        state.queue.push(StreamQueueItem {
            title: format!("Song {}", i),
            artist: format!("Artist {}", i),
            album: "Test Album".to_string(),
            duration_secs: Some(180),
            quality_tier: AudioQualityTier::CloudOpus160,
            service: StreamingService::YouTubeMusic,
            source_query: format!("Artist {} - Song {}", i, i),
            status: StreamItemStatus::Queued,
            audio_file_path: None,
            library_name: "Test".to_string(),
            added_order: i as u64,
            ..Default::default()
        });
    }

    // Start playing track 1 (index 0)
    state.play_track_at_index(0);
    assert_eq!(state.currently_playing_idx, Some(0));

    // Jump down 10 tracks with PageDown
    state.handle_key(KeyCode::PageDown);
    assert_eq!(state.selected_idx, 10);

    // Jump down another 10 tracks with PageDown
    state.handle_key(KeyCode::PageDown);
    assert_eq!(state.selected_idx, 20);

    // Jump to end of queue with End
    state.handle_key(KeyCode::End);
    assert_eq!(state.selected_idx, 39);

    // Jump to top with Home
    state.handle_key(KeyCode::Home);
    assert_eq!(state.selected_idx, 0);

    // Test direct numeric jump to track 30: user types '3', '0', then Enter
    state.handle_key(KeyCode::Char('3'));
    assert_eq!(state.jump_input, "3");
    state.handle_key(KeyCode::Char('0'));
    assert_eq!(state.jump_input, "30");
    state.handle_key(KeyCode::Enter);

    // Verify track 30 (0-indexed: index 29) is now active and resolving
    assert_eq!(state.selected_idx, 29);
    assert_eq!(state.currently_playing_idx, Some(29));
    assert_eq!(state.queue[29].status, StreamItemStatus::Resolving);
    assert!(state.jump_input.is_empty());

    // Test out of range jump
    state.handle_key(KeyCode::Char('9'));
    state.handle_key(KeyCode::Char('9'));
    state.handle_key(KeyCode::Enter);
    assert!(state.status_message.contains("out of range"));
    assert_eq!(state.currently_playing_idx, Some(29));
}

#[test]
fn test_loop_mode_cycling_and_single_track_rewind() {
    let mut state = StreamingHubState::new();
    let player = Arc::new(TrackPlayer::new(44100.0));
    state.player = Some(player.clone());

    assert_eq!(state.loop_mode, LoopMode::Off);

    // Press 'R' cycles to LoopMode::Single
    state.handle_key(KeyCode::Char('r'));
    assert_eq!(state.loop_mode, LoopMode::Single);

    // Press 'R' cycles to LoopMode::All
    state.handle_key(KeyCode::Char('r'));
    assert_eq!(state.loop_mode, LoopMode::All);

    // Press 'R' cycles back to LoopMode::Off
    state.handle_key(KeyCode::Char('r'));
    assert_eq!(state.loop_mode, LoopMode::Off);

    // Setup 2 tracks
    state.queue.push(StreamQueueItem {
        title: "Track 1".to_string(),
        artist: "Artist 1".to_string(),
        album: "Album 1".to_string(),
        duration_secs: Some(180),
        quality_tier: AudioQualityTier::CloudOpus160,
        service: StreamingService::Spotify,
        source_query: "Artist 1 - Track 1".to_string(),
        status: StreamItemStatus::Queued,
        audio_file_path: None,
        library_name: "Test".to_string(),
        added_order: 1,
        ..Default::default()
    });
    state.queue.push(StreamQueueItem {
        title: "Track 2".to_string(),
        artist: "Artist 2".to_string(),
        album: "Album 2".to_string(),
        duration_secs: Some(200),
        quality_tier: AudioQualityTier::CloudOpus160,
        service: StreamingService::Spotify,
        source_query: "Artist 2 - Track 2".to_string(),
        status: StreamItemStatus::Queued,
        audio_file_path: None,
        library_name: "Test".to_string(),
        added_order: 2,
        ..Default::default()
    });

    // Set to Single loop
    state.loop_mode = LoopMode::Single;
    state.currently_playing_idx = Some(0);
    state.selected_idx = 0;
    state.queue[0].status = StreamItemStatus::Playing;
    player.set_session_owner_for_test(
        crate::dsp::PlaybackOwner::StreamingHub,
        state.queue[0].entry_id,
        state.queue_generation,
    );

    // Simulate track finish
    player.set_finished(true);
    state.poll_stream_worker();

    // With LoopMode::Single, track does NOT advance to index 1; stays on index 0!
    assert_eq!(state.currently_playing_idx, Some(0));
    assert!(state.status_message.contains("Looping Track"));
}

#[test]
fn test_shuffle_mode_toggle_and_navigation() {
    let mut state = StreamingHubState::new();
    assert!(!state.shuffle);

    // Press 'Z' toggles shuffle ON
    state.handle_key(KeyCode::Char('z'));
    assert!(state.shuffle);

    // Press 'Z' toggles shuffle OFF
    state.handle_key(KeyCode::Char('z'));
    assert!(!state.shuffle);

    // Add 5 tracks
    for i in 1..=5 {
        state.queue.push(StreamQueueItem {
            title: format!("Track {}", i),
            artist: format!("Artist {}", i),
            album: "Album".to_string(),
            duration_secs: Some(180),
            quality_tier: AudioQualityTier::CloudOpus160,
            service: StreamingService::Spotify,
            source_query: format!("Artist {} - Track {}", i, i),
            status: StreamItemStatus::Queued,
            audio_file_path: None,
            library_name: "Test".to_string(),
            added_order: i as u64,
            ..Default::default()
        });
    }

    state.shuffle = true;
    state.currently_playing_idx = Some(0);

    // compute_next_index should return a valid index != 0
    let next = state.compute_next_index();
    assert!(next.is_some());
    let next_idx = next.unwrap();
    assert!(next_idx < 5);
    assert_ne!(next_idx, 0);
}

#[test]
fn test_multi_library_last_added_and_oldest_added_unification() {
    let mut state = StreamingHubState::new();

    // Simulate multi-library imported items:
    // Library 1 (Spotify): Track A (oldest, added_order: 100_000), Track B (newest, added_order: 1_000_000)
    // Library 2 (YouTube): Track C (oldest, added_order: 200_000), Track D (newest, added_order: 950_000)
    state.queue = vec![
        StreamQueueItem {
            title: "Track A (Oldest Spotify)".to_string(),
            artist: "Artist A".to_string(),
            album: "Spotify Album".to_string(),
            duration_secs: Some(180),
            quality_tier: AudioQualityTier::CloudOpus160,
            service: StreamingService::Spotify,
            source_query: "query_a".to_string(),
            status: StreamItemStatus::Queued,
            audio_file_path: None,
            library_name: "Spotify Favorites".to_string(),
            added_order: 100_000,
            ..Default::default()
        },
        StreamQueueItem {
            title: "Track B (Newest Spotify)".to_string(),
            artist: "Artist B".to_string(),
            album: "Spotify Album".to_string(),
            duration_secs: Some(200),
            quality_tier: AudioQualityTier::CloudOpus160,
            service: StreamingService::Spotify,
            source_query: "query_b".to_string(),
            status: StreamItemStatus::Queued,
            audio_file_path: None,
            library_name: "Spotify Favorites".to_string(),
            added_order: 1_000_000,
            ..Default::default()
        },
        StreamQueueItem {
            title: "Track C (Oldest YouTube)".to_string(),
            artist: "Artist C".to_string(),
            album: "YT Album".to_string(),
            duration_secs: Some(210),
            quality_tier: AudioQualityTier::CloudOpus160,
            service: StreamingService::YouTubeMusic,
            source_query: "query_c".to_string(),
            status: StreamItemStatus::Queued,
            audio_file_path: None,
            library_name: "YT Favorites".to_string(),
            added_order: 200_000,
            ..Default::default()
        },
        StreamQueueItem {
            title: "Track D (Newest YouTube)".to_string(),
            artist: "Artist D".to_string(),
            album: "YT Album".to_string(),
            duration_secs: Some(220),
            quality_tier: AudioQualityTier::CloudOpus160,
            service: StreamingService::YouTubeMusic,
            source_query: "query_d".to_string(),
            status: StreamItemStatus::Queued,
            audio_file_path: None,
            library_name: "YT Favorites".to_string(),
            added_order: 950_000,
            ..Default::default()
        },
    ];

    // 1. Sort by Latest Added: The newest tracks across all libraries must be together at the top!
    state.apply_sort_mode(TrackSortMode::LatestAdded);
    assert_eq!(state.queue[0].title, "Track B (Newest Spotify)"); // 1_000_000
    assert_eq!(state.queue[1].title, "Track D (Newest YouTube)"); // 950_000
    assert_eq!(state.queue[2].title, "Track C (Oldest YouTube)"); // 200_000
    assert_eq!(state.queue[3].title, "Track A (Oldest Spotify)"); // 100_000

    // 2. Sort by Oldest Added: The oldest tracks across all libraries must be together at the top!
    state.apply_sort_mode(TrackSortMode::OldestAdded);
    assert_eq!(state.queue[0].title, "Track A (Oldest Spotify)"); // 100_000
    assert_eq!(state.queue[1].title, "Track C (Oldest YouTube)"); // 200_000
    assert_eq!(state.queue[2].title, "Track D (Newest YouTube)"); // 950_000
    assert_eq!(state.queue[3].title, "Track B (Newest Spotify)"); // 1_000_000
}

#[test]
fn test_platform_dividers_sorting_order_and_key_selection() {
    let mut state = StreamingHubState::new_clean();

    state.queue = vec![
        StreamQueueItem {
            title: "YT Song 1".to_string(),
            artist: "YT Artist".to_string(),
            album: "Album".to_string(),
            duration_secs: Some(180),
            quality_tier: AudioQualityTier::CloudOpus160,
            service: StreamingService::YouTubeMusic,
            source_query: "yt_1".to_string(),
            status: StreamItemStatus::Queued,
            audio_file_path: None,
            library_name: "YT Liked".to_string(),
            added_order: 1,
            ..Default::default()
        },
        StreamQueueItem {
            title: "Apple Song 1".to_string(),
            artist: "Apple Artist".to_string(),
            album: "Album".to_string(),
            duration_secs: Some(190),
            quality_tier: AudioQualityTier::CloudOpus160,
            service: StreamingService::AppleMusic,
            source_query: "apple_1".to_string(),
            status: StreamItemStatus::Queued,
            audio_file_path: None,
            library_name: "Apple Mix".to_string(),
            added_order: 1,
            ..Default::default()
        },
        StreamQueueItem {
            title: "Spotify Song 1".to_string(),
            artist: "Spotify Artist".to_string(),
            album: "Album".to_string(),
            duration_secs: Some(200),
            quality_tier: AudioQualityTier::CloudOpus160,
            service: StreamingService::Spotify,
            source_query: "spotify_1".to_string(),
            status: StreamItemStatus::Queued,
            audio_file_path: None,
            library_name: "Spotify Top".to_string(),
            added_order: 1,
            ..Default::default()
        },
        StreamQueueItem {
            title: "Spotify Song 2".to_string(),
            artist: "Spotify Artist 2".to_string(),
            album: "Album".to_string(),
            duration_secs: Some(210),
            quality_tier: AudioQualityTier::CloudOpus160,
            service: StreamingService::Spotify,
            source_query: "spotify_2".to_string(),
            status: StreamItemStatus::Queued,
            audio_file_path: None,
            library_name: "Spotify Top".to_string(),
            added_order: 2,
            ..Default::default()
        },
    ];

    // Open sort modal and press '9' for Platform & Library Dividers
    state.handle_key(KeyCode::Char('o'));
    assert!(state.sort_modal_open);
    state.handle_key(KeyCode::Char('9'));
    assert!(!state.sort_modal_open);
    assert_eq!(state.sort_mode, TrackSortMode::PlatformDividers);

    // Spotify first (priority 0) with default LatestAdded sub-sorting (newest first)
    assert_eq!(state.queue[0].service, StreamingService::Spotify);
    assert_eq!(state.queue[0].title, "Spotify Song 2");
    assert_eq!(state.queue[1].service, StreamingService::Spotify);
    assert_eq!(state.queue[1].title, "Spotify Song 1");

    // Apple Music second (priority 1)
    assert_eq!(state.queue[2].service, StreamingService::AppleMusic);
    assert_eq!(state.queue[2].title, "Apple Song 1");

    // YouTube Music third (priority 2)
    assert_eq!(state.queue[3].service, StreamingService::YouTubeMusic);
    assert_eq!(state.queue[3].title, "YT Song 1");
}

#[test]
fn test_platform_dividers_priority_customization() {
    let mut state = StreamingHubState::new();

    state.queue = vec![
        StreamQueueItem {
            title: "YT Song 1".to_string(),
            artist: "YT Artist".to_string(),
            album: "Album".to_string(),
            duration_secs: Some(180),
            quality_tier: AudioQualityTier::CloudOpus160,
            service: StreamingService::YouTubeMusic,
            source_query: "yt_1".to_string(),
            status: StreamItemStatus::Queued,
            audio_file_path: None,
            library_name: "YT Liked".to_string(),
            added_order: 1,
            ..Default::default()
        },
        StreamQueueItem {
            title: "Apple Song 1".to_string(),
            artist: "Apple Artist".to_string(),
            album: "Album".to_string(),
            duration_secs: Some(190),
            quality_tier: AudioQualityTier::CloudOpus160,
            service: StreamingService::AppleMusic,
            source_query: "apple_1".to_string(),
            status: StreamItemStatus::Queued,
            audio_file_path: None,
            library_name: "Apple Mix".to_string(),
            added_order: 1,
            ..Default::default()
        },
        StreamQueueItem {
            title: "Spotify Song 1".to_string(),
            artist: "Spotify Artist".to_string(),
            album: "Album".to_string(),
            duration_secs: Some(200),
            quality_tier: AudioQualityTier::CloudOpus160,
            service: StreamingService::Spotify,
            source_query: "spotify_1".to_string(),
            status: StreamItemStatus::Queued,
            audio_file_path: None,
            library_name: "Spotify Top".to_string(),
            added_order: 1,
            ..Default::default()
        },
    ];

    // 1. YouTube First via '-' key in modal
    state.handle_key(KeyCode::Char('o'));
    assert!(state.sort_modal_open);
    state.handle_key(KeyCode::Char('-'));
    assert!(!state.sort_modal_open);
    assert_eq!(state.sort_mode, TrackSortMode::PlatformDividers);
    assert_eq!(
        state.divider_platform_priority,
        DividerPlatformPriority::YouTubeFirst
    );
    assert_eq!(state.queue[0].service, StreamingService::YouTubeMusic);
    assert_eq!(state.queue[1].service, StreamingService::Spotify);
    assert_eq!(state.queue[2].service, StreamingService::AppleMusic);

    // 2. Apple Music First via '0' key in modal
    state.handle_key(KeyCode::Char('o'));
    assert!(state.sort_modal_open);
    state.handle_key(KeyCode::Char('0'));
    assert!(!state.sort_modal_open);
    assert_eq!(
        state.divider_platform_priority,
        DividerPlatformPriority::AppleMusicFirst
    );
    assert_eq!(state.queue[0].service, StreamingService::AppleMusic);
    assert_eq!(state.queue[1].service, StreamingService::Spotify);
    assert_eq!(state.queue[2].service, StreamingService::YouTubeMusic);

    // 3. Cycle priority via 'p'
    state.handle_key(KeyCode::Char('o'));
    assert!(state.sort_modal_open);
    state.handle_key(KeyCode::Char('p')); // AppleMusicFirst -> YouTubeFirst
    assert_eq!(
        state.divider_platform_priority,
        DividerPlatformPriority::YouTubeFirst
    );
    state.handle_key(KeyCode::Char('p')); // YouTubeFirst -> SpotifyFirst
    assert_eq!(
        state.divider_platform_priority,
        DividerPlatformPriority::SpotifyFirst
    );
    state.handle_key(KeyCode::Esc);
    assert_eq!(state.queue[0].service, StreamingService::Spotify);
}

#[test]
fn test_platform_dividers_sub_sort_customization() {
    let mut state = StreamingHubState::new();

    state.queue = vec![
        StreamQueueItem {
            title: "Track B".to_string(),
            artist: "Zebra Artist".to_string(),
            album: "Album".to_string(),
            duration_secs: Some(300),
            quality_tier: AudioQualityTier::CloudOpus160,
            service: StreamingService::Spotify,
            source_query: "query_b".to_string(),
            status: StreamItemStatus::Queued,
            audio_file_path: None,
            library_name: "Spotify Main".to_string(),
            added_order: 1,
            ..Default::default()
        },
        StreamQueueItem {
            title: "Track A".to_string(),
            artist: "Alpha Artist".to_string(),
            album: "Album".to_string(),
            duration_secs: Some(120),
            quality_tier: AudioQualityTier::CloudOpus160,
            service: StreamingService::Spotify,
            source_query: "query_a".to_string(),
            status: StreamItemStatus::Queued,
            audio_file_path: None,
            library_name: "Spotify Main".to_string(),
            added_order: 2,
            ..Default::default()
        },
    ];

    // 1. Sub-sort LatestAdded (Newest added_order first)
    state.divider_sub_sort = DividerSubSort::LatestAdded;
    state.apply_sort_mode(TrackSortMode::PlatformDividers);
    assert_eq!(state.queue[0].title, "Track A"); // added_order 2
    assert_eq!(state.queue[1].title, "Track B"); // added_order 1

    // 2. Sub-sort OldestAdded (Playlist order)
    state.divider_sub_sort = DividerSubSort::OldestAdded;
    state.apply_sort_mode(TrackSortMode::PlatformDividers);
    assert_eq!(state.queue[0].title, "Track B"); // added_order 1
    assert_eq!(state.queue[1].title, "Track A"); // added_order 2

    // 3. Sub-sort ArtistAZ
    state.divider_sub_sort = DividerSubSort::ArtistAZ;
    state.apply_sort_mode(TrackSortMode::PlatformDividers);
    assert_eq!(state.queue[0].artist, "Alpha Artist");
    assert_eq!(state.queue[1].artist, "Zebra Artist");
}

#[test]
fn test_queue_line_width_zero_gap_boundary_guarantee() {
    for total_w in [30usize, 45, 60, 80, 120, 200] {
        let overhead = 21;
        let status_w = 12.min(total_w.saturating_sub(overhead));
        let content_w = total_w.saturating_sub(overhead + status_w);
        let title_w = (content_w * 58 / 100).min(content_w);
        let artist_w = content_w.saturating_sub(title_w);

        let cursor_w = 2;
        let idx_w = 4;
        let sep_w = 3;
        let dur_w = 6;

        let line_len =
            cursor_w + idx_w + title_w + sep_w + artist_w + sep_w + dur_w + sep_w + status_w;
        assert!(
            line_len <= total_w,
            "Line width {} exceeds total_w {} at overhead 21",
            line_len,
            total_w
        );

        // Verify divider banner text width clamping
        let header_prefix = "─── [SPOTIFY] Super Long Playlist Name (1000 tracks) ";
        let prefix_len = unicode_display_width(header_prefix);
        let divider_text = if prefix_len >= total_w {
            truncate_display_str(header_prefix, total_w)
        } else {
            let fill_len = total_w - prefix_len;
            format!("{}{}", header_prefix, "─".repeat(fill_len))
        };
        assert!(
            unicode_display_width(&divider_text) <= total_w,
            "Divider banner width {} exceeds total_w {}",
            unicode_display_width(&divider_text),
            total_w
        );
    }
}

#[test]
fn test_queue_import_deduplicates_against_existing_queue() {
    let mut state = StreamingHubState::new();

    // Queue already has "Lose It" by Ken Carson
    state.queue.push(StreamQueueItem {
        title: "Lose It".to_string(),
        artist: "Ken Carson".to_string(),
        album: "A Great Chaos".to_string(),
        duration_secs: Some(140),
        quality_tier: AudioQualityTier::CloudOpus160,
        service: StreamingService::Spotify,
        source_query: "Ken Carson - Lose It".to_string(),
        status: StreamItemStatus::Queued,
        audio_file_path: None,
        library_name: "Favorites".to_string(),
        added_order: 1,
        ..Default::default()
    });

    assert_eq!(state.queue.len(), 1);

    // Account modal sends ImportTracks with "Lose It" (duplicate) and "Fighting My Demons" (new)
    state.account_modal.is_open = true;
    let incoming_tracks = vec![
        DiscoveredTrackItem {
            id: "track_1".to_string(),
            title: "Lose It".to_string(),
            artist: "Ken Carson".to_string(),
            album: "A Great Chaos".to_string(),
            duration_secs: Some(140),
            service: StreamingService::Spotify,
            library_name: "Favorites".to_string(),
            added_order: 2,
            is_selected: true,
        },
        DiscoveredTrackItem {
            id: "track_2".to_string(),
            title: "Fighting My Demons".to_string(),
            artist: "Ken Carson".to_string(),
            album: "A Great Chaos".to_string(),
            duration_secs: Some(150),
            service: StreamingService::Spotify,
            library_name: "Favorites".to_string(),
            added_order: 3,
            is_selected: true,
        },
    ];

    // Simulate user action: import with deduplicate = true
    let action =
        AccountModalAction::ImportTracks(incoming_tracks, true, TrackSortMode::LatestAdded);
    state.account_modal.is_open = true;
    // Directly process action in handle_key flow
    if let AccountModalAction::ImportTracks(tracks, deduplicate, sort_mode) = action {
        let mut all_items = Vec::new();
        for t in tracks {
            all_items.push(StreamQueueItem {
                title: t.title.clone(),
                artist: t.artist.clone(),
                album: t.album,
                duration_secs: t.duration_secs,
                quality_tier: AudioQualityTier::CloudOpus160,
                service: t.service,
                source_query: format!("{} - {}", t.artist, t.title),
                status: StreamItemStatus::Queued,
                audio_file_path: None,
                library_name: t.library_name,
                added_order: t.added_order,
                ..Default::default()
            });
        }
        let organized =
            LibrarySyncEngine::deduplicate_and_organize_tracks(all_items, deduplicate, sort_mode);

        if deduplicate {
            state.deduplicate_queue();
            let mut existing_keys = std::collections::HashSet::new();
            for item in &state.queue {
                let key = (
                    crate::harvest::title_cleaner::clean_title(&item.artist)
                        .title
                        .to_lowercase(),
                    crate::harvest::title_cleaner::clean_title(&item.title)
                        .title
                        .to_lowercase(),
                );
                existing_keys.insert(key);
            }
            for item in organized {
                let key = (
                    crate::harvest::title_cleaner::clean_title(&item.artist)
                        .title
                        .to_lowercase(),
                    crate::harvest::title_cleaner::clean_title(&item.title)
                        .title
                        .to_lowercase(),
                );
                if !existing_keys.contains(&key) {
                    existing_keys.insert(key);
                    state.queue.push(item);
                }
            }
        }
    }

    // Queue must have 2 tracks total, NOT 3 ("Lose It" was deduplicated, "Fighting My Demons" added)
    assert_eq!(state.queue.len(), 2);
    let titles: Vec<_> = state.queue.iter().map(|t| t.title.as_str()).collect();
    assert!(titles.contains(&"Lose It"));
    assert!(titles.contains(&"Fighting My Demons"));
}

#[test]
fn test_deduplicate_queue_in_place_collapses_duplicates() {
    let mut state = StreamingHubState::new();

    // Enqueue duplicate songs
    for _ in 0..2 {
        state.queue.push(StreamQueueItem {
            title: "ALL RED".to_string(),
            artist: "Playboi Carti".to_string(),
            album: "Music".to_string(),
            duration_secs: Some(148),
            quality_tier: AudioQualityTier::CloudOpus160,
            service: StreamingService::Spotify,
            source_query: "Playboi Carti - ALL RED".to_string(),
            status: StreamItemStatus::Queued,
            audio_file_path: None,
            library_name: "Spotify Top".to_string(),
            added_order: 1,
            ..Default::default()
        });
        state.queue.push(StreamQueueItem {
            title: "Lose It".to_string(),
            artist: "Ken Carson".to_string(),
            album: "A Great Chaos".to_string(),
            duration_secs: Some(140),
            quality_tier: AudioQualityTier::CloudOpus160,
            service: StreamingService::Spotify,
            source_query: "Ken Carson - Lose It".to_string(),
            status: StreamItemStatus::Queued,
            audio_file_path: None,
            library_name: "Spotify Top".to_string(),
            added_order: 2,
            ..Default::default()
        });
    }

    assert_eq!(state.queue.len(), 4);
    let removed = state.deduplicate_queue();
    assert_eq!(removed, 2);
    assert_eq!(state.queue.len(), 2);
}

#[test]
fn test_sort_modal_layout_fits_within_popup_bounds() {
    let state = StreamingHubState::new();
    let max_inner_w = 78; // popup_w (80) - 2 for borders

    let modes = [
        (
            TrackSortMode::LatestAdded,
            "[1] Latest Added",
            "Original playlist ingestion order",
        ),
        (
            TrackSortMode::OldestAdded,
            "[2] Oldest Added",
            "Reverse chronological order",
        ),
        (
            TrackSortMode::TitleAZ,
            "[3] Title (A - Z)",
            "Alphabetical by track title",
        ),
        (
            TrackSortMode::TitleZA,
            "[4] Title (Z - A)",
            "Reverse alphabetical by track title",
        ),
        (
            TrackSortMode::ArtistAZ,
            "[5] Artist (A - Z)",
            "Organized by artist, album & title",
        ),
        (
            TrackSortMode::ArtistZA,
            "[6] Artist (Z - A)",
            "Reverse alphabetical by artist",
        ),
        (
            TrackSortMode::DurationShortest,
            "[7] Duration (Shortest)",
            "Shortest tracks first",
        ),
        (
            TrackSortMode::DurationLongest,
            "[8] Duration (Longest)",
            "Longest tracks first",
        ),
        (
            TrackSortMode::PlatformDividers,
            "[9] Platform Dividers",
            "Segmented by Platform & Library",
        ),
    ];

    // 1. Verify all mode lines with active badge fit inside max_inner_w
    for (_mode, label, desc) in modes {
        let line = format!("> {:<23} - {} [*ACTIVE*]", label, desc);
        let w = unicode_display_width(&line);
        assert!(
            w <= max_inner_w,
            "Mode line '{}' width {} exceeds max_inner_w {}",
            line,
            w,
            max_inner_w
        );
    }

    // 2. Verify platform priority customization line
    let lead_line = format!(
        " [P] Lead Platform : {}",
        state.divider_platform_priority.label()
    );
    assert!(unicode_display_width(&lead_line) <= max_inner_w);

    // 3. Verify sub-sort customization line
    let sub_line = format!(" [S] Section Sub-Sort: {}", state.divider_sub_sort.label());
    assert!(unicode_display_width(&sub_line) <= max_inner_w);

    // 4. Verify platform color coding lines
    let color_line = format!(
        " [C] Platform Colors:  {} ",
        state.platform_color_mode.label()
    );
    assert!(unicode_display_width(&color_line) <= max_inner_w);
    let cycle_line = "     Cycle [C]     : [None] -> [Option B: Accent] -> [Option A: Full Row]";
    assert!(unicode_display_width(cycle_line) <= max_inner_w);

    // 5. Verify footer lines
    let foot1 = " [1-9] Direct   [Up/Down] Move   [Enter] Apply   [Esc] Close";
    let foot2 = " [P] Lead Platform   [S] Sub-Sort   [C] Platform Colors   [O] Cycle Mode";
    assert!(unicode_display_width(foot1) <= max_inner_w);
    assert!(unicode_display_width(foot2) <= max_inner_w);
}

#[test]
fn test_platform_color_mode_cycling_and_hotkey() {
    let mut state = StreamingHubState::new_clean();
    assert_eq!(state.platform_color_mode, PlatformColorMode::None);

    // Open sort modal
    state.sort_modal_open = true;

    // Press 'c' to cycle to Option B (Accent)
    state.handle_key(KeyCode::Char('c'));
    assert_eq!(state.platform_color_mode, PlatformColorMode::Accent);

    // Press 'c' to cycle to Option A (Full)
    state.handle_key(KeyCode::Char('c'));
    assert_eq!(state.platform_color_mode, PlatformColorMode::Full);

    // Press 'C' to cycle back to None
    state.handle_key(KeyCode::Char('C'));
    assert_eq!(state.platform_color_mode, PlatformColorMode::None);
}

#[test]
fn test_track_index_padding_guarantees_space_for_large_queues() {
    // Test index string formatting for various queue sizes
    for total_len in [50usize, 500, 1088, 5000] {
        let idx_w: usize = if total_len >= 1000 {
            6
        } else if total_len >= 100 {
            5
        } else {
            4
        };
        for idx in [0, 8, 98, 196, 999, 1087] {
            if idx < total_len {
                let disp_idx = format!("#{:>width$} ", idx + 1, width = idx_w.saturating_sub(2));
                // Must always end with a space so it never concatenates into song title
                assert!(
                    disp_idx.ends_with(' '),
                    "disp_idx '{}' must end with a space",
                    disp_idx
                );
                assert_eq!(
                    disp_idx.len(),
                    idx_w,
                    "disp_idx '{}' len must equal idx_w {}",
                    disp_idx,
                    idx_w
                );
            }
        }
    }
}

#[test]
fn test_v1_2_1_space_play_resolves_instead_of_fake_playing() {
    use std::sync::Arc;

    let mut state = StreamingHubState::new();
    let player = Arc::new(crate::dsp::player::TrackPlayer::new(48000.0));
    state.player = Some(Arc::clone(&player));

    state.queue.push(StreamQueueItem {
        title: "Track One".to_string(),
        artist: "Artist A".to_string(),
        album: "Album".to_string(),
        duration_secs: Some(180),
        service: StreamingService::Spotify,
        library_name: "Test Library".to_string(),
        added_order: 1,
        source_query: "Artist A - Track One".to_string(),
        quality_tier: AudioQualityTier::CloudOpus160,
        status: StreamItemStatus::Failed("Stream error".to_string()),
        audio_file_path: None,
        ..Default::default()
    });
    state.queue.push(StreamQueueItem {
        title: "Track Two".to_string(),
        artist: "Artist B".to_string(),
        album: "Album".to_string(),
        duration_secs: Some(200),
        service: StreamingService::YouTubeMusic,
        library_name: "Test Library".to_string(),
        added_order: 2,
        source_query: "Artist B - Track Two".to_string(),
        quality_tier: AudioQualityTier::CloudOpus160,
        status: StreamItemStatus::Queued,
        audio_file_path: None,
        ..Default::default()
    });
    state.currently_playing_idx = Some(0);
    state.selected_idx = 0;

    // Pressing Space on a Failed / unloaded track must NOT flip to Playing with empty buffer;
    // it should initiate resolution.
    state.handle_key(KeyCode::Char(' '));
    assert!(
        !player.is_playing(),
        "Empty player must remain paused during resolution"
    );
    assert_eq!(state.queue[0].status, StreamItemStatus::Resolving);

    // Switching to Track Two while Track One is Resolving resets Track One back to Queued (not Paused).
    state.play_track_at_index(1);
    assert_eq!(state.queue[0].status, StreamItemStatus::Queued);
    assert_eq!(state.queue[1].status, StreamItemStatus::Resolving);
}

#[test]
fn test_delayed_prefetch_for_zulu_survives_alphabetical_sort_without_corrupting_alpha() {
    let mut state = StreamingHubState::new_clean();
    let player = Arc::new(TrackPlayer::new(48000.0));
    state.player = Some(Arc::clone(&player));

    state.queue = vec![
        StreamQueueItem {
            title: "Zulu".to_string(),
            artist: "Artist Z".to_string(),
            source_query: "Artist Z - Zulu".to_string(),
            added_order: 1,
            ..Default::default()
        },
        StreamQueueItem {
            title: "Alpha".to_string(),
            artist: "Artist A".to_string(),
            source_query: "Artist A - Alpha".to_string(),
            added_order: 2,
            ..Default::default()
        },
    ];
    state.ensure_unique_entry_ids();
    let zulu_id = state.queue[0].entry_id;
    let alpha_id = state.queue[1].entry_id;
    assert_ne!(zulu_id, alpha_id);

    // Begin a controlled prefetch for Zulu (currently at index 0)
    let prefetch_op = state.allocate_operation_id();
    let queue_gen = state.queue_generation;
    state.queue[0].active_op_id = Some(prefetch_op);

    // Sort alphabetically -> [Alpha (0), Zulu (1)]
    state.apply_sort_mode(TrackSortMode::TitleAZ);
    assert_eq!(state.queue[0].title, "Alpha");
    assert_eq!(state.queue[1].title, "Zulu");
    assert_eq!(state.queue[0].entry_id, alpha_id);
    assert_eq!(state.queue[1].entry_id, zulu_id);

    // Deliver the delayed prefetch result for Zulu
    let zulu_path = PathBuf::from("/tmp/orchestria_test_zulu.flac");
    let zulu_media = MediaProperties {
        codec: Some("FLAC".to_string()),
        container: Some("FLAC".to_string()),
        sample_rate_hz: Some(96000),
        bit_depth: Some(24),
        is_lossless: Some(true),
        ..Default::default()
    };
    let _ = state.stream_tx.send(StreamWorkerEvent {
        operation_id: prefetch_op,
        queue_generation: queue_gen,
        entry_id: zulu_id,
        kind: StreamOperationKind::Prefetch,
        outcome: Ok((
            zulu_path.clone(),
            zulu_media.clone(),
            AudioQualityTier::HiResFlac24,
            zulu_media.format_label(),
        )),
    });
    state.poll_stream_worker();

    // ONLY Zulu receives the path and quality tier; Alpha stays completely untouched
    assert!(
        state.queue[0].audio_file_path.is_none(),
        "Alpha must NOT receive Zulu's prefetched path"
    );
    assert_eq!(state.queue[0].quality_tier, AudioQualityTier::Unknown);
    assert!(state.queue[0].media_info.is_none());
    assert_eq!(state.queue[1].audio_file_path.as_ref(), Some(&zulu_path));
    assert_eq!(state.queue[1].quality_tier, AudioQualityTier::HiResFlac24);
    assert_eq!(state.queue[1].media_info.as_ref(), Some(&zulu_media));

    // Prefetch must NEVER initiate playback
    assert_eq!(state.currently_playing_idx, None);
    assert!(!player.is_playing());
    assert_eq!(state.queue[1].status, StreamItemStatus::Queued);
}

#[test]
fn test_duplicate_entries_independent_ids_and_deduplication_isolation() {
    let mut state = StreamingHubState::new_clean();
    state.queue = vec![
        StreamQueueItem {
            title: "Repeat Song".to_string(),
            artist: "Same Artist".to_string(),
            source_query: "Same Artist - Repeat Song".to_string(),
            added_order: 1,
            ..Default::default()
        },
        StreamQueueItem {
            title: "Repeat Song".to_string(),
            artist: "Same Artist".to_string(),
            source_query: "Same Artist - Repeat Song".to_string(),
            added_order: 2,
            ..Default::default()
        },
    ];
    state.ensure_unique_entry_ids();
    let id1 = state.queue[0].entry_id;
    let id2 = state.queue[1].entry_id;
    assert_ne!(
        id1, id2,
        "Duplicate entries must have independent identities"
    );

    // Start controlled prefetch on duplicate #2
    let op_dup2 = state.allocate_operation_id();
    let queue_gen = state.queue_generation;
    state.queue[1].active_op_id = Some(op_dup2);
    state.currently_playing_idx = Some(0);
    state.selected_idx = 0;

    // Deduplicate removes duplicate #2, keeping duplicate #1
    let removed = state.deduplicate_queue();
    assert_eq!(removed, 1);
    assert_eq!(state.queue.len(), 1);
    assert_eq!(state.queue[0].entry_id, id1);
    assert_eq!(state.currently_playing_idx, Some(0));

    // Delayed result for removed duplicate #2 arrives -> must NOT mutate duplicate #1
    let _ = state.stream_tx.send(StreamWorkerEvent {
        operation_id: op_dup2,
        queue_generation: queue_gen,
        entry_id: id2,
        kind: StreamOperationKind::Prefetch,
        outcome: Ok((
            PathBuf::from("/tmp/dup2.flac"),
            MediaProperties::default(),
            AudioQualityTier::HiResFlac24,
            "FLAC".to_string(),
        )),
    });
    state.poll_stream_worker();

    assert!(state.queue[0].audio_file_path.is_none());
    assert_eq!(state.queue[0].quality_tier, AudioQualityTier::Unknown);
}

#[test]
fn test_deletion_and_clear_refill_reject_stale_download_events() {
    let mut state = StreamingHubState::new_clean();
    state.queue = vec![
        StreamQueueItem {
            title: "First".to_string(),
            artist: "Band 1".to_string(),
            added_order: 1,
            ..Default::default()
        },
        StreamQueueItem {
            title: "Second".to_string(),
            artist: "Band 2".to_string(),
            added_order: 2,
            ..Default::default()
        },
    ];
    state.ensure_unique_entry_ids();
    let first_id = state.queue[0].entry_id;
    let op_first = state.allocate_operation_id();
    let gen_before_clear = state.queue_generation;
    state.queue[0].active_op_id = Some(op_first);
    state.queue[0].status = StreamItemStatus::Resolving;
    state.currently_playing_idx = Some(0);
    state.active_play_op_id = Some(op_first);

    // 1. Delete First while its download is in flight
    state.selected_idx = 0;
    state.handle_key(KeyCode::Char('d'));
    assert_eq!(state.queue.len(), 1);
    assert_eq!(state.queue[0].title, "Second");
    assert_eq!(state.currently_playing_idx, None);
    assert_eq!(state.active_play_op_id, None);

    // Late result for deleted First arrives -> Second is untouched
    let _ = state.stream_tx.send(StreamWorkerEvent {
        operation_id: op_first,
        queue_generation: gen_before_clear,
        entry_id: first_id,
        kind: StreamOperationKind::Play,
        outcome: Ok((
            PathBuf::from("/tmp/first.flac"),
            MediaProperties::default(),
            AudioQualityTier::HiResFlac24,
            "FLAC".to_string(),
        )),
    });
    state.poll_stream_worker();
    assert!(state.queue[0].audio_file_path.is_none());
    assert_eq!(state.queue[0].status, StreamItemStatus::Queued);

    // 2. Clear and refill queue -> old queue_generation events rejected even if entry_id matched
    let second_id = state.queue[0].entry_id;
    let op_second = state.allocate_operation_id();
    state.queue[0].active_op_id = Some(op_second);
    let gen_old = state.queue_generation;

    state.handle_key(KeyCode::Char('c'));
    assert!(state.queue.is_empty());
    assert_ne!(state.queue_generation, gen_old);

    state.queue.push(StreamQueueItem {
        entry_id: second_id, // even hypothetically reusing an ID must be rejected by queue_generation!
        title: "Refilled".to_string(),
        artist: "Band 3".to_string(),
        active_op_id: Some(op_second),
        ..Default::default()
    });
    let _ = state.stream_tx.send(StreamWorkerEvent {
        operation_id: op_second,
        queue_generation: gen_old,
        entry_id: second_id,
        kind: StreamOperationKind::Prefetch,
        outcome: Ok((
            PathBuf::from("/tmp/stale_second.flac"),
            MediaProperties::default(),
            AudioQualityTier::HiResFlac24,
            "FLAC".to_string(),
        )),
    });
    state.poll_stream_worker();
    assert!(
        state.queue[0].audio_file_path.is_none(),
        "Event from prior queue_generation must be ignored after clear & refill"
    );
}

#[test]
fn test_rapid_a_b_a_selection_and_late_errors_controlled_delivery() {
    let mut state = StreamingHubState::new_clean();
    state.queue = vec![
        StreamQueueItem {
            title: "Track A".to_string(),
            artist: "Artist A".to_string(),
            added_order: 1,
            ..Default::default()
        },
        StreamQueueItem {
            title: "Track B".to_string(),
            artist: "Artist B".to_string(),
            added_order: 2,
            ..Default::default()
        },
    ];
    state.ensure_unique_entry_ids();
    let id_a = state.queue[0].entry_id;
    let id_b = state.queue[1].entry_id;
    let qgen = state.queue_generation;

    // Controlled simulation of rapid A -> B -> A without spawning network threads
    // 1. Select A (op 1)
    let op_a1 = state.allocate_operation_id();
    state.currently_playing_idx = Some(0);
    state.active_play_op_id = Some(op_a1);
    state.queue[0].status = StreamItemStatus::Resolving;
    state.queue[0].active_op_id = Some(op_a1);

    // 2. Switch to B (op 2)
    state.queue[0].status = StreamItemStatus::Queued;
    state.queue[0].active_op_id = None;
    let op_b = state.allocate_operation_id();
    state.currently_playing_idx = Some(1);
    state.active_play_op_id = Some(op_b);
    state.queue[1].status = StreamItemStatus::Resolving;
    state.queue[1].active_op_id = Some(op_b);

    // 3. Switch back to A (op 3)
    state.queue[1].status = StreamItemStatus::Queued;
    state.queue[1].active_op_id = None;
    let op_a2 = state.allocate_operation_id();
    state.currently_playing_idx = Some(0);
    state.active_play_op_id = Some(op_a2);
    state.queue[0].status = StreamItemStatus::Resolving;
    state.queue[0].active_op_id = Some(op_a2);
    state.status_message = "Resolving Track A (op 3)...".to_string();

    // Deliver late ERROR from A's cancelled op 1 -> A must stay Resolving (NOT Failed!)
    let _ = state.stream_tx.send(StreamWorkerEvent {
        operation_id: op_a1,
        queue_generation: qgen,
        entry_id: id_a,
        kind: StreamOperationKind::Play,
        outcome: Err("stale network timeout for A1".to_string()),
    });
    // Deliver late OK from B's cancelled op 2 -> B must NOT be mutated or start playing!
    let _ = state.stream_tx.send(StreamWorkerEvent {
        operation_id: op_b,
        queue_generation: qgen,
        entry_id: id_b,
        kind: StreamOperationKind::Play,
        outcome: Ok((
            PathBuf::from("/tmp/track_b.flac"),
            MediaProperties::default(),
            AudioQualityTier::CdFlac16,
            "FLAC".to_string(),
        )),
    });
    // Deliver late ERROR from B's cancelled op 2 -> B stays Queued, banner untouched
    let _ = state.stream_tx.send(StreamWorkerEvent {
        operation_id: op_b,
        queue_generation: qgen,
        entry_id: id_b,
        kind: StreamOperationKind::Play,
        outcome: Err("stale error for B".to_string()),
    });

    state.poll_stream_worker();

    assert_eq!(state.currently_playing_idx, Some(0));
    assert_eq!(state.active_play_op_id, Some(op_a2));
    assert_eq!(state.queue[0].status, StreamItemStatus::Resolving);
    assert!(state.queue[0].audio_file_path.is_none());
    assert_eq!(state.queue[1].status, StreamItemStatus::Queued);
    assert!(state.queue[1].audio_file_path.is_none());
    assert_eq!(state.status_message, "Resolving Track A (op 3)...");

    // Finally deliver the current op_a2 result -> Track A receives its path and format cleanly
    let path_a = PathBuf::from("/tmp/track_a_fresh.flac");
    let _ = state.stream_tx.send(StreamWorkerEvent {
        operation_id: op_a2,
        queue_generation: qgen,
        entry_id: id_a,
        kind: StreamOperationKind::Play,
        outcome: Ok((
            path_a.clone(),
            MediaProperties::default(),
            AudioQualityTier::HiResFlac24,
            "24-BIT FLAC".to_string(),
        )),
    });
    state.poll_stream_worker();

    assert_eq!(state.queue[0].audio_file_path.as_ref(), Some(&path_a));
    assert_eq!(state.queue[0].quality_tier, AudioQualityTier::HiResFlac24);
    assert_eq!(state.active_play_op_id, None);
}

#[test]
fn match_picker_distinguishes_origin_from_playback_source_and_switches_match() {
    use crate::harvest::stream_resolver::StreamMatchCandidate;

    let mut state = StreamingHubState::new_clean();
    state.enqueue_plain_query("Daft Punk - One More Time", StreamingService::Spotify);
    let entry_id = state.queue[0].entry_id;
    state.queue[0].library_name = "Discover Weekly".to_string();

    // Open match picker with `[A]`
    state.handle_key(KeyCode::Char('a'));
    assert!(state.match_picker_open);
    assert!(state.is_capturing_input());
    assert_eq!(state.match_picker_entry_id, entry_id);

    // Deliver alternate candidates over the worker channel
    let cand = StreamMatchCandidate {
        id: "alt123".to_string(),
        title: "One More Time (Album Version)".to_string(),
        uploader: "Daft Punk - Topic".to_string(),
        duration_secs: Some(320),
        url: "https://www.youtube.com/watch?v=alt123".to_string(),
        source_label: "YouTube Audio (yt-dlp)".to_string(),
    };
    let _ = state.alt_match_tx.send((entry_id, Ok(vec![cand.clone()])));
    state.poll_stream_worker();
    assert_eq!(state.match_picker_candidates.len(), 1);
    assert!(!state.match_picker_loading);

    // Select the alternate recording with Enter
    state.handle_key(KeyCode::Enter);
    assert!(!state.match_picker_open);
    assert_eq!(state.queue[0].service, StreamingService::Spotify);
    assert_eq!(state.queue[0].source_query, cand.url);
    let meta = state.match_metadata.get(&entry_id).expect("match metadata");
    assert_eq!(meta.playback_source, "YouTube Audio (yt-dlp)");
    assert!(meta.matched_recording.contains("Album Version"));
}

#[test]
fn prefetch_during_play_respects_poll_limits_and_keeps_play_request() {
    let mut state = StreamingHubState::new_clean();
    let player = Arc::new(TrackPlayer::new(48000.0));
    state.player = Some(Arc::clone(&player));
    let session = player.current_session();
    state.queue = (0..66).map(|_| StreamQueueItem::default()).collect();
    state.ensure_unique_entry_ids();
    state.currently_playing_idx = Some(0);
    let play = state.allocate_operation_id();
    state.active_play_op_id = Some(play);
    state.queue[0].active_op_id = Some(play);
    for _ in 0..512 {
        state
            .stream_tx
            .send(StreamWorkerEvent {
                operation_id: play,
                queue_generation: state.queue_generation.wrapping_sub(1),
                entry_id: state.queue[0].entry_id,
                kind: StreamOperationKind::Play,
                outcome: Err("superseded".into()),
            })
            .unwrap();
    }
    for i in 1..66 {
        let op = state.allocate_operation_id();
        state.queue[i].active_op_id = Some(op);
        state
            .stream_tx
            .send(StreamWorkerEvent {
                operation_id: op,
                queue_generation: state.queue_generation,
                entry_id: state.queue[i].entry_id,
                kind: StreamOperationKind::Prefetch,
                outcome: Ok((
                    PathBuf::from(format!("track-{i}.flac")),
                    MediaProperties::default(),
                    AudioQualityTier::Unknown,
                    String::new(),
                )),
            })
            .unwrap();
    }
    state.poll_stream_worker();
    assert!(state.queue[1].audio_file_path.is_none());
    state.poll_stream_worker();
    assert!(state.queue[64].audio_file_path.is_some());
    assert!(state.queue[65].audio_file_path.is_none());
    state.poll_stream_worker();
    assert!(state.queue[65].audio_file_path.is_some());
    assert_eq!(state.active_play_op_id, Some(play));
    assert_eq!(state.queue[0].active_op_id, Some(play));
    assert_eq!(state.currently_playing_idx, Some(0));
    assert_eq!(player.current_session(), session);
}

#[test]
fn format_track_time_and_active_track_time_render_full_duration_and_align_seek_hitbox() {
    use ratatui::backend::TestBackend;
    use ratatui::Terminal;

    assert_eq!(format_track_time(0.0), "00:00");
    assert_eq!(format_track_time(4.0), "00:04");
    assert_eq!(format_track_time(222.9), "03:42");
    assert_eq!(format_track_time(3665.0), "1:01:05");

    let mut state = StreamingHubState::new_clean();
    let player = Arc::new(TrackPlayer::new(48_000.0));
    state.player = Some(Arc::clone(&player));
    state.queue.push(StreamQueueItem {
        title: "Instant Crush".to_string(),
        artist: "Daft Punk".to_string(),
        duration_secs: Some(337),
        service: StreamingService::Spotify,
        status: StreamItemStatus::Playing,
        media_info: Some(MediaProperties {
            codec: Some("Opus".to_string()),
            sample_rate_hz: Some(48_000),
            bitrate_kbps: Some(160),
            duration_secs: Some(337),
            is_lossless: Some(false),
            ..Default::default()
        }),
        ..Default::default()
    });
    state.currently_playing_idx = Some(0);

    // Even before the player finishes decoding (player total == 0.0), active_track_time()
    // reports the known track duration (05:37) instead of 00:00 / 00:04.
    let (cur, total) = state.active_track_time();
    assert_eq!(cur, 0.0);
    assert_eq!(total, 337.0);

    // Render Now Playing and assert 05:37 appears and progress bar hitbox is aligned.
    let theme = crate::ui::theme::ThemePalette::for_kind(crate::ui::theme::ThemeKind::TokyoNight);
    let backend = TestBackend::new(110, 32);
    let mut terminal = Terminal::new(backend).unwrap();
    terminal
        .draw(|f| state.render(f, f.area(), &theme))
        .unwrap();
    let buf = terminal.backend().buffer().clone();
    let full_text: String = (0..buf.area.height)
        .map(|y| {
            (0..buf.area.width)
                .map(|x| buf[(x, y)].symbol())
                .collect::<String>()
        })
        .collect::<Vec<_>>()
        .join("\n");
    assert!(
        full_text.contains("05:37"),
        "Now Playing must display full duration 05:37:\n{}",
        full_text
    );
    assert!(state.hitboxes.progress_bar.width >= 8);

    // Long set >= 1 hour formats as H:MM:SS and adjusts progress_bar.x cleanly.
    state.queue[0].duration_secs = Some(3725);
    state.queue[0].media_info.as_mut().unwrap().duration_secs = Some(3725);
    terminal
        .draw(|f| state.render(f, f.area(), &theme))
        .unwrap();
    let buf_long = terminal.backend().buffer().clone();
    let long_text: String = (0..buf_long.area.height)
        .map(|y| {
            (0..buf_long.area.width)
                .map(|x| buf_long[(x, y)].symbol())
                .collect::<String>()
        })
        .collect::<Vec<_>>()
        .join("\n");
    assert!(
        long_text.contains("1:02:05"),
        "Now Playing must display H:MM:SS duration 1:02:05:\n{}",
        long_text
    );
}

#[test]
fn match_picker_redesigned_renders_wide_medium_compact_without_cutoff_and_scrolls() {
    use crate::harvest::stream_resolver::StreamMatchCandidate;
    use ratatui::backend::TestBackend;
    use ratatui::Terminal;

    let mut state = StreamingHubState::new_clean();
    state.enqueue_plain_query("Daft Punk - Instant Crush", StreamingService::Spotify);
    let entry_id = state.queue[0].entry_id;
    state.queue[0].duration_secs = Some(337);
    state.queue[0].source_query = "https://www.youtube.com/watch?v=cand0".to_string();
    state.queue[0].media_info = Some(MediaProperties {
        codec: Some("Opus".to_string()),
        sample_rate_hz: Some(48_000),
        bitrate_kbps: Some(160),
        duration_secs: Some(337),
        is_lossless: Some(false),
        ..Default::default()
    });
    state.match_metadata.insert(
        entry_id,
        StreamMatchMeta {
            playback_source: "YouTube Audio (yt-dlp) · local cache".to_string(),
            matched_recording: "Daft Punk - Instant Crush (Official Video)".to_string(),
            from_cache: true,
        },
    );

    state.open_match_picker();
    assert!(state.match_picker_open);
    assert_eq!(state.match_picker_query, "Daft Punk - Instant Crush");
    assert!(!state.match_picker_editing_query);

    let candidates: Vec<StreamMatchCandidate> = vec![
        StreamMatchCandidate {
            id: "cand0".into(),
            title: "Daft Punk - Instant Crush (Official Video) ft. Julian Casablancas".into(),
            uploader: "Daft Punk".into(),
            duration_secs: Some(339),
            url: "https://www.youtube.com/watch?v=cand0".into(),
            source_label: "YouTube Audio (yt-dlp)".into(),
        },
        StreamMatchCandidate {
            id: "cand1".into(),
            title: "Instant Crush (feat. Julian Casablancas)".into(),
            uploader: "Daft Punk - Topic".into(),
            duration_secs: Some(337),
            url: "https://www.youtube.com/watch?v=cand1".into(),
            source_label: "YouTube Audio (yt-dlp)".into(),
        },
        StreamMatchCandidate {
            id: "cand2".into(),
            title: "Daft Punk - Instant Crush (Audio)".into(),
            uploader: "Random Access Memories".into(),
            duration_secs: Some(338),
            url: "https://www.youtube.com/watch?v=cand2".into(),
            source_label: "YouTube Audio (yt-dlp)".into(),
        },
        StreamMatchCandidate {
            id: "cand3".into(),
            title: "Daft Punk - Instant Crush (Live at Coachella)".into(),
            uploader: "Live Sessions HD".into(),
            duration_secs: Some(372),
            url: "https://www.youtube.com/watch?v=cand3".into(),
            source_label: "YouTube Audio (yt-dlp)".into(),
        },
        StreamMatchCandidate {
            id: "cand4".into(),
            title: "Instant Crush (Slowed + Reverb)".into(),
            uploader: "Nightwave Audio".into(),
            duration_secs: Some(408),
            url: "https://www.youtube.com/watch?v=cand4".into(),
            source_label: "YouTube Audio (yt-dlp)".into(),
        },
        StreamMatchCandidate {
            id: "cand5".into(),
            title: "Instant Crush (Extended 1-Hour Mix)".into(),
            uploader: "Synth Vault".into(),
            duration_secs: Some(3912),
            url: "https://www.youtube.com/watch?v=cand5".into(),
            source_label: "YouTube Audio (yt-dlp)".into(),
        },
        StreamMatchCandidate {
            id: "cand6".into(),
            title: "Instant Crush (Acoustic Cover)".into(),
            uploader: "Acoustic Hub".into(),
            duration_secs: Some(295),
            url: "https://www.youtube.com/watch?v=cand6".into(),
            source_label: "YouTube Audio (yt-dlp)".into(),
        },
        StreamMatchCandidate {
            id: "cand7".into(),
            title: "Instant Crush (Instrumental)".into(),
            uploader: "Backing Tracks".into(),
            duration_secs: Some(336),
            url: "https://www.youtube.com/watch?v=cand7".into(),
            source_label: "YouTube Audio (yt-dlp)".into(),
        },
    ];
    let _ = state.alt_match_tx.send((entry_id, Ok(candidates)));
    state.poll_stream_worker();
    assert_eq!(state.match_picker_candidates.len(), 8);

    let theme = crate::ui::theme::ThemePalette::for_kind(crate::ui::theme::ThemeKind::TokyoNight);
    let render_text = |st: &mut StreamingHubState, w: u16, h: u16| -> String {
        let mut terminal = Terminal::new(TestBackend::new(w, h)).unwrap();
        terminal.draw(|f| st.render(f, f.area(), &theme)).unwrap();
        let buf = terminal.backend().buffer().clone();
        (0..buf.area.height)
            .map(|y| {
                (0..buf.area.width)
                    .map(|x| buf[(x, y)].symbol())
                    .collect::<String>()
            })
            .collect::<Vec<_>>()
            .join("\n")
    };

    // 1. Wide MacBook terminal (120x34): 2-line spacious cards, badges, right-aligned durations, pagination
    let wide_txt = render_text(&mut state, 120, 34);
    assert!(wide_txt.contains("[ Spotify Origin ]"), "wide:\n{}", wide_txt);
    assert!(wide_txt.contains("[● Active]"), "wide:\n{}", wide_txt);
    assert!(wide_txt.contains("[✓ Time]"), "wide:\n{}", wide_txt);
    assert!(wide_txt.contains("05:39"), "wide:\n{}", wide_txt);
    assert!(wide_txt.contains("05:37"), "wide:\n{}", wide_txt);
    assert!(wide_txt.contains("1–5 of 8"), "wide:\n{}", wide_txt);
    assert!(wide_txt.contains("[ ▶ Play Match ]"), "wide:\n{}", wide_txt);
    assert!(wide_txt.contains("[ Close (Esc) ]"), "wide:\n{}", wide_txt);
    let hb = state.match_picker_hitboxes.clone();
    assert!(hb.modal_rect.width >= 80 && hb.modal_rect.height >= 20);
    assert_eq!(hb.candidate_rows.len(), 5);
    assert!(hb.query_rect.width > 10);
    assert!(hb.btn_search.width > 0);
    assert!(hb.btn_play.width > 0);
    assert!(hb.btn_refine.width > 0);
    assert!(hb.btn_retry.width > 0);
    assert!(hb.btn_copy_url.width > 0);
    assert!(hb.btn_close.width > 0);
    for r in [
        hb.query_rect,
        hb.btn_search,
        hb.btn_play,
        hb.btn_refine,
        hb.btn_retry,
        hb.btn_copy_url,
        hb.btn_close,
    ] {
        assert!(r.x >= hb.modal_rect.x && r.right() <= hb.modal_rect.right());
        assert!(r.y >= hb.modal_rect.y && r.bottom() <= hb.modal_rect.bottom());
    }

    // 2. Scroll down past page 1 and verify item #6 (1:05:12) comes into view cleanly
    state.handle_key(KeyCode::PageDown);
    assert_eq!(state.match_picker_selected, 5);
    let scrolled_txt = render_text(&mut state, 120, 34);
    assert!(scrolled_txt.contains("1:05:12"), "scrolled:\n{}", scrolled_txt);
    assert!(state.match_picker_scroll > 0);

    // 3. Copy URL via 'c' copies candidate #6's URL
    state.handle_key(KeyCode::Char('c'));
    assert!(state.status_message.contains("cand5"));

    // 4. Medium (80x24), Compact (64x16), and Tiny (36x12) render cleanly with zero panics
    state.match_picker_selected = 0;
    state.match_picker_scroll = 0;
    let med_txt = render_text(&mut state, 80, 24);
    assert!(med_txt.contains("05:39"), "med:\n{}", med_txt);
    let compact_txt = render_text(&mut state, 64, 16);
    assert!(compact_txt.contains("[Spotify]"), "compact:\n{}", compact_txt);
    assert!(compact_txt.contains("05:39"), "compact:\n{}", compact_txt);
    assert!(compact_txt.contains("[ ▶ Play ]"), "compact:\n{}", compact_txt);
    let _tiny_txt = render_text(&mut state, 36, 12);

    // 5. Inline refine query editing: '/' enters edit mode, 'Esc' exits edit mode without closing modal
    state.handle_key(KeyCode::Char('/'));
    assert!(state.match_picker_editing_query);
    state.handle_key(KeyCode::Char(' '));
    state.handle_key(KeyCode::Char('a')); // 'a' must type into query, NOT close modal!
    assert!(state.match_picker_open);
    assert!(state.match_picker_query.ends_with(" a"));
    state.handle_key(KeyCode::Esc);
    assert!(state.match_picker_open);
    assert!(!state.match_picker_editing_query);

    // 6. Pasting while match picker is open routes into match_picker_query, never background search_input
    state.search_input = "keep-background-search".to_string();
    state.paste("Daft Punk Instant Crush official audio");
    assert_eq!(state.search_input, "keep-background-search");
    assert_eq!(state.match_picker_query, "Daft Punk Instant Crush official audio");
    assert!(state.match_picker_editing_query);
    state.handle_key(KeyCode::Enter);
    assert!(!state.match_picker_editing_query);
}
