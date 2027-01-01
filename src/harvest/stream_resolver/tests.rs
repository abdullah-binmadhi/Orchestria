use std::fs;
use std::path::Path;
use std::process::Command;
use std::time::UNIX_EPOCH;

use super::*;

#[test]
fn test_normalize_query() {
    assert_eq!(
        normalize_query("  The Weeknd - Blinding Lights!  "),
        "the weeknd - blinding lights"
    );
    assert_eq!(
        normalize_query("Daft Punk / Voyager (Official)"),
        "daft punk voyager official"
    );
}

#[test]
fn test_cache_store_in_memory() {
    let mut store = StreamCacheStore::default();
    let entry = CachedStreamEntry {
        query_key: "Daft Punk - One More Time".to_string(),
        video_id: "FGBhQbmPwH8".to_string(),
        title: "One More Time".to_string(),
        artist: "Daft Punk".to_string(),
        duration_secs: 320,
        format: "Opus 160 kbps · 48 kHz".to_string(),
        quality_tier: AudioQualityTier::CloudOpus160,
        probe_schema_version: STREAM_CACHE_PROBE_SCHEMA_VERSION,
        media: Some(MediaProperties {
            codec: Some("Opus".to_string()),
            container: Some("Ogg".to_string()),
            sample_rate_hz: Some(48000),
            bit_depth: None,
            bitrate_kbps: Some(160),
            channels: Some(2),
            duration_secs: Some(320),
            is_lossless: Some(false),
        }),
        timestamp_secs: 1000,
    };

    store.insert(entry);
    let found = store.get("daft punk - one more time");
    assert!(found.is_some());
    assert_eq!(found.unwrap().video_id, "FGBhQbmPwH8");
    assert_eq!(found.unwrap().quality_tier, AudioQualityTier::CloudOpus160);
}

#[test]
fn test_audio_quality_tier_hierarchy_and_properties() {
    assert!(AudioQualityTier::HiResFlac24.is_lossless());
    assert!(AudioQualityTier::CdFlac16.is_lossless());
    assert!(!AudioQualityTier::StudioLossy320.is_lossless());
    assert!(!AudioQualityTier::CloudOpus160.is_lossless());
    assert!(!AudioQualityTier::CloudAac128.is_lossless());

    assert_eq!(AudioQualityTier::HiResFlac24.sample_rate_hz(), 96000);
    assert_eq!(AudioQualityTier::CloudOpus160.sample_rate_hz(), 48000);
    assert_eq!(AudioQualityTier::StudioLossy320.nominal_bitrate_kbps(), 320);
    assert_eq!(AudioQualityTier::CloudOpus160.nominal_bitrate_kbps(), 160);

    assert!(AudioQualityTier::HiResFlac24 < AudioQualityTier::CdFlac16);
    assert!(AudioQualityTier::CdFlac16 < AudioQualityTier::StudioLossy320);
    assert!(AudioQualityTier::StudioLossy320 < AudioQualityTier::CloudOpus160);
}

#[test]
fn test_v1_2_1_stream_cache_dir_and_lru_prune() {
    let dir = stream_cache_dir();
    assert!(dir.ends_with("streams"));
    assert!(dir.exists());

    let unique = format!(
        "orchestria_lru_test_{}",
        std::time::SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    );
    let test_dir = std::env::temp_dir().join(unique);
    fs::create_dir_all(&test_dir).unwrap();

    let unrelated = test_dir.join("personal.opus");
    fs::write(&unrelated, b"keep").unwrap();
    let f1 = test_dir.join("orchestria_stream_old.opus");
    let f2 = test_dir.join("orchestria_stream_mid.opus");
    let f3 = test_dir.join("orchestria_stream_new.opus");
    fs::write(&f1, vec![1u8; 60]).unwrap();
    std::thread::sleep(std::time::Duration::from_millis(15));
    fs::write(&f2, vec![2u8; 60]).unwrap();
    std::thread::sleep(std::time::Duration::from_millis(15));
    fs::write(&f3, vec![3u8; 60]).unwrap();

    // Total = 180 bytes, max = 120 bytes -> oldest (f1) must be evicted
    let evicted = prune_stream_cache_in(&test_dir, 120);
    assert_eq!(evicted, 1);
    assert_eq!(fs::read(unrelated).unwrap(), b"keep");
    assert!(!f1.exists());
    assert!(f2.exists());
    assert!(f3.exists());

    let _ = fs::remove_dir_all(&test_dir);
}

fn has_ffmpeg_and_ffprobe() -> bool {
    Command::new("ffmpeg")
        .arg("-version")
        .output()
        .map(|o| o.status.success())
        .unwrap_or(false)
        && Command::new("ffprobe")
            .arg("-version")
            .output()
            .map(|o| o.status.success())
            .unwrap_or(false)
}

fn ffprobe_json(path: &Path) -> serde_json::Value {
    let out = Command::new("ffprobe")
        .args([
            "-v",
            "error",
            "-select_streams",
            "a:0",
            "-show_entries",
            "format=format_name,bit_rate:stream=codec_name,sample_rate,bits_per_raw_sample,bits_per_sample,bit_rate,channels",
            "-of",
            "json",
        ])
        .arg(path)
        .output()
        .expect("ffprobe must run");
    assert!(out.status.success(), "ffprobe failed on {:?}", path);
    serde_json::from_slice(&out.stdout).expect("valid ffprobe json")
}

#[test]
fn test_media_probe_matches_ffprobe_across_four_mislabeled_fixtures_and_cache_paths() {
    if !has_ffmpeg_and_ffprobe() {
        return;
    }

    let unique = format!(
        "orchestria_media_probe_{}_{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    );
    let root = std::env::temp_dir().join(unique);
    let current_cache = root.join("current_cache");
    let legacy_cache = root.join("legacy_cache");
    fs::create_dir_all(&current_cache).unwrap();
    fs::create_dir_all(&legacy_cache).unwrap();

    // 1. Long 16-bit 44.1 kHz FLAC strictly > 30 MB (baseline falsely called it 24-BIT HI-RES FLAC).
    // Independent stereo white noise is incompressible so ~190s at 44.1 kHz s16 exceeds 33 MB.
    let long16_name = crate::harvest::yt_dlp::sanitize_filename("Probe Artist - Long 16bit");
    let long16_path = current_cache.join(format!("orchestria_stream_{}.flac", long16_name));
    let st = Command::new("ffmpeg")
        .args([
            "-y",
            "-v",
            "error",
            "-f",
            "lavfi",
            "-i",
            "anoisesrc=d=195:c=white:r=44100:a=0.8:s=11",
            "-f",
            "lavfi",
            "-i",
            "anoisesrc=d=195:c=white:r=44100:a=0.8:s=29",
            "-filter_complex",
            "[0:a][1:a]amerge=inputs=2[a]",
            "-map",
            "[a]",
            "-sample_fmt",
            "s16",
            "-compression_level",
            "0",
        ])
        .arg(&long16_path)
        .status()
        .expect("ffmpeg long 16-bit flac");
    assert!(st.success());
    let long16_size = fs::metadata(&long16_path).unwrap().len();
    assert!(
        long16_size > 30_000_000,
        "fixture must exceed 30 MB to exercise the old size heuristic (got {} bytes)",
        long16_size
    );

    // Short 16-bit 44.1 kHz FLAC in legacy cache to verify identical label across duration & cache path
    let short16_name = crate::harvest::yt_dlp::sanitize_filename("Probe Artist - Short 16bit");
    let short16_path = legacy_cache.join(format!("orchestria_stream_{}.flac", short16_name));
    let st = Command::new("ffmpeg")
        .args([
            "-y",
            "-v",
            "error",
            "-f",
            "lavfi",
            "-i",
            "sine=frequency=440:sample_rate=44100:duration=1",
            "-ac",
            "2",
            "-sample_fmt",
            "s16",
        ])
        .arg(&short16_path)
        .status()
        .expect("ffmpeg short 16-bit flac");
    assert!(st.success());

    // 2. Short 24-bit 96 kHz FLAC strictly < 30 MB (baseline falsely called it 16-BIT CD FLAC)
    let short24_name = crate::harvest::yt_dlp::sanitize_filename("Probe Artist - Short 24bit");
    let short24_path = legacy_cache.join(format!("orchestria_stream_{}.flac", short24_name));
    let st = Command::new("ffmpeg")
        .args([
            "-y",
            "-v",
            "error",
            "-f",
            "lavfi",
            "-i",
            "sine=frequency=1000:sample_rate=96000:duration=2",
            "-ac",
            "2",
            "-sample_fmt",
            "s32",
            "-bits_per_raw_sample",
            "24",
        ])
        .arg(&short24_path)
        .status()
        .expect("ffmpeg short 24-bit flac");
    assert!(st.success());
    assert!(fs::metadata(&short24_path).unwrap().len() < 30_000_000);

    // 3. Short 320 kbps MP3 (< 6 MB; baseline falsely called it 160K CLOUD OPUS)
    let mp3_name = crate::harvest::yt_dlp::sanitize_filename("Probe Artist - Short 320 MP3");
    let mp3_path = current_cache.join(format!("orchestria_stream_{}.mp3", mp3_name));
    let st = Command::new("ffmpeg")
        .args([
            "-y",
            "-v",
            "error",
            "-f",
            "lavfi",
            "-i",
            "sine=frequency=1000:sample_rate=44100:duration=2",
            "-ac",
            "2",
            "-c:a",
            "libmp3lame",
            "-b:a",
            "320k",
        ])
        .arg(&mp3_path)
        .status()
        .expect("ffmpeg 320k mp3");
    assert!(st.success());
    assert!(fs::metadata(&mp3_path).unwrap().len() < 6_000_000);

    // 4. 128 kbps AAC in M4A (baseline falsely called it 160K CLOUD OPUS)
    let aac_name = crate::harvest::yt_dlp::sanitize_filename("Probe Artist - Short 128 AAC");
    let aac_path = legacy_cache.join(format!("orchestria_stream_{}.m4a", aac_name));
    let st = Command::new("ffmpeg")
        .args([
            "-y",
            "-v",
            "error",
            "-f",
            "lavfi",
            "-i",
            "sine=frequency=1000:sample_rate=44100:duration=2",
            "-ac",
            "2",
            "-c:a",
            "aac",
            "-b:a",
            "128k",
        ])
        .arg(&aac_path)
        .status()
        .expect("ffmpeg 128k aac");
    assert!(st.success());

    let dirs = [current_cache.as_path(), legacy_cache.as_path()];

    // Verify Long 16-bit FLAC (> 30 MB) against FFprobe
    let (_, p_long16, tier_long16, lbl_long16) =
        StreamResolver::find_cached_audio_in_dirs(&dirs, "", "Probe Artist", "Long 16bit")
            .expect("must locate long 16-bit FLAC");
    let ff_long16 = ffprobe_json(&long16_path);
    assert_eq!(ff_long16["streams"][0]["codec_name"], "flac");
    assert_eq!(ff_long16["streams"][0]["bits_per_raw_sample"], "16");
    assert_eq!(p_long16.codec.as_deref(), Some("FLAC"));
    assert_eq!(p_long16.container.as_deref(), Some("FLAC"));
    assert_eq!(p_long16.bit_depth, Some(16));
    assert_eq!(p_long16.sample_rate_hz, Some(44100));
    assert_eq!(tier_long16, AudioQualityTier::CdFlac16);
    assert_eq!(lbl_long16, "FLAC 16-bit · 44.1 kHz");

    // Verify identical label across different durations and cache paths (current vs legacy)
    let (_, p_short16, tier_short16, lbl_short16) =
        StreamResolver::find_cached_audio_in_dirs(&dirs, "", "Probe Artist", "Short 16bit")
            .expect("must locate short 16-bit FLAC in legacy cache");
    assert_eq!(tier_short16, tier_long16);
    assert_eq!(lbl_short16, lbl_long16);
    assert_eq!(p_short16.short_label(), p_long16.short_label());

    // Verify Short 24-bit FLAC (< 30 MB) against FFprobe
    let (_, p_short24, tier_short24, lbl_short24) =
        StreamResolver::find_cached_audio_in_dirs(&dirs, "", "Probe Artist", "Short 24bit")
            .expect("must locate short 24-bit FLAC");
    let ff_short24 = ffprobe_json(&short24_path);
    assert_eq!(ff_short24["streams"][0]["codec_name"], "flac");
    assert_eq!(ff_short24["streams"][0]["bits_per_raw_sample"], "24");
    assert_eq!(p_short24.codec.as_deref(), Some("FLAC"));
    assert_eq!(p_short24.bit_depth, Some(24));
    assert_eq!(p_short24.sample_rate_hz, Some(96000));
    assert_eq!(tier_short24, AudioQualityTier::HiResFlac24);
    assert_eq!(lbl_short24, "FLAC 24-bit · 96 kHz");

    // Verify Short 320 kbps MP3 against FFprobe
    let (_, p_mp3, tier_mp3, lbl_mp3) =
        StreamResolver::find_cached_audio_in_dirs(&dirs, "", "Probe Artist", "Short 320 MP3")
            .expect("must locate short 320k MP3");
    let ff_mp3 = ffprobe_json(&mp3_path);
    assert_eq!(ff_mp3["streams"][0]["codec_name"], "mp3");
    assert_eq!(p_mp3.codec.as_deref(), Some("MP3"));
    assert_eq!(p_mp3.bit_depth, None);
    assert_eq!(p_mp3.sample_rate_hz, Some(44100));
    assert_eq!(p_mp3.bitrate_kbps, Some(320));
    assert_eq!(tier_mp3, AudioQualityTier::StudioLossy320);
    assert_eq!(lbl_mp3, "MP3 320 kbps · 44.1 kHz");

    // Verify 128 kbps AAC against FFprobe
    let (_, p_aac, tier_aac, lbl_aac) =
        StreamResolver::find_cached_audio_in_dirs(&dirs, "", "Probe Artist", "Short 128 AAC")
            .expect("must locate 128k AAC");
    let ff_aac = ffprobe_json(&aac_path);
    assert_eq!(ff_aac["streams"][0]["codec_name"], "aac");
    let ff_aac_kbps = ff_aac["streams"][0]["bit_rate"]
        .as_str()
        .and_then(|s| s.parse::<u64>().ok())
        .map(|b| ((b + 500) / 1000) as u32)
        .unwrap_or(128);
    assert_eq!(p_aac.codec.as_deref(), Some("AAC"));
    assert_eq!(p_aac.container.as_deref(), Some("M4A"));
    assert_eq!(p_aac.bit_depth, None);
    assert_eq!(p_aac.sample_rate_hz, Some(44100));
    let measured_aac_kbps = p_aac.bitrate_kbps.expect("AAC bitrate must be measured");
    assert!(
        measured_aac_kbps.abs_diff(ff_aac_kbps) <= 12,
        "AAC bitrate {} kbps should match ffprobe {} kbps",
        measured_aac_kbps,
        ff_aac_kbps
    );
    assert_eq!(tier_aac, AudioQualityTier::CloudAac128);
    assert!(lbl_aac.starts_with("AAC ") && lbl_aac.contains("44.1 kHz"));

    // Verify tagger shares the exact same probe values
    let tag_info = crate::harvest::tagger::read_tags(&short24_path).expect("tagger read_tags");
    assert_eq!(tag_info.codec.as_deref(), Some("FLAC"));
    assert_eq!(tag_info.bit_depth, Some(24));
    assert_eq!(tag_info.sample_rate, Some(96000));

    // When both locations contain the same key, prefer the current cache.
    let duplicate = current_cache.join(short16_path.file_name().unwrap());
    fs::copy(&short16_path, &duplicate).unwrap();
    let (chosen, ..) =
        StreamResolver::find_cached_audio_in_dirs(&dirs, "", "Probe Artist", "Short 16bit")
            .unwrap();
    assert_eq!(chosen, duplicate);

    // Verify legacy pre-v2 inferred cache invalidation and lazy re-probing
    let cache_json_path = root.join("legacy_stream_cache.json");
    let legacy_json = serde_json::json!({
        "entries": {
            "probe artist - long 16bit": {
                "query_key": "Probe Artist - Long 16bit",
                "video_id": long16_name,
                "title": "Long 16bit",
                "artist": "Probe Artist",
                "duration_secs": 0,
                "format": "24-BIT HI-RES FLAC",
                "quality_tier": "HiResFlac24",
                "timestamp_secs": 12345
            }
        }
    });
    fs::write(
        &cache_json_path,
        serde_json::to_string_pretty(&legacy_json).unwrap(),
    )
    .unwrap();

    let mut loaded = StreamCacheStore::load_from_path(&cache_json_path);
    let stale = loaded.get("Probe Artist - Long 16bit").unwrap();
    assert!(
        !stale.has_verified_probe(),
        "Legacy inferred entry must be invalidated on load"
    );
    assert_eq!(stale.quality_tier, AudioQualityTier::Unknown);
    assert_eq!(stale.format, "Unknown");
    assert!(stale.media.is_none());

    let reprobed = loaded
        .get_or_reprobe("Probe Artist - Long 16bit", &long16_path)
        .expect("lazy re-probe must succeed");
    assert_eq!(reprobed.bit_depth, Some(16));
    let refreshed = loaded.get("Probe Artist - Long 16bit").unwrap();
    assert!(refreshed.has_verified_probe());
    assert_eq!(refreshed.quality_tier, AudioQualityTier::CdFlac16);
    assert_eq!(refreshed.format, "FLAC 16-bit · 44.1 kHz");

    // Verify unavailable properties display as Unknown
    let empty = MediaProperties::default();
    assert_eq!(empty.format_label(), "Unknown");
    assert_eq!(empty.short_label(), "Unknown");
    assert_eq!(empty.quality_tier(), AudioQualityTier::Unknown);

    let partial = MediaProperties {
        codec: Some("Opus".to_string()),
        is_lossless: Some(false),
        ..Default::default()
    };
    assert_eq!(partial.format_label(), "Opus Unknown kbps · Unknown rate");
    assert_eq!(partial.short_label(), "Opus (Unknown kbps)");

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn describe_playback_source_and_parse_alt_matches() {
    let p = Path::new("/tmp/orchestria_stream_daft_punk_one_more_time.opus");
    let (src_live, rec_live) = describe_playback_source("Daft Punk - One More Time", p, false);
    assert_eq!(src_live, "YouTube Search (yt-dlp)");
    assert_eq!(rec_live, "daft_punk_one_more_time");

    let (src_cache, _) =
        describe_playback_source("https://www.youtube.com/watch?v=abc123", p, true);
    assert_eq!(src_cache, "YouTube Audio (yt-dlp) · local cache");

    let sample_json = concat!(
        r#"{"id":"vid1","title":"Song (Album)","uploader":"Official","duration":210.4,"webpage_url":"https://www.youtube.com/watch?v=vid1"}"#,
        "\n",
        "not json\n",
        r#"{"id":"vid2","title":"Song (Live)","channel":"LiveCh","duration":245,"url":"vid2"}"#,
    );
    let parsed = parse_ytdlp_search_json_lines(sample_json);
    assert_eq!(parsed.len(), 2);
    assert_eq!(parsed[0].id, "vid1");
    assert_eq!(parsed[0].duration_secs, Some(210));
    assert_eq!(parsed[1].url, "https://www.youtube.com/watch?v=vid2");
    assert_eq!(parsed[1].uploader, "LiveCh");
}

#[test]
fn symphonia_duration_secs_respects_container_time_base() {
    use symphonia::core::codecs::CodecParameters;
    use symphonia::core::units::TimeBase;

    // MKV / WebM uses timestamp_scale = 1_000_000 ns (1 ms ticks) while sample_rate is 48 kHz.
    // Dividing n_frames by sample_rate wrongly yielded 210_000 / 48_000 = 4.375s ("00:04").
    let mut webm_cp = CodecParameters::new();
    webm_cp
        .with_sample_rate(48_000)
        .with_time_base(TimeBase::new(1_000_000, 1_000_000_000))
        .with_n_frames(210_000);
    let webm_dur = symphonia_duration_secs(&webm_cp).expect("webm duration");
    assert!(
        (webm_dur - 210.0).abs() < 0.01,
        "WebM/MKV duration must use time_base (expected 210s, got {})",
        webm_dur
    );

    // MP4 with 90 kHz timescale and 44.1 kHz audio.
    let mut mp4_cp = CodecParameters::new();
    mp4_cp
        .with_sample_rate(44_100)
        .with_time_base(TimeBase::new(1, 90_000))
        .with_n_frames(18_000_000);
    let mp4_dur = symphonia_duration_secs(&mp4_cp).expect("mp4 duration");
    assert!(
        (mp4_dur - 200.0).abs() < 0.01,
        "MP4 duration must use mdhd time_base (expected 200s, got {})",
        mp4_dur
    );
}

#[test]
fn probe_media_webm_opus_reports_exact_duration_for_short_and_long_tracks() {
    if !has_ffmpeg_and_ffprobe() {
        return;
    }

    let unique = format!(
        "orchestria_webm_dur_probe_{}_{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    );
    let root = std::env::temp_dir().join(unique);
    fs::create_dir_all(&root).unwrap();

    for target_secs in [45u64, 200u64] {
        let path = root.join(format!("orchestria_stream_test_{}s.webm", target_secs));
        let st = Command::new("ffmpeg")
            .args([
                "-y",
                "-v",
                "error",
                "-f",
                "lavfi",
                "-i",
                &format!("sine=frequency=440:sample_rate=48000:duration={}", target_secs),
                "-ac",
                "2",
                "-c:a",
                "libopus",
                "-b:a",
                "32k",
            ])
            .arg(&path)
            .status()
            .expect("ffmpeg webm opus");
        assert!(st.success(), "ffmpeg must create {}s webm fixture", target_secs);

        let props = probe_media(&path).expect("probe_media must succeed on webm opus");
        let dur = props.duration_secs.expect("duration_secs must be present");
        assert!(
            dur.abs_diff(target_secs) <= 2,
            "WebM/Opus {}s track probed as {}s (regression to ~00:04 bug!)",
            target_secs,
            dur
        );
    }

    let _ = fs::remove_dir_all(&root);
}
