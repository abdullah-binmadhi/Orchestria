use super::*;
use crate::harvest::stream_resolver::AudioQualityTier;
use crate::harvest::title_cleaner::clean_title;
use crate::queue::{StreamItemStatus, StreamQueueItem};

#[test]
fn test_linked_accounts_config_defaults() {
    let cfg = LinkedAccountsConfig::default();
    assert!(cfg.deduplicate);
    assert_eq!(cfg.sort_mode, TrackSortMode::ArtistAZ);
    assert_eq!(cfg.youtube_browser, "chrome");
}

#[test]
fn test_deduplicate_and_organize_tracks() {
    let items = vec![
        StreamQueueItem {
            title: "One More Time (Official Video)".to_string(),
            artist: "Daft Punk".to_string(),
            album: "Discovery".to_string(),
            duration_secs: Some(320),
            quality_tier: AudioQualityTier::CloudOpus160,
            service: StreamingService::YouTubeMusic,
            source_query: "query1".to_string(),
            status: StreamItemStatus::Queued,
            audio_file_path: None,
            library_name: "YT Favorites".to_string(),
            added_order: 10,
            ..Default::default()
        },
        StreamQueueItem {
            title: "One More Time".to_string(),
            artist: "Daft Punk".to_string(),
            album: "Discovery".to_string(),
            duration_secs: Some(320),
            quality_tier: AudioQualityTier::CloudOpus160,
            service: StreamingService::Spotify,
            source_query: "query2".to_string(),
            status: StreamItemStatus::Queued,
            audio_file_path: None,
            library_name: "Spotify Discovery".to_string(),
            added_order: 20,
            ..Default::default()
        },
        StreamQueueItem {
            title: "Blinding Lights".to_string(),
            artist: "The Weeknd".to_string(),
            album: "After Hours".to_string(),
            duration_secs: Some(200),
            quality_tier: AudioQualityTier::CloudOpus160,
            service: StreamingService::AppleMusic,
            source_query: "query3".to_string(),
            status: StreamItemStatus::Queued,
            audio_file_path: None,
            library_name: "Apple Top Hits".to_string(),
            added_order: 30,
            ..Default::default()
        },
    ];

    let result =
        LibrarySyncEngine::deduplicate_and_organize_tracks(items, true, TrackSortMode::ArtistAZ);
    // Duplicate Daft Punk track should be merged away!
    assert_eq!(result.len(), 2);
    // Sorted alphabetically: Daft Punk first, then The Weeknd
    assert_eq!(result[0].artist, "Daft Punk");
    assert_eq!(result[1].artist, "The Weeknd");
}

#[test]
fn test_track_sort_mode_ordering() {
    let mut items = vec![
        DiscoveredTrackItem {
            id: "1".to_string(),
            title: "Zebra".to_string(),
            artist: "Bob".to_string(),
            album: "Album".to_string(),
            duration_secs: Some(300),
            is_selected: true,
            library_name: "YT Mix".to_string(),
            service: StreamingService::YouTubeMusic,
            added_order: 10,
        },
        DiscoveredTrackItem {
            id: "2".to_string(),
            title: "Apple".to_string(),
            artist: "Charlie".to_string(),
            album: "Album".to_string(),
            duration_secs: Some(120),
            is_selected: true,
            library_name: "Apple Classics".to_string(),
            service: StreamingService::AppleMusic,
            added_order: 30,
        },
        DiscoveredTrackItem {
            id: "3".to_string(),
            title: "Monkey".to_string(),
            artist: "Alice".to_string(),
            album: "Album".to_string(),
            duration_secs: Some(240),
            is_selected: true,
            library_name: "Spotify Rock".to_string(),
            service: StreamingService::Spotify,
            added_order: 20,
        },
    ];

    // 1. Title A-Z
    LibrarySyncEngine::sort_track_items(&mut items, TrackSortMode::TitleAZ);
    assert_eq!(items[0].title, "Apple");
    assert_eq!(items[1].title, "Monkey");
    assert_eq!(items[2].title, "Zebra");

    // 2. Title Z-A
    LibrarySyncEngine::sort_track_items(&mut items, TrackSortMode::TitleZA);
    assert_eq!(items[0].title, "Zebra");
    assert_eq!(items[1].title, "Monkey");
    assert_eq!(items[2].title, "Apple");

    // 3. Artist A-Z
    LibrarySyncEngine::sort_track_items(&mut items, TrackSortMode::ArtistAZ);
    assert_eq!(items[0].artist, "Alice");
    assert_eq!(items[1].artist, "Bob");
    assert_eq!(items[2].artist, "Charlie");

    // 4. Artist Z-A
    LibrarySyncEngine::sort_track_items(&mut items, TrackSortMode::ArtistZA);
    assert_eq!(items[0].artist, "Charlie");
    assert_eq!(items[1].artist, "Bob");
    assert_eq!(items[2].artist, "Alice");

    // 5. Duration Shortest
    LibrarySyncEngine::sort_track_items(&mut items, TrackSortMode::DurationShortest);
    assert_eq!(items[0].duration_secs, Some(120));
    assert_eq!(items[1].duration_secs, Some(240));
    assert_eq!(items[2].duration_secs, Some(300));

    // 6. Duration Longest
    LibrarySyncEngine::sort_track_items(&mut items, TrackSortMode::DurationLongest);
    assert_eq!(items[0].duration_secs, Some(300));
    assert_eq!(items[1].duration_secs, Some(240));
    assert_eq!(items[2].duration_secs, Some(120));

    // 7. Latest Added (highest added_order first)
    LibrarySyncEngine::sort_track_items(&mut items, TrackSortMode::LatestAdded);
    assert_eq!(items[0].added_order, 30); // Apple (30)
    assert_eq!(items[1].added_order, 20); // Monkey (20)
    assert_eq!(items[2].added_order, 10); // Zebra (10)

    // 8. Oldest Added (lowest added_order first)
    LibrarySyncEngine::sort_track_items(&mut items, TrackSortMode::OldestAdded);
    assert_eq!(items[0].added_order, 10); // Zebra (10)
    assert_eq!(items[1].added_order, 20); // Monkey (20)
    assert_eq!(items[2].added_order, 30); // Apple (30)

    // 9. Platform Dividers (Spotify first, Apple Music second, YouTube Music third)
    LibrarySyncEngine::sort_track_items(&mut items, TrackSortMode::PlatformDividers);
    assert_eq!(items[0].service, StreamingService::Spotify);
    assert_eq!(items[1].service, StreamingService::AppleMusic);
    assert_eq!(items[2].service, StreamingService::YouTubeMusic);
}

#[test]
fn test_browser_detection_returns_available_browsers() {
    let browsers = LibrarySyncEngine::detect_installed_browsers();
    assert!(!browsers.is_empty());
}

#[test]
fn test_sanitize_youtube_music_entry() {
    // Valid track with duration
    assert!(LibrarySyncEngine::sanitize_youtube_music_entry(
        Some(180),
        "Song Name",
        "Artist - Topic"
    ));

    // Valid track with omitted duration (flat playlist entry)
    assert!(LibrarySyncEngine::sanitize_youtube_music_entry(
        None,
        "Song Name",
        "Artist - Topic"
    ));

    // Too short (< 30s, e.g. meme / short)
    assert!(!LibrarySyncEngine::sanitize_youtube_music_entry(
        Some(20),
        "Short Intro",
        "Artist - Topic"
    ));

    // Too long (> 1200s / 20m, e.g. podcast / video essay)
    assert!(!LibrarySyncEngine::sanitize_youtube_music_entry(
        Some(3600),
        "Full Live Show",
        "Artist"
    ));

    // Non-music keywords
    assert!(!LibrarySyncEngine::sanitize_youtube_music_entry(
        Some(300),
        "Joe Rogan Podcast #1999",
        "JRE"
    ));
    assert!(!LibrarySyncEngine::sanitize_youtube_music_entry(
        Some(240),
        "Elden Ring Gameplay Part 4",
        "GamerChannel"
    ));
    assert!(!LibrarySyncEngine::sanitize_youtube_music_entry(
        Some(200),
        "Album Review",
        "MusicCritic"
    ));
}

#[test]
fn test_zen_browser_detection_and_auto_detect() {
    // Zero-app guarantee: auto_detect_all_sources() must complete cleanly without
    // hanging (e.g. launching Music.app on headless macOS CI) and without inventing
    // fake placeholder libraries when no local apps or user links exist.
    let sources = LibrarySyncEngine::auto_detect_all_sources();
    assert!(
        !sources
            .iter()
            .any(|c| c.id == "apple_default" || c.id == "spotify_liked" || c.id == "zen_yt_liked"),
        "Must not fabricate fake placeholder libraries when no local apps exist"
    );
    assert!(LibrarySyncEngine::scan_spotify("").unwrap().is_empty());
}

#[test]
fn test_artist_extraction_prefers_real_artist_over_various_artists_uploader() {
    // Case 1: yt-dlp entry with explicit artist and compilation uploader "Various Artists - Topic"
    let entry: serde_json::Value = serde_json::json!({
        "title": "ALL RED",
        "artist": "Playboi Carti",
        "track": "ALL RED",
        "uploader": "Various Artists - Topic",
        "channel": "Various Artists"
    });

    let raw_track = entry
        .get("track")
        .and_then(|t| t.as_str())
        .map(|s| s.trim())
        .filter(|s| !s.is_empty());
    let raw_artist = entry
        .get("artist")
        .or_else(|| entry.get("creator"))
        .or_else(|| entry.get("track_artist"))
        .or_else(|| entry.get("album_artist"))
        .and_then(|a| a.as_str())
        .map(|s| s.trim())
        .filter(|s| !s.is_empty() && !s.eq_ignore_ascii_case("various artists"));
    let raw_title = entry
        .get("title")
        .and_then(|t| t.as_str())
        .unwrap_or("Unknown")
        .trim();
    let cleaned_meta = clean_title(raw_title);

    let (artist, title) = if let Some(a) = raw_artist {
        let t = raw_track
            .map(|s| s.to_string())
            .unwrap_or_else(|| cleaned_meta.title.clone());
        (a.to_string(), t)
    } else if let Some(ref a) = cleaned_meta.artist {
        (a.clone(), cleaned_meta.title)
    } else {
        let up = entry
            .get("uploader")
            .or_else(|| entry.get("channel"))
            .and_then(|u| u.as_str())
            .map(|s| s.trim().trim_end_matches(" - Topic").trim())
            .filter(|s| {
                !s.is_empty()
                    && !s.eq_ignore_ascii_case("various artists")
                    && !s.eq_ignore_ascii_case("unknown")
            });
        let a = up.unwrap_or("Unknown Artist").to_string();
        (a, cleaned_meta.title)
    };

    assert_eq!(artist, "Playboi Carti");
    assert_eq!(title, "ALL RED");

    // Case 2: raw title contains "Artist - Title" with "Various Artists" as uploader
    let entry_fallback: serde_json::Value = serde_json::json!({
        "title": "Playboi Carti - ALL RED (Official Video)",
        "uploader": "Various Artists - Topic"
    });

    let raw_title2 = entry_fallback
        .get("title")
        .and_then(|t| t.as_str())
        .unwrap_or("Unknown")
        .trim();
    let cleaned_meta2 = clean_title(raw_title2);

    assert_eq!(cleaned_meta2.artist.as_deref(), Some("Playboi Carti"));
    assert_eq!(cleaned_meta2.title, "ALL RED");
}

#[tokio::test]
async fn test_fetch_tracks_for_collection_inside_tokio_runtime_does_not_panic() {
    let col = DiscoveredCollection {
        id: "sp_test".to_string(),
        title: "Test Spotify Playlist".to_string(),
        url: "https://open.spotify.com/playlist/37i9dQZF1DXcBWIGoYBM5M".to_string(),
        service: StreamingService::Spotify,
        track_count: 10,
        is_selected: true,
    };
    // Calling fetch_track_items_for_collection directly inside an async tokio test
    // MUST NOT panic with "Cannot start a runtime from within a runtime"!
    let res = std::panic::catch_unwind(|| {
        LibrarySyncEngine::fetch_track_items_for_collection(&col, "chrome")
    });
    assert!(
        res.is_ok(),
        "fetch_track_items_for_collection must never panic inside tokio runtime"
    );
}
