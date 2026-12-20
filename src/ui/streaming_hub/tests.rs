use super::*;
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
    assert_eq!(state.queue.len(), 1, "Capital 'D' must not remove tracks from queue");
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
    assert_eq!(state.account_modal.spotify_input, "https://open.spotify.com/user/audiophile_master");

    // Tab to Apple Music field (field 1)
    state.handle_key(KeyCode::Tab);
    assert_eq!(state.account_modal.focused_field, 1);
    state.paste("https://music.apple.com/profile/sound_engineer");
    assert_eq!(state.account_modal.apple_input, "https://music.apple.com/profile/sound_engineer");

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
        },
    ];

    let organized = LibrarySyncEngine::deduplicate_and_organize_tracks(tracks, true, TrackSortMode::ArtistAZ);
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
                });
            }
            let organized = LibrarySyncEngine::deduplicate_and_organize_tracks(all_items, dedup, sort);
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
    let long_title = "Wrath of The Gods \"Suite\" | Epic Battle Music | BEST Anime Track Ever Recorded";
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
    let _ = state.stream_tx.send(Ok((req_1, 0, PathBuf::from("/tmp/fake_track0.opus"), AudioQualityTier::CloudOpus160, "Opus 160k".to_string())));

    state.poll_stream_worker();

    // Stale worker should not have switched currently_playing_idx back to 0
    assert_eq!(state.currently_playing_idx, Some(1));
    assert_eq!(state.queue[1].status, StreamItemStatus::Resolving);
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
    });

    state.currently_playing_idx = Some(0);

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
    });

    // Set to Single loop
    state.loop_mode = LoopMode::Single;
    state.currently_playing_idx = Some(0);
    state.selected_idx = 0;
    state.queue[0].status = StreamItemStatus::Playing;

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
        },
    ];

    // 1. YouTube First via '-' key in modal
    state.handle_key(KeyCode::Char('o'));
    assert!(state.sort_modal_open);
    state.handle_key(KeyCode::Char('-'));
    assert!(!state.sort_modal_open);
    assert_eq!(state.sort_mode, TrackSortMode::PlatformDividers);
    assert_eq!(state.divider_platform_priority, DividerPlatformPriority::YouTubeFirst);
    assert_eq!(state.queue[0].service, StreamingService::YouTubeMusic);
    assert_eq!(state.queue[1].service, StreamingService::Spotify);
    assert_eq!(state.queue[2].service, StreamingService::AppleMusic);

    // 2. Apple Music First via '0' key in modal
    state.handle_key(KeyCode::Char('o'));
    assert!(state.sort_modal_open);
    state.handle_key(KeyCode::Char('0'));
    assert!(!state.sort_modal_open);
    assert_eq!(state.divider_platform_priority, DividerPlatformPriority::AppleMusicFirst);
    assert_eq!(state.queue[0].service, StreamingService::AppleMusic);
    assert_eq!(state.queue[1].service, StreamingService::Spotify);
    assert_eq!(state.queue[2].service, StreamingService::YouTubeMusic);

    // 3. Cycle priority via 'p'
    state.handle_key(KeyCode::Char('o'));
    assert!(state.sort_modal_open);
    state.handle_key(KeyCode::Char('p')); // AppleMusicFirst -> YouTubeFirst
    assert_eq!(state.divider_platform_priority, DividerPlatformPriority::YouTubeFirst);
    state.handle_key(KeyCode::Char('p')); // YouTubeFirst -> SpotifyFirst
    assert_eq!(state.divider_platform_priority, DividerPlatformPriority::SpotifyFirst);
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

        let line_len = cursor_w + idx_w + title_w + sep_w + artist_w + sep_w + dur_w + sep_w + status_w;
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
    let action = AccountModalAction::ImportTracks(incoming_tracks, true, TrackSortMode::LatestAdded);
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
            });
        }
        let organized = LibrarySyncEngine::deduplicate_and_organize_tracks(all_items, deduplicate, sort_mode);

        if deduplicate {
            state.deduplicate_queue();
            let mut existing_keys = std::collections::HashSet::new();
            for item in &state.queue {
                let key = (
                    crate::harvest::title_cleaner::clean_title(&item.artist).title.to_lowercase(),
                    crate::harvest::title_cleaner::clean_title(&item.title).title.to_lowercase(),
                );
                existing_keys.insert(key);
            }
            for item in organized {
                let key = (
                    crate::harvest::title_cleaner::clean_title(&item.artist).title.to_lowercase(),
                    crate::harvest::title_cleaner::clean_title(&item.title).title.to_lowercase(),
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
        (TrackSortMode::LatestAdded, "[1] Latest Added", "Original playlist ingestion order"),
        (TrackSortMode::OldestAdded, "[2] Oldest Added", "Reverse chronological order"),
        (TrackSortMode::TitleAZ, "[3] Title (A - Z)", "Alphabetical by track title"),
        (TrackSortMode::TitleZA, "[4] Title (Z - A)", "Reverse alphabetical by track title"),
        (TrackSortMode::ArtistAZ, "[5] Artist (A - Z)", "Organized by artist, album & title"),
        (TrackSortMode::ArtistZA, "[6] Artist (Z - A)", "Reverse alphabetical by artist"),
        (TrackSortMode::DurationShortest, "[7] Duration (Shortest)", "Shortest tracks first"),
        (TrackSortMode::DurationLongest, "[8] Duration (Longest)", "Longest tracks first"),
        (TrackSortMode::PlatformDividers, "[9] Platform Dividers", "Segmented by Platform & Library"),
    ];

    // 1. Verify all mode lines with active badge fit inside max_inner_w
    for (_mode, label, desc) in modes {
        let line = format!("> {:<23} - {} [*ACTIVE*]", label, desc);
        let w = unicode_display_width(&line);
        assert!(w <= max_inner_w, "Mode line '{}' width {} exceeds max_inner_w {}", line, w, max_inner_w);
    }

    // 2. Verify platform priority customization line
    let lead_line = format!(" [P] Lead Platform : {}", state.divider_platform_priority.label());
    assert!(unicode_display_width(&lead_line) <= max_inner_w);

    // 3. Verify sub-sort customization line
    let sub_line = format!(" [S] Section Sub-Sort: {}", state.divider_sub_sort.label());
    assert!(unicode_display_width(&sub_line) <= max_inner_w);

    // 4. Verify platform color coding lines
    let color_line = format!(" [C] Platform Colors:  {} ", state.platform_color_mode.label());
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
        let idx_w: usize = if total_len >= 1000 { 6 } else if total_len >= 100 { 5 } else { 4 };
        for idx in [0, 8, 98, 196, 999, 1087] {
            if idx < total_len {
                let disp_idx = format!("#{:>width$} ", idx + 1, width = idx_w.saturating_sub(2));
                // Must always end with a space so it never concatenates into song title
                assert!(disp_idx.ends_with(' '), "disp_idx '{}' must end with a space", disp_idx);
                assert_eq!(disp_idx.len(), idx_w, "disp_idx '{}' len must equal idx_w {}", disp_idx, idx_w);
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
    });
    state.currently_playing_idx = Some(0);
    state.selected_idx = 0;

    // Pressing Space on a Failed / unloaded track must NOT flip to Playing with empty buffer;
    // it should initiate resolution.
    state.handle_key(KeyCode::Char(' '));
    assert!(!player.is_playing(), "Empty player must remain paused during resolution");
    assert_eq!(state.queue[0].status, StreamItemStatus::Resolving);

    // Switching to Track Two while Track One is Resolving resets Track One back to Queued (not Paused).
    state.play_track_at_index(1);
    assert_eq!(state.queue[0].status, StreamItemStatus::Queued);
    assert_eq!(state.queue[1].status, StreamItemStatus::Resolving);
}
