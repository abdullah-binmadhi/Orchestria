use super::*;

#[test]
fn test_parse_semver_basic() {
    assert_eq!(parse_semver("0.2.0"), (0, 2, 0));
    assert_eq!(parse_semver("v0.2.1"), (0, 2, 1));
    assert_eq!(parse_semver("1.0.0-beta"), (1, 0, 0));
    assert_eq!(parse_semver("v0.2.0-rolling"), (0, 2, 0));
}

#[test]
fn test_is_newer_version_comparisons() {
    assert!(is_newer_version("0.2.0", "0.2.1"));
    assert!(is_newer_version("0.2.0", "v0.3.0"));
    assert!(is_newer_version("0.2.0", "1.0.0"));
    assert!(!is_newer_version("0.2.1", "0.2.0"));
    assert!(!is_newer_version("0.2.0", "0.2.0"));
    assert!(!is_newer_version("1.0.0", "0.9.9"));
}

#[test]
fn checksum_urls_sit_next_to_the_archive() {
    let (sums, sig) =
        checksum_urls("https://example.com/releases/download/v1/orchestria-linux-x86_64.tar.gz")
            .expect("release asset URL");
    assert_eq!(sums, "https://example.com/releases/download/v1/SHA256SUMS");
    assert_eq!(
        sig,
        "https://example.com/releases/download/v1/SHA256SUMS.minisig"
    );
}

#[test]
fn test_embedded_minisign_public_key_is_valid() {
    assert!(!UPDATE_PUBLIC_KEY.trim().is_empty());
    let pk = minisign_verify::PublicKey::from_base64(UPDATE_PUBLIC_KEY);
    assert!(
        pk.is_ok(),
        "Embedded UPDATE_PUBLIC_KEY must be a valid Ed25519 Minisign public key: {:?}",
        pk.err()
    );
}

#[test]
fn test_expected_asset_name_not_empty() {
    let asset = expected_asset_name();
    assert!(!asset.is_empty());
    assert!(asset.contains("orchestria"));
}

#[test]
fn test_extract_release_markers() {
    let body = "\
<!-- orchestria-sha:005bd19a1b2c3d4e5f60718293a4b5c6d7e8f9a0 -->
<!-- orchestria-ts:1763830000 -->
<!-- orchestria-driver-ver:2 -->
## What's Changed
";
    assert_eq!(
        extract_release_sha(Some(body)).as_deref(),
        Some("005bd19a1b2c3d4e5f60718293a4b5c6d7e8f9a0")
    );
    assert_eq!(extract_release_timestamp(Some(body)), Some(1763830000));
    assert_eq!(extract_release_driver_version(Some(body)), Some(2));
}

#[test]
fn test_evaluate_release_update_detects_rolling_sha_change() {
    let release = GitHubRelease {
        tag_name: "v0.2.0-rolling".to_string(),
        name: Some("Orchestria Rolling Build".to_string()),
        body: Some(
            "<!-- orchestria-sha:bbbbbbb222222233333334444444555555566666 -->\n<!-- orchestria-ts:2000 -->\n- feat(audio): zero-dot SHM capture"
                .to_string(),
        ),
        assets: vec![],
    };

    // Different SHA + newer timestamp on same SemVer -> has_update = true
    let info = evaluate_release_update(
        &release,
        "0.2.0",
        "aaaaaaa111111122222223333333444444455555",
        1000,
        "orchestria-macos-arm64.tar.gz",
        false,
    );
    assert!(info.has_update);
    assert_eq!(info.display_version(), "0.2.0 (bbbbbbb)");

    // Identical SHA -> has_update = false
    let same = evaluate_release_update(
        &release,
        "0.2.0",
        "bbbbbbb222222233333334444444555555566666",
        2000,
        "orchestria-macos-arm64.tar.gz",
        false,
    );
    assert!(!same.has_update);

    // Older remote timestamp -> anti-downgrade guard keeps has_update = false
    let older_ts = evaluate_release_update(
        &release,
        "0.2.0",
        "aaaaaaa111111122222223333333444444455555",
        3000,
        "orchestria-macos-arm64.tar.gz",
        false,
    );
    assert!(!older_ts.has_update);

    // Non-empty assets missing target platform archive -> has_update = false
    let mut wrong_arch_rel = release.clone();
    wrong_arch_rel.assets = vec![GitHubAsset {
        name: "orchestria-linux-x86_64.tar.gz".to_string(),
        browser_download_url: "https://example.com/orchestria-linux-x86_64.tar.gz".to_string(),
    }];
    let missing_arch = evaluate_release_update(
        &wrong_arch_rel,
        "0.2.0",
        "aaaaaaa111111122222223333333444444455555",
        1000,
        "orchestria-linux-arm64.tar.gz",
        false,
    );
    assert!(!missing_arch.has_update);

    #[cfg(all(target_os = "linux", target_arch = "aarch64"))]
    assert_eq!(expected_asset_name(), "orchestria-linux-arm64.tar.gz");
}

#[test]
fn test_simplify_release_notes_translates_jargon_into_plain_english() {
    let raw = "\
<!-- orchestria-sha:005bd19a1b2c3d4e5f60718293a4b5c6d7e8f9a0 -->
## What's Changed
* Merge pull request #3 from abdullah-binmadhi/fix/model-download-parallel
* chore(ci): update cache key
* feat(audio): zero-dot SHM HAL v2 without orange dot (#4)
* fix(streamer): restore AirPods output when input_capture is toggled off with X key
* feat(dsp): improve biquad crossfader and DAC enhancer clarity
* Simple: Added a friendly popup showing what changed after every update
";
    let notes = simplify_release_notes(raw);
    assert!(!notes.is_empty());
    assert!(notes.len() <= 5);
    // Should contain no merge/chore lines and no raw jargon like `input_capture` or `SHM`
    for bullet in &notes {
        assert!(
            bullet.starts_with("[NEW]")
                || bullet.starts_with("[FIXED]")
                || bullet.starts_with("[IMPROVED]"),
            "Unexpected bullet format: {}",
            bullet
        );
        assert!(!bullet.contains("Merge pull request"));
        assert!(!bullet.contains("input_capture"));
    }
    assert!(notes
        .iter()
        .any(|b| b.contains("orange microphone indicator")));
    assert!(notes
        .iter()
        .any(|b| b.contains("friendly popup showing what changed")));
}

#[test]
fn test_post_update_welcome_persistence_roundtrip() {
    let tmp = std::env::temp_dir().join(format!(
        "orchestria_welcome_test_{}.json",
        std::process::id()
    ));
    let _ = std::fs::remove_file(&tmp);

    let info = UpdateInfo {
        current_version: "0.2.0".to_string(),
        latest_version: "v0.2.0-rolling".to_string(),
        has_update: true,
        download_url: "https://example.com/orchestria.tar.gz".to_string(),
        release_name: "Rolling".to_string(),
        release_notes: String::new(),
        remote_sha: Some("abcdef1234567890".to_string()),
        simple_notes: vec!["[NEW] Cleaner system-wide sound.".to_string()],
        is_homebrew: false,
        install_channel: InstallChannel::Standalone,
        driver_version: Some(2),
    };

    record_pending_post_update_welcome_at(&tmp, &info).expect("record welcome");
    let (label, notes) = take_post_update_welcome_at(&tmp).expect("first take returns welcome");
    assert_eq!(label, "0.2.0 (abcdef1)");
    assert_eq!(notes, vec!["[NEW] Cleaner system-wide sound.".to_string()]);

    // Second take returns None so the popup only displays once
    assert!(take_post_update_welcome_at(&tmp).is_none());
    let _ = std::fs::remove_file(&tmp);
}

#[test]
fn test_native_magic_validation() {
    #[cfg(target_os = "macos")]
    {
        assert!(has_valid_native_magic(&[0xCF, 0xFA, 0xED, 0xFE]));
        assert!(has_valid_native_magic(&[0xCA, 0xFE, 0xBA, 0xBE]));
        assert!(!has_valid_native_magic(b"<!DO"));
    }
    #[cfg(target_os = "linux")]
    {
        assert!(has_valid_native_magic(&[0x7F, b'E', b'L', b'F']));
        assert!(!has_valid_native_magic(b"<!DO"));
        #[cfg(target_arch = "aarch64")]
        {
            let mut x64 = [0u8; 20];
            x64[0..4].copy_from_slice(&[0x7F, b'E', b'L', b'F']);
            x64[18..20].copy_from_slice(&62u16.to_le_bytes());
            assert!(!has_valid_native_magic(&x64));

            let mut arm64 = [0u8; 20];
            arm64[0..4].copy_from_slice(&[0x7F, b'E', b'L', b'F']);
            arm64[18..20].copy_from_slice(&183u16.to_le_bytes());
            assert!(has_valid_native_magic(&arm64));
        }
    }
    #[cfg(target_os = "windows")]
    {
        assert!(has_valid_native_magic(b"MZ\x90\x00"));
        assert!(!has_valid_native_magic(b"<!DO"));
    }
}

#[test]
fn test_clean_relaunch_exe_path_strips_linux_deleted_suffix() {
    assert_eq!(
        clean_relaunch_exe_path(PathBuf::from("/home/user/.local/bin/orchestria (deleted)")),
        PathBuf::from("/home/user/.local/bin/orchestria")
    );
    assert_eq!(
        clean_relaunch_exe_path(PathBuf::from("/home/user/.local/bin/orchestria")),
        PathBuf::from("/home/user/.local/bin/orchestria")
    );
}

#[test]
fn test_install_channel_classification_and_rolling_gate() {
    assert_eq!(
        classify_install_channel_by_path(Path::new(
            "/opt/homebrew/Cellar/orchestria/0.2.0/bin/orchestria"
        )),
        Some(InstallChannel::Homebrew)
    );
    assert_eq!(
        classify_install_channel_by_path(Path::new("/home/user/.cargo/bin/orchestria")),
        Some(InstallChannel::Cargo)
    );
    assert_eq!(
        classify_install_channel_by_path(Path::new("/nix/store/abc-orchestria/bin/orchestria")),
        Some(InstallChannel::Nix)
    );
    assert_eq!(
        classify_install_channel_by_path(Path::new("/home/user/.local/bin/orchestria")),
        None
    );
    assert!(InstallChannel::Standalone.allows_rolling_updates());
    assert!(!InstallChannel::Homebrew.allows_rolling_updates());
    assert!(!InstallChannel::Pacman.allows_rolling_updates());
    assert!(!InstallChannel::Cargo.allows_rolling_updates());
}

#[test]
fn test_check_or_take_post_update_welcome_detects_external_sha_jump() {
    let tmp = std::env::temp_dir().join(format!(
        "orchestria_welcome_sha_test_{}.json",
        std::process::id()
    ));
    let _ = std::fs::remove_file(&tmp);

    // Fresh install records baseline and does not pop welcome
    assert!(check_or_take_post_update_welcome_at(&tmp, "0.2.0", "1111111").is_none());
    // Same version & SHA does not pop
    assert!(check_or_take_post_update_welcome_at(&tmp, "0.2.0", "1111111").is_none());
    // New SHA pops once with curated notes
    let (label, notes) =
        check_or_take_post_update_welcome_at(&tmp, "0.2.0", "2222222").expect("sha bump pops");
    assert!(label.contains("2222222"));
    assert!(!notes.is_empty());
    // Second launch at same SHA does not pop again
    assert!(check_or_take_post_update_welcome_at(&tmp, "0.2.0", "2222222").is_none());
    let _ = std::fs::remove_file(&tmp);
}

#[test]
fn test_auto_update_mode_defaults_to_auto_install_and_persists() {
    let tmp = std::env::temp_dir().join(format!(
        "orchestria_update_prefs_test_{}.json",
        std::process::id()
    ));
    let _ = std::fs::remove_file(&tmp);

    assert_eq!(
        load_auto_update_mode_from(&tmp),
        AutoUpdateMode::AutoInstall
    );
    save_auto_update_mode_to(&tmp, AutoUpdateMode::Notify).expect("save prefs");
    assert_eq!(load_auto_update_mode_from(&tmp), AutoUpdateMode::Notify);
    assert_eq!(AutoUpdateMode::AutoInstall.next(), AutoUpdateMode::Notify);
    assert_eq!(AutoUpdateMode::Notify.next(), AutoUpdateMode::Disabled);
    assert_eq!(AutoUpdateMode::Disabled.next(), AutoUpdateMode::AutoInstall);
    let _ = std::fs::remove_file(&tmp);
}

#[test]
fn resumed_download_requires_the_exact_missing_suffix() {
    assert_eq!(install::resume_total("bytes 4-9/10", 4), Some(10));
    for range in ["bytes 3-9/10", "bytes 4-8/10", "bytes 4-9/*", "bytes 4-9/0"] {
        assert_eq!(install::resume_total(range, 4), None);
    }
}

#[tokio::test]
async fn failed_retries_never_publish_a_partial_archive() {
    let dest = std::env::temp_dir().join(format!("orch-retry-{}.zip", std::process::id()));
    let part = dest.with_extension("part");
    std::fs::write(&part, b"incomplete").unwrap();
    let cancel = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let result =
        download_archive_with_resume("invalid url", &dest, &|_, _| {}, &cancel, None).await;
    assert!(result.is_err());
    assert!(!dest.exists());
    assert_eq!(std::fs::read(&part).unwrap(), b"incomplete");
    std::fs::remove_file(part).unwrap();
}
