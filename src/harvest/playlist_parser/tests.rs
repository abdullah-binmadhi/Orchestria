use super::*;

#[test]
fn test_streaming_service_detection() {
    assert_eq!(
        StreamingService::detect("https://open.spotify.com/playlist/37i9dQZF1DXcBWIGoYBM5M"),
        StreamingService::Spotify
    );
    assert_eq!(
        StreamingService::detect("https://open.spotify.com/album/4yP0hdKO0Pip5AN2EbtmDp"),
        StreamingService::Spotify
    );
    assert_eq!(
        StreamingService::detect(
            "https://music.apple.com/us/playlist/todays-hits/pl.f4d106fed2bd41149aaacabb233eb5eb"
        ),
        StreamingService::AppleMusic
    );
    assert_eq!(
        StreamingService::detect("https://music.youtube.com/playlist?list=RDCLAK5uy_kfdjh8k7"),
        StreamingService::YouTubeMusic
    );
    assert_eq!(
        StreamingService::detect("/path/to/my_library.m3u8"),
        StreamingService::LocalM3u
    );
    assert_eq!(
        StreamingService::detect("https://example.com/unknown"),
        StreamingService::Unknown
    );
}

#[test]
fn test_to_spotify_embed_url() {
    let input = "https://open.spotify.com/playlist/37i9dQZF1DXcBWIGoYBM5M?si=12345";
    let embed = to_spotify_embed_url(input).unwrap();
    assert_eq!(
        embed,
        "https://open.spotify.com/embed/playlist/37i9dQZF1DXcBWIGoYBM5M"
    );

    // Test with international locale path
    let intl =
        "https://open.spotify.com/intl-ja/playlist/3xxIH8OGgk1aBQgUmlJVqZ?si=7a4f531d8d1f4622";
    let embed_intl = to_spotify_embed_url(intl).unwrap();
    assert_eq!(
        embed_intl,
        "https://open.spotify.com/embed/playlist/3xxIH8OGgk1aBQgUmlJVqZ"
    );

    // Test with Spotify URI
    let uri = "spotify:playlist:3xxIH8OGgk1aBQgUmlJVqZ";
    let embed_uri = to_spotify_embed_url(uri).unwrap();
    assert_eq!(
        embed_uri,
        "https://open.spotify.com/embed/playlist/3xxIH8OGgk1aBQgUmlJVqZ"
    );

    // Test with user's specific URL
    let user_url = "https://open.spotify.com/playlist/3xxIH8OGgk1aBQgUmlJVqZ?si=7a4f531d8d1f4622";
    let embed_user = to_spotify_embed_url(user_url).unwrap();
    assert_eq!(
        embed_user,
        "https://open.spotify.com/embed/playlist/3xxIH8OGgk1aBQgUmlJVqZ"
    );
}

#[test]
fn test_parse_spotify_embed_json() {
    let sample_json = r#"{
        "props": {
            "pageProps": {
                "state": {
                    "data": {
                        "entity": {
                            "name": "Synthwave Chill",
                            "description": "Relaxing retro electronic beats",
                            "trackList": [
                                {
                                    "title": "Midnight City",
                                    "subtitle": "M83",
                                    "duration": 243000,
                                    "isrc": "FR01A1100360",
                                    "uri": "spotify:track:123"
                                },
                                {
                                    "title": "Resonance",
                                    "subtitle": "HOME",
                                    "duration": 212000,
                                    "isrc": "USHM81400010",
                                    "uri": "spotify:track:456"
                                }
                            ]
                        }
                    }
                }
            }
        }
    }"#;

    let parsed = parse_spotify_embed_json(sample_json).unwrap();
    assert_eq!(parsed.name, "Synthwave Chill");
    assert_eq!(parsed.service, StreamingService::Spotify);
    assert_eq!(parsed.tracks.len(), 2);
    assert_eq!(parsed.tracks[0].title, "Midnight City");
    assert_eq!(parsed.tracks[0].artist, "M83");
    assert_eq!(parsed.tracks[0].duration_secs, Some(243));
    assert_eq!(parsed.tracks[0].isrc.as_deref(), Some("FR01A1100360"));
    assert_eq!(parsed.tracks[1].title, "Resonance");
}

#[test]
fn test_parse_m3u_text() {
    let m3u = "#EXTM3U\n#EXTINF:215,Daft Punk - Get Lucky\n/music/daft_punk.mp3\n#EXTINF:180,The Weeknd - Blinding Lights\n/music/blinding_lights.flac\n";
    let parsed = parse_m3u_text(m3u, "French Touch").unwrap();
    assert_eq!(parsed.name, "French Touch");
    assert_eq!(parsed.tracks.len(), 2);
    assert_eq!(parsed.tracks[0].artist, "Daft Punk");
    assert_eq!(parsed.tracks[0].title, "Get Lucky");
    assert_eq!(parsed.tracks[0].duration_secs, Some(215));
    assert_eq!(parsed.tracks[1].artist, "The Weeknd");
    assert_eq!(parsed.tracks[1].title, "Blinding Lights");
}

#[test]
fn test_parse_csv_text() {
    let csv = "Title,Artist,Album\n\"Starboy\",\"The Weeknd\",\"Starboy\"\n\"Get Lucky\",\"Daft Punk\",\"RAM\"";
    let parsed = parse_csv_text(csv, "Top Hits").unwrap();
    assert_eq!(parsed.tracks.len(), 2);
    assert_eq!(parsed.tracks[0].title, "Starboy");
    assert_eq!(parsed.tracks[0].artist, "The Weeknd");
    assert_eq!(parsed.tracks[0].album, "Starboy");
}

#[tokio::test]
#[ignore = "live network test hitting open.spotify.com (subject to CI datacenter IP rate limits)"]
async fn test_spotify_playlist_pathfinder_full_pagination() {
    let parser = PlaylistParser::new();
    let url = "https://open.spotify.com/playlist/3xxIH8OGgk1aBQgUmlJVqZ?si=7a4f531d8d1f4622";
    let res = parser.parse_spotify(url).await;
    if let Ok(playlist) = res {
        assert!(
            playlist.tracks.len() > 200,
            "Should have fetched full playlist (> 200 tracks), got {}",
            playlist.tracks.len()
        );
        assert_eq!(playlist.name, "My Playlist ");
        assert_eq!(playlist.tracks[0].title, "Lose It");
        assert_eq!(playlist.tracks[0].artist, "Ken Carson");
    }
}

#[test]
fn test_v1_1_zero_app_url_detection_and_normalization() {
    assert_eq!(
        StreamingService::detect("https://spotify.link/abc123"),
        StreamingService::Spotify
    );
    assert_eq!(
        StreamingService::detect("https://spoti.fi/3XYZ"),
        StreamingService::Spotify
    );
    assert_eq!(
        StreamingService::detect("https://www.youtube.com/watch?v=dQw4w9WgXcQ&list=PLtest123"),
        StreamingService::YouTubeMusic
    );
    assert_eq!(
        StreamingService::detect("https://music.youtube.com/browse/VLPLmusic456"),
        StreamingService::YouTubeMusic
    );
    assert!(StreamingService::is_playlist_url(
        "https://www.youtube.com/watch?v=abc&list=PL123"
    ));
    assert!(StreamingService::is_playlist_url(
        "https://music.apple.com/us/playlist/vibes/pl.u-123"
    ));
    assert!(!StreamingService::is_playlist_url(
        "jane remover backseat girl"
    ));

    assert_eq!(
        normalize_youtube_playlist_url("https://www.youtube.com/watch?v=xyz&list=PLabc999&index=3"),
        "https://www.youtube.com/playlist?list=PLabc999"
    );
    assert_eq!(
        normalize_youtube_playlist_url(
            "https://music.youtube.com/browse/VLPLmusic456?feature=share"
        ),
        "https://www.youtube.com/playlist?list=PLmusic456"
    );
    assert_eq!(
        extract_apple_music_id("https://music.apple.com/us/album/census-designated/1702945791"),
        Some("1702945791".to_string())
    );
    assert_eq!(
        extract_apple_music_id(
            "https://music.apple.com/us/album/census-designated/1702945791?i=1702945795"
        ),
        Some("1702945795".to_string())
    );
}

#[test]
fn test_v1_1_apple_music_serialized_server_data_and_json_ld() {
    let ssr_html = r#"<html><head><title>Late Night Drive - Apple Music</title></head><body>
    <script type="application/json" id="serialized-server-data">
    [{"data":{"sections":[
        {"items":[{"itemKind":"playlistDetailHeader","title":"Late Night Drive"}]},
        {"items":[
            {"itemKind":"trackLockup","title":"Backseat Girl","artistName":"Jane Remover","albumName":"Census Designated","duration":252000},
            {"itemKind":"trackLockup","title":"Lips","subtitleLinks":[{"title":"Jane Remover"}],"tertiaryLinks":[{"title":"Census Designated"}],"durationInMillis":195000}
        ]}
    ]}}]
    </script></body></html>"#;

    let parsed = parse_apple_music_html(ssr_html).expect("SSR Apple Music parse must succeed");
    assert_eq!(parsed.name, "Late Night Drive");
    assert_eq!(parsed.tracks.len(), 2);
    assert_eq!(parsed.tracks[0].title, "Backseat Girl");
    assert_eq!(parsed.tracks[0].artist, "Jane Remover");
    assert_eq!(parsed.tracks[0].duration_secs, Some(252));
    assert_eq!(parsed.tracks[1].title, "Lips");
    assert_eq!(parsed.tracks[1].artist, "Jane Remover");
    assert_eq!(parsed.tracks[1].duration_secs, Some(195));

    let ld_html = r#"<html><head><script type="application/ld+json">
    {"@type":"MusicPlaylist","name":"Gym Mix","track":[
        {"@type":"MusicRecording","name":"Fling","byArtist":{"name":"Jane Remover"},"duration":"PT3M44S"}
    ]}</script></head></html>"#;
    let ld_parsed =
        parse_apple_music_html(ld_html).expect("JSON-LD Apple Music parse must succeed");
    assert_eq!(ld_parsed.name, "Gym Mix");
    assert_eq!(ld_parsed.tracks.len(), 1);
    assert_eq!(ld_parsed.tracks[0].title, "Fling");
    assert_eq!(ld_parsed.tracks[0].artist, "Jane Remover");
    assert_eq!(ld_parsed.tracks[0].duration_secs, Some(224));
}

#[test]
fn test_v1_1_spotify_initial_state_base64_and_web_api_pagination_json() {
    // Base64 of {"data":{"entity":{"name":"Base64 Mix","trackList":[{"title":"Video","subtitle":"Jane Remover","duration":268000}]}}}
    let b64_json = "eyJkYXRhIjp7ImVudGl0eSI6eyJuYW1lIjoiQmFzZTY0IE1peCIsInRyYWNrTGlzdCI6W3sidGl0bGUiOiJWaWRlbyIsInN1YnRpdGxlIjoiSmFuZSBSZW1vdmVyIiwiZHVyYXRpb24iOjI2ODAwMH1dfX19";
    let html = format!(
        r#"<html><script id="initial-state" type="text/plain">{}</script></html>"#,
        b64_json
    );
    let parsed =
        parse_spotify_embed_html(&html).expect("initial-state base64 Spotify parse must succeed");
    assert_eq!(parsed.name, "Base64 Mix");
    assert_eq!(parsed.tracks.len(), 1);
    assert_eq!(parsed.tracks[0].title, "Video");
    assert_eq!(parsed.tracks[0].artist, "Jane Remover");
    assert_eq!(parsed.tracks[0].duration_secs, Some(268));

    let web_api_json = r#"{
        "items": [
            {"track": {"name": "Holding a Leech", "duration_ms": 210000, "artists": [{"name": "Jane Remover"}], "album": {"name": "Census Designated"}, "external_urls": {"spotify": "https://open.spotify.com/track/abc"}}},
            {"track": null}
        ],
        "next": "https://api.spotify.com/v1/playlists/123/tracks?offset=100&limit=100"
    }"#;
    let (tracks, next) = parse_spotify_web_api_tracks_json(web_api_json, "Fallback", 0).unwrap();
    assert_eq!(tracks.len(), 1);
    assert_eq!(tracks[0].title, "Holding a Leech");
    assert_eq!(tracks[0].artist, "Jane Remover");
    assert_eq!(tracks[0].duration_secs, Some(210));
    assert!(next.is_some());
}

#[test]
fn test_v1_1_youtube_pure_http_initial_data_scraper() {
    let yt_html = r#"<html><head><title>Lo-Fi Mix - YouTube</title></head><body><script>
    var ytInitialData = {
        "metadata": {"playlistMetadataRenderer": {"title": "Lo-Fi Focus Beats"}},
        "contents": {"items": [
            {"playlistVideoRenderer": {
                "videoId": "vid001",
                "title": {"runs": [{"text": "Nujabes - Feather"}]},
                "shortBylineText": {"runs": [{"text": "Nujabes - Topic"}]},
                "lengthSeconds": "175"
            }},
            {"playlistVideoRenderer": {
                "videoId": "vid002",
                "title": {"simpleText": "[Private video]"},
                "shortBylineText": {"runs": [{"text": "Unknown"}]}
            }},
            {"playlistVideoRenderer": {
                "videoId": "vid003",
                "title": {"runs": [{"text": "Aruarian Dance"}]},
                "shortBylineText": {"runs": [{"text": "Nujabes - Topic"}]},
                "lengthSeconds": "250"
            }}
        ]}
    };
    </script></body></html>"#;

    let parsed =
        parse_youtube_initial_data_html(yt_html).expect("ytInitialData parse must succeed");
    assert_eq!(parsed.name, "Lo-Fi Focus Beats");
    assert_eq!(parsed.tracks.len(), 2);
    assert_eq!(parsed.tracks[0].artist, "Nujabes");
    assert_eq!(parsed.tracks[0].title, "Feather");
    assert_eq!(parsed.tracks[0].duration_secs, Some(175));
    assert_eq!(
        parsed.tracks[0].source_url.as_deref(),
        Some("https://www.youtube.com/watch?v=vid001")
    );
    assert_eq!(parsed.tracks[1].artist, "Nujabes");
    assert_eq!(parsed.tracks[1].title, "Aruarian Dance");
}

#[test]
fn test_v1_2_1_youtube_music_multi_renderer_and_list_id() {
    assert_eq!(
        extract_youtube_list_id("https://music.youtube.com/playlist?list=OLAK5uy_abc123&si=xyz"),
        Some("OLAK5uy_abc123".to_string())
    );

    let ytm_json = serde_json::json!({
        "header": {
            "musicDetailHeaderRenderer": {
                "title": { "runs": [{ "text": "Midnight Synths" }] }
            }
        },
        "contents": {
            "items": [
                {
                    "musicResponsiveListItemRenderer": {
                        "playlistItemData": { "videoId": "ytm001" },
                        "flexColumns": [
                            { "musicResponsiveListItemFlexColumnRenderer": { "text": { "runs": [{ "text": "Nightcall" }] } } },
                            { "musicResponsiveListItemFlexColumnRenderer": { "text": { "runs": [{ "text": "Kavinsky" }] } } }
                        ],
                        "fixedColumns": [
                            { "musicResponsiveListItemFixedColumnRenderer": { "text": { "runs": [{ "text": "4:18" }] } } }
                        ]
                    }
                },
                {
                    "playlistPanelVideoRenderer": {
                        "videoId": "ytm002",
                        "title": { "runs": [{ "text": "Resonance" }] },
                        "shortBylineText": { "runs": [{ "text": "HOME - Topic" }] },
                        "lengthText": { "simpleText": "3:32" }
                    }
                }
            ]
        }
    });

    let parsed =
        parse_youtube_initial_data_json(&ytm_json, "Fallback").expect("YTM parse must succeed");
    assert_eq!(parsed.name, "Midnight Synths");
    assert_eq!(parsed.tracks.len(), 2);
    assert_eq!(parsed.tracks[0].title, "Nightcall");
    assert_eq!(parsed.tracks[0].artist, "Kavinsky");
    assert_eq!(parsed.tracks[0].duration_secs, Some(258));
    assert_eq!(parsed.tracks[1].title, "Resonance");
    assert_eq!(parsed.tracks[1].artist, "HOME");
    assert_eq!(parsed.tracks[1].duration_secs, Some(212));
}
