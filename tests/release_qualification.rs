//! Phase 5 (v1.4.1) Release Qualification Integration Suite.
//!
//! Verifies mandatory pull-request and release-candidate gates:
//! 1. Local mock HTTP failure fixtures: interrupted streams + HTTP Range resume (`206`),
//!    HTTP 500/404, truncated responses, invalid `Content-Range`, SHA-256 mismatch, and
//!    Minisign signature rejection.
//! 2. Isolated release-candidate upgrade, cancellation, denied permissions, unwritable
//!    destination (simulated low-disk / I/O failure), and single-generation rollback —
//!    proving the prior executable, saved volume/audio settings, saved playlists, and
//!    custom gear/EQ profiles remain intact and usable.
//! 3. Generated media roundtrips (pure-Rust WAV + ffmpeg-generated 16-bit/24-bit FLAC,
//!    320 kbps MP3, and 128 kbps M4A/AAC) verifying `write_tags` -> `read_tags` ->
//!    `probe_media` -> `ffprobe` agreement, with explicit `UNAVAILABLE` reporting when
//!    external tools are absent (or hard failure if `ORCHESTRIA_REQUIRE_FFMPEG=1`).
//! 4. Routing recovery qualification across hotplug unplug, failed default switch,
//!    sleep/wake loss, and restoration so audio routing is never stranded.

use std::collections::HashMap;
use std::io::{Read, Write};
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;

use orchestria::autoeq::storage::OrchestriaPreset;
use orchestria::driver::interface::{
    AudioEndpoint, DeviceDiscoveryBackend, FakeRoutingBackend, RouteController, RouteError,
};
use orchestria::dsp::enhancer::DacHardwareFlavor;
use orchestria::dsp::streamer::SyncMode;
use orchestria::dsp::volume_storage::VolumeConfig;
use orchestria::harvest::integrity;
use orchestria::harvest::link_bank::{LinkBankEntry, LinkBankStore};
use orchestria::harvest::stream_resolver::probe_media;
use orchestria::harvest::tagger::{read_tags, write_tags, AudioTrackInfo};
use orchestria::harvest::updater::{
    apply_rollback_from, apply_self_update_to_target, download_archive_with_resume,
    load_auto_update_mode_from, save_auto_update_mode_to, AutoUpdateMode, MIN_VALID_BINARY_BYTES,
    UPDATE_PUBLIC_KEY,
};

#[derive(Clone)]
enum MockRoute {
    OkBytes(Vec<u8>),
    Status(u16, &'static str),
    /// First request sends `cut_at` bytes then drops the socket; subsequent requests with
    /// matching `Range: bytes=<offset>-` return `206 Partial Content` for the remainder.
    InterruptThenResume {
        body: Vec<u8>,
        cut_at: usize,
        hits: Arc<AtomicUsize>,
    },
    /// Claims full `Content-Length` but closes connection early on every attempt.
    AlwaysTruncated {
        body: Vec<u8>,
        cut_at: usize,
    },
    /// Returns a mismatched `Content-Range` header on `Range` requests.
    BogusContentRange(Vec<u8>),
}

struct MockHttpServer {
    base_url: String,
    stop: Arc<AtomicBool>,
    handle: Option<thread::JoinHandle<()>>,
}

impl MockHttpServer {
    fn start(routes: HashMap<String, MockRoute>) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind local mock HTTP server");
        listener
            .set_nonblocking(true)
            .expect("set mock HTTP listener nonblocking");
        let addr = listener.local_addr().expect("mock HTTP local addr");
        let stop = Arc::new(AtomicBool::new(false));
        let stop_bg = Arc::clone(&stop);

        let handle = thread::spawn(move || {
            while !stop_bg.load(Ordering::Relaxed) {
                match listener.accept() {
                    Ok((mut stream, _)) => {
                        let _ = stream.set_nonblocking(false);
                        let _ = stream.set_read_timeout(Some(std::time::Duration::from_secs(2)));
                        let _ = stream.set_write_timeout(Some(std::time::Duration::from_secs(2)));
                        handle_http_connection(&mut stream, &routes);
                    }
                    Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                        thread::sleep(std::time::Duration::from_millis(5));
                    }
                    Err(_) => break,
                }
            }
        });

        Self {
            base_url: format!("http://127.0.0.1:{}", addr.port()),
            stop,
            handle: Some(handle),
        }
    }

    fn url(&self, path: &str) -> String {
        format!("{}{}", self.base_url, path)
    }
}

impl Drop for MockHttpServer {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(h) = self.handle.take() {
            let _ = h.join();
        }
    }
}

fn handle_http_connection(stream: &mut std::net::TcpStream, routes: &HashMap<String, MockRoute>) {
    let mut buf = [0u8; 4096];
    let n = match stream.read(&mut buf) {
        Ok(n) if n > 0 => n,
        _ => return,
    };
    let req = String::from_utf8_lossy(&buf[..n]);
    let mut lines = req.lines();
    let first = lines.next().unwrap_or("");
    let path = first.split_whitespace().nth(1).unwrap_or("/");

    let mut range_start: Option<usize> = None;
    for line in lines {
        if let Some((k, v)) = line.split_once(':') {
            if k.trim().eq_ignore_ascii_case("range") {
                if let Some(spec) = v.trim().strip_prefix("bytes=") {
                    if let Some((start_s, _)) = spec.split_once('-') {
                        range_start = start_s.parse::<usize>().ok();
                    }
                }
            }
        }
    }

    match routes.get(path) {
        Some(MockRoute::OkBytes(body)) => {
            let hdr = format!(
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                body.len()
            );
            let _ = stream.write_all(hdr.as_bytes());
            let _ = stream.write_all(body);
        }
        Some(MockRoute::Status(code, reason)) => {
            let hdr = format!(
                "HTTP/1.1 {} {}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
                code, reason
            );
            let _ = stream.write_all(hdr.as_bytes());
        }
        Some(MockRoute::InterruptThenResume { body, cut_at, hits }) => {
            let attempt = hits.fetch_add(1, Ordering::SeqCst);
            if attempt == 0 {
                let cut = (*cut_at).min(body.len());
                let hdr = format!(
                    "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    body.len()
                );
                let _ = stream.write_all(hdr.as_bytes());
                let _ = stream.write_all(&body[..cut]);
                let _ = stream.flush();
            } else {
                let offset = range_start.unwrap_or(0).min(body.len());
                let slice = &body[offset..];
                let end = body.len().saturating_sub(1);
                let hdr = format!(
                    "HTTP/1.1 206 Partial Content\r\nContent-Range: bytes {}-{}/{}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    offset,
                    end,
                    body.len(),
                    slice.len()
                );
                let _ = stream.write_all(hdr.as_bytes());
                let _ = stream.write_all(slice);
            }
        }
        Some(MockRoute::AlwaysTruncated { body, cut_at }) => {
            let cut = (*cut_at).min(body.len());
            let hdr = format!(
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                body.len()
            );
            let _ = stream.write_all(hdr.as_bytes());
            let _ = stream.write_all(&body[..cut]);
        }
        Some(MockRoute::BogusContentRange(body)) => {
            let hdr = format!(
                "HTTP/1.1 206 Partial Content\r\nContent-Range: bytes 0-1/{}\r\nContent-Length: 2\r\nConnection: close\r\n\r\n",
                body.len()
            );
            let _ = stream.write_all(hdr.as_bytes());
            let _ = stream.write_all(&body[..2.min(body.len())]);
        }
        None => {
            let _ = stream.write_all(
                b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
            );
        }
    }
    let _ = stream.flush();
}

fn unique_sandbox(prefix: &str) -> PathBuf {
    static SEQ: AtomicUsize = AtomicUsize::new(0);
    let id = SEQ.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!(
        "orchestria_qual_{}_{}_{}",
        prefix,
        std::process::id(),
        id
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("create isolated qualification sandbox");
    dir
}

/// Synthesizes a valid native-header executable payload (>= MIN_VALID_BINARY_BYTES) stamped with
/// `tag` so verification, atomic swap, and rollback tests run cleanly on Linux, macOS, and Windows.
fn make_valid_native_binary_bytes(tag: &[u8]) -> Vec<u8> {
    let size = (MIN_VALID_BINARY_BYTES as usize) + 4096;
    let mut bytes = vec![0u8; size];

    #[cfg(target_os = "linux")]
    {
        bytes[0..4].copy_from_slice(&[0x7F, b'E', b'L', b'F']);
        #[cfg(target_arch = "aarch64")]
        bytes[18..20].copy_from_slice(&183u16.to_le_bytes());
        #[cfg(target_arch = "x86_64")]
        bytes[18..20].copy_from_slice(&62u16.to_le_bytes());
    }
    #[cfg(target_os = "macos")]
    {
        bytes[0..4].copy_from_slice(&[0xCF, 0xFA, 0xED, 0xFE]);
    }
    #[cfg(target_os = "windows")]
    {
        bytes[0..2].copy_from_slice(b"MZ");
    }

    let offset = 64;
    let end = (offset + tag.len()).min(bytes.len());
    bytes[offset..end].copy_from_slice(&tag[..(end - offset)]);
    bytes
}

fn build_release_archive(sandbox: &Path, archive_name: &str, binary_bytes: &[u8]) -> Vec<u8> {
    let stage = sandbox.join("pkg_stage");
    let _ = std::fs::remove_dir_all(&stage);
    std::fs::create_dir_all(&stage).expect("create package stage dir");

    let bin_name = if cfg!(target_os = "windows") {
        "orchestria.exe"
    } else {
        "orchestria"
    };
    let bin_path = stage.join(bin_name);
    std::fs::write(&bin_path, binary_bytes).expect("write staged binary");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mut perms = std::fs::metadata(&bin_path).unwrap().permissions();
        perms.set_mode(0o755);
        std::fs::set_permissions(&bin_path, perms).unwrap();
    }

    let archive_path = sandbox.join(archive_name);
    if archive_name.ends_with(".zip") {
        #[cfg(windows)]
        let tar_bin = std::env::var_os("SystemRoot")
            .map(|root| {
                std::path::PathBuf::from(root)
                    .join("System32")
                    .join("tar.exe")
            })
            .filter(|p| p.exists())
            .unwrap_or_else(|| std::path::PathBuf::from("tar"));
        #[cfg(not(windows))]
        let tar_bin = std::path::PathBuf::from("tar");
        let status = Command::new(&tar_bin)
            .args(["-a", "-cf"])
            .arg(&archive_path)
            .arg("-C")
            .arg(&stage)
            .arg(bin_name)
            .status()
            .expect("create zip archive with tar");
        assert!(status.success(), "tar -a -cf failed");
    } else {
        let status = Command::new("tar")
            .args(["-czf"])
            .arg(&archive_path)
            .arg("-C")
            .arg(&stage)
            .arg(bin_name)
            .status()
            .expect("create tar.gz archive");
        assert!(status.success(), "tar -czf failed");
    }

    let bytes = std::fs::read(&archive_path).expect("read packaged archive");
    let _ = std::fs::remove_dir_all(&stage);
    bytes
}

/// Generates a valid 16-bit stereo PCM WAV file in pure Rust (zero external tools required).
fn write_pcm_wav(path: &Path, sample_rate: u32, duration_secs: f32, freq_hz: f32) {
    let channels: u16 = 2;
    let bits_per_sample: u16 = 16;
    let num_frames = (sample_rate as f32 * duration_secs) as u32;
    let byte_rate = sample_rate * (channels as u32) * (bits_per_sample as u32 / 8);
    let block_align = channels * (bits_per_sample / 8);
    let data_bytes = num_frames * (block_align as u32);
    let riff_size = 36 + data_bytes;

    let mut out = Vec::with_capacity((44 + data_bytes) as usize);
    out.extend_from_slice(b"RIFF");
    out.extend_from_slice(&riff_size.to_le_bytes());
    out.extend_from_slice(b"WAVE");
    out.extend_from_slice(b"fmt ");
    out.extend_from_slice(&16u32.to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes()); // PCM
    out.extend_from_slice(&channels.to_le_bytes());
    out.extend_from_slice(&sample_rate.to_le_bytes());
    out.extend_from_slice(&byte_rate.to_le_bytes());
    out.extend_from_slice(&block_align.to_le_bytes());
    out.extend_from_slice(&bits_per_sample.to_le_bytes());
    out.extend_from_slice(b"data");
    out.extend_from_slice(&data_bytes.to_le_bytes());

    for n in 0..num_frames {
        let t = n as f32 / sample_rate as f32;
        let s = (2.0 * std::f32::consts::PI * freq_hz * t).sin() * 0.25;
        let q = (s * i16::MAX as f32).round() as i16;
        out.extend_from_slice(&q.to_le_bytes());
        out.extend_from_slice(&q.to_le_bytes());
    }
    std::fs::write(path, out).expect("write generated wav");
}

#[derive(Debug, Clone)]
struct CheckRecord {
    name: String,
    status: &'static str, // "passed" | "failed" | "ignored" | "unavailable"
    detail: String,
}

fn write_qualification_report(records: &[CheckRecord]) {
    let Ok(dir) = std::env::var("ORCHESTRIA_QUALIFICATION_REPORT_DIR") else {
        return;
    };
    let dir_path = PathBuf::from(dir);
    let _ = std::fs::create_dir_all(&dir_path);

    let passed = records.iter().filter(|r| r.status == "passed").count();
    let failed = records.iter().filter(|r| r.status == "failed").count();
    let ignored = records.iter().filter(|r| r.status == "ignored").count();
    let unavailable = records.iter().filter(|r| r.status == "unavailable").count();

    let mut md = String::new();
    md.push_str("# Orchestria Release Qualification Report\n\n");
    md.push_str(&format!(
        "- **OS / Arch:** `{}` / `{}`\n",
        std::env::consts::OS,
        std::env::consts::ARCH
    ));
    md.push_str(&format!(
        "- **Summary:** `passed={}` | `failed={}` | `ignored={}` | `unavailable={}`\n\n",
        passed, failed, ignored, unavailable
    ));
    md.push_str("| Check | Status | Detail |\n|---|---|---|\n");
    for r in records {
        md.push_str(&format!(
            "| {} | `{}` | {} |\n",
            r.name,
            r.status,
            r.detail.replace('|', "\\|")
        ));
    }
    let _ = std::fs::write(dir_path.join("release_qualification_report.md"), md);

    let json_items: Vec<serde_json::Value> = records
        .iter()
        .map(|r| {
            serde_json::json!({
                "name": r.name,
                "status": r.status,
                "detail": r.detail,
            })
        })
        .collect();
    let json = serde_json::json!({
        "os": std::env::consts::OS,
        "arch": std::env::consts::ARCH,
        "counts": {
            "passed": passed,
            "failed": failed,
            "ignored": ignored,
            "unavailable": unavailable,
        },
        "checks": json_items,
    });
    let _ = std::fs::write(
        dir_path.join("release_qualification_report.json"),
        serde_json::to_string_pretty(&json).unwrap_or_default(),
    );
}

#[tokio::test]
async fn local_http_failure_fixtures_and_range_resume() {
    let sandbox = unique_sandbox("http_fixtures");
    let payload: Vec<u8> = (0..65_536u32)
        .map(|i| ((i * 31 + 7) & 0xFF) as u8)
        .collect();
    let payload_path = sandbox.join("reference.bin");
    std::fs::write(&payload_path, &payload).unwrap();
    let expected_sha = integrity::sha256_file(&payload_path).unwrap();

    let resume_hits = Arc::new(AtomicUsize::new(0));
    let mut routes = HashMap::new();
    routes.insert(
        "/resume.bin".to_string(),
        MockRoute::InterruptThenResume {
            body: payload.clone(),
            cut_at: 20_000,
            hits: Arc::clone(&resume_hits),
        },
    );
    routes.insert(
        "/err500.bin".to_string(),
        MockRoute::Status(500, "Server Error"),
    );
    routes.insert(
        "/err404.bin".to_string(),
        MockRoute::Status(404, "Not Found"),
    );
    routes.insert(
        "/truncated.bin".to_string(),
        MockRoute::AlwaysTruncated {
            body: payload.clone(),
            cut_at: 1024,
        },
    );
    routes.insert(
        "/bad_range.bin".to_string(),
        MockRoute::BogusContentRange(payload.clone()),
    );
    routes.insert("/ok.bin".to_string(), MockRoute::OkBytes(payload.clone()));

    let server = MockHttpServer::start(routes);
    let cancel = Arc::new(AtomicBool::new(false));

    // 1. Interrupted download recovers via HTTP Range 206 resume & passes SHA-256.
    let resumed_dest = sandbox.join("resumed.bin");
    let progress_seen = Arc::new(Mutex::new(Vec::<u64>::new()));
    let progress_clone = Arc::clone(&progress_seen);
    download_archive_with_resume(
        &server.url("/resume.bin"),
        &resumed_dest,
        &(move |dl, _| {
            progress_clone.lock().unwrap().push(dl);
        }),
        &cancel,
        Some(&expected_sha),
    )
    .await
    .expect("interrupted stream must recover via HTTP Range resume");
    assert_eq!(std::fs::read(&resumed_dest).unwrap(), payload);
    assert!(
        resume_hits.load(Ordering::SeqCst) >= 2,
        "expected initial interrupted attempt + Range resume attempt"
    );

    // 2. HTTP 500 & 404 reject cleanly with no published destination file.
    for path in ["/err500.bin", "/err404.bin", "/truncated.bin"] {
        let dest = sandbox.join(format!("fail_{}.bin", path.trim_start_matches('/')));
        let res =
            download_archive_with_resume(&server.url(path), &dest, &|_, _| {}, &cancel, None).await;
        assert!(res.is_err(), "expected failure for {}", path);
        assert!(
            !dest.exists(),
            "failed fixture {} must never publish destination file",
            path
        );
    }

    // 3. Invalid Content-Range on a pre-existing .part file is rejected.
    let bad_range_dest = sandbox.join("bad_range.bin");
    std::fs::write(bad_range_dest.with_extension("part"), &payload[..512]).unwrap();
    let bad_range_res = download_archive_with_resume(
        &server.url("/bad_range.bin"),
        &bad_range_dest,
        &|_, _| {},
        &cancel,
        None,
    )
    .await;
    assert!(bad_range_res.is_err());
    assert!(!bad_range_dest.exists());

    // 4. SHA-256 mismatch rejects and removes `.part` without publishing.
    let bad_sha_dest = sandbox.join("bad_sha.bin");
    let bad_sha = "0".repeat(64);
    let sha_res = download_archive_with_resume(
        &server.url("/ok.bin"),
        &bad_sha_dest,
        &|_, _| {},
        &cancel,
        Some(&bad_sha),
    )
    .await;
    assert!(sha_res.is_err());
    assert!(sha_res.unwrap_err().contains("SHA-256 mismatch"));
    assert!(!bad_sha_dest.exists());
    assert!(!bad_sha_dest.with_extension("part").exists());

    let _ = std::fs::remove_dir_all(&sandbox);
}

#[tokio::test]
async fn release_candidate_upgrade_failure_modes_and_rollback_preserve_user_state() {
    let sandbox = unique_sandbox("rc_upgrade_rollback");
    let bin_dir = sandbox.join("bin");
    let rollback_dir = sandbox.join("rollback");
    let config_dir = sandbox.join("config");
    std::fs::create_dir_all(&bin_dir).unwrap();
    std::fs::create_dir_all(&rollback_dir).unwrap();
    std::fs::create_dir_all(&config_dir).unwrap();

    // Seed realistic user state (settings, playlists, gear/EQ profile, update preferences)
    let vol_path = config_dir.join("volume.json");
    let vol_cfg = VolumeConfig {
        player_volume_pct: 68,
        system_volume_scalar: 0.72,
        dac_flavor: Some(DacHardwareFlavor::SchiitMultibit),
        system_capture_enabled: Some(true),
        sync_mode: Some(SyncMode::Balanced),
    };
    std::fs::write(&vol_path, serde_json::to_string_pretty(&vol_cfg).unwrap()).unwrap();

    let playlists_path = config_dir.join("link_bank.json");
    let link_bank = LinkBankStore {
        entries: vec![LinkBankEntry::new(
            "https://open.spotify.com/playlist/37i9dQZF1DXcBWIGoYBM5M",
            Some("Reference Playlist"),
        )],
    };
    std::fs::write(
        &playlists_path,
        serde_json::to_string_pretty(&link_bank).unwrap(),
    )
    .unwrap();

    let gear_profile_path = config_dir.join("gear_profile.json");
    let gear_preset = OrchestriaPreset::from_active_state(
        "HD650 Studio Reference".to_string(),
        -2.5,
        0.0,
        0.0,
        0.2,
        1.15,
        -0.3,
        [1.5, 1.0, 0.0, -0.5, 0.0, 0.5, 1.0, 1.5, 1.0, 0.5],
        None,
    );
    std::fs::write(
        &gear_profile_path,
        serde_json::to_string_pretty(&gear_preset).unwrap(),
    )
    .unwrap();

    let update_prefs_path = config_dir.join("update_prefs.json");
    save_auto_update_mode_to(&update_prefs_path, AutoUpdateMode::Notify).unwrap();

    let verify_user_state_intact = || {
        let loaded_vol: VolumeConfig =
            serde_json::from_str(&std::fs::read_to_string(&vol_path).unwrap()).unwrap();
        assert_eq!(loaded_vol.player_volume_pct, 68);
        assert_eq!(
            loaded_vol.dac_flavor,
            Some(DacHardwareFlavor::SchiitMultibit)
        );

        let loaded_links: LinkBankStore =
            serde_json::from_str(&std::fs::read_to_string(&playlists_path).unwrap()).unwrap();
        assert_eq!(loaded_links.entries.len(), 1);
        assert_eq!(loaded_links.entries[0].curator, "Reference Playlist");

        let loaded_gear: OrchestriaPreset =
            serde_json::from_str(&std::fs::read_to_string(&gear_profile_path).unwrap()).unwrap();
        assert_eq!(loaded_gear.name, "HD650 Studio Reference");
        assert_eq!(loaded_gear.preamp_db, -2.5);

        assert_eq!(
            load_auto_update_mode_from(&update_prefs_path),
            AutoUpdateMode::Notify
        );
    };

    // Install prior stable executable (v1.4.0)
    let bin_name = if cfg!(target_os = "windows") {
        "orchestria.exe"
    } else {
        "orchestria"
    };
    let target_exe = bin_dir.join(bin_name);
    let rollback_exe = rollback_dir.join("orchestria.prev");
    let v140_bytes = make_valid_native_binary_bytes(b"ORCHESTRIA_PRIOR_V1_4_0");
    let v141_bytes = make_valid_native_binary_bytes(b"ORCHESTRIA_NEXT_V1_4_1");
    std::fs::write(&target_exe, &v140_bytes).unwrap();

    let archive_name = if cfg!(target_os = "windows") {
        "orchestria-windows-x64.zip"
    } else {
        "orchestria-test-native.tar.gz"
    };
    let archive_bytes = build_release_archive(&sandbox, archive_name, &v141_bytes);
    let tmp_archive = sandbox.join("sha_calc.bin");
    std::fs::write(&tmp_archive, &archive_bytes).unwrap();
    let archive_sha = integrity::sha256_file(&tmp_archive).unwrap();
    let sums_text = format!("{}  {}\n", archive_sha, archive_name);

    let interrupt_hits = Arc::new(AtomicUsize::new(0));
    let mut routes = HashMap::new();
    routes.insert(
        format!("/v1.4.1/{}", archive_name),
        MockRoute::InterruptThenResume {
            body: archive_bytes.clone(),
            cut_at: archive_bytes.len() / 2,
            hits: Arc::clone(&interrupt_hits),
        },
    );
    routes.insert(
        "/v1.4.1/SHA256SUMS".to_string(),
        MockRoute::OkBytes(sums_text.as_bytes().to_vec()),
    );
    routes.insert(
        "/v1.4.1/SHA256SUMS.minisig".to_string(),
        MockRoute::OkBytes(b"untrusted comment: forged\nBAD_SIGNATURE\n".to_vec()),
    );
    let server = MockHttpServer::start(routes);
    let archive_url = server.url(&format!("/v1.4.1/{}", archive_name));

    // A. Forged signature must be rejected when UPDATE_PUBLIC_KEY is enforced, leaving prior binary intact.
    let cancel_sig = Arc::new(AtomicBool::new(false));
    let sig_err = apply_self_update_to_target(
        &archive_url,
        &target_exe,
        &rollback_exe,
        UPDATE_PUBLIC_KEY,
        None,
        |_, _| {},
        cancel_sig,
    )
    .await
    .expect_err("forged minisign signature must be rejected");
    assert!(
        sig_err.contains("Invalid signature") || sig_err.contains("Signature check failed"),
        "unexpected signature error: {}",
        sig_err
    );
    assert_eq!(std::fs::read(&target_exe).unwrap(), v140_bytes);
    verify_user_state_intact();

    // B. Pre-cancelled transfer aborts cleanly and leaves prior executable intact.
    let cancel_now = Arc::new(AtomicBool::new(true));
    let cancel_err = apply_self_update_to_target(
        &archive_url,
        &target_exe,
        &rollback_exe,
        "",
        None,
        |_, _| {},
        cancel_now,
    )
    .await
    .expect_err("cancelled update must fail cleanly");
    assert!(cancel_err.to_lowercase().contains("cancel"));
    assert_eq!(std::fs::read(&target_exe).unwrap(), v140_bytes);
    verify_user_state_intact();

    // C. Denied permissions on destination directory (Unix) fails cleanly without corrupting prior binary.
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let orig_perms = std::fs::metadata(&bin_dir).unwrap().permissions();
        let mut ro_perms = orig_perms.clone();
        ro_perms.set_mode(0o555);
        if std::fs::set_permissions(&bin_dir, ro_perms).is_ok() {
            // Only assert permission failure when not running as root (root bypasses 0555).
            let probe = bin_dir.join(".perm_probe");
            let is_enforced = std::fs::File::create(&probe).is_err();
            let _ = std::fs::remove_file(&probe);
            if is_enforced {
                let perm_res = apply_self_update_to_target(
                    &archive_url,
                    &target_exe,
                    &rollback_exe,
                    "",
                    None,
                    |_, _| {},
                    Arc::new(AtomicBool::new(false)),
                )
                .await;
                assert!(perm_res.is_err(), "read-only bin dir must fail cleanly");
                assert_eq!(std::fs::read(&target_exe).unwrap(), v140_bytes);
                assert!(!target_exe.with_extension("new_version").exists());
            }
            let _ = std::fs::set_permissions(&bin_dir, orig_perms);
        }
    }

    // D. Unwritable / non-existent target path (simulated storage failure) fails cleanly.
    let impossible_target = sandbox
        .join("nonexistent_mount")
        .join("nested")
        .join(bin_name);
    let io_err = apply_self_update_to_target(
        &archive_url,
        &impossible_target,
        &rollback_exe,
        "",
        None,
        |_, _| {},
        Arc::new(AtomicBool::new(false)),
    )
    .await;
    assert!(io_err.is_err());
    assert_eq!(std::fs::read(&target_exe).unwrap(), v140_bytes);
    verify_user_state_intact();

    // E. Successful upgrade with interrupted transfer + Range resume installs v1.4.1 and backs up v1.4.0.
    interrupt_hits.store(0, Ordering::SeqCst);
    let installed = apply_self_update_to_target(
        &archive_url,
        &target_exe,
        &rollback_exe,
        "",
        None,
        |_, _| {},
        Arc::new(AtomicBool::new(false)),
    )
    .await
    .expect("upgrade from prior stable build must succeed");
    assert_eq!(installed, target_exe);
    assert_eq!(std::fs::read(&target_exe).unwrap(), v141_bytes);
    assert_eq!(std::fs::read(&rollback_exe).unwrap(), v140_bytes);
    verify_user_state_intact();

    // F. Rollback restores exact prior v1.4.0 binary and preserves all settings, playlists, and gear profiles.
    let restored = apply_rollback_from(&rollback_exe, &target_exe).expect("rollback must succeed");
    assert_eq!(restored, target_exe);
    assert_eq!(std::fs::read(&target_exe).unwrap(), v140_bytes);
    verify_user_state_intact();

    let _ = std::fs::remove_dir_all(&sandbox);
}

#[test]
fn generated_media_roundtrips_and_explicit_tool_availability() {
    let sandbox = unique_sandbox("media_roundtrips");
    let mut records: Vec<CheckRecord> = Vec::new();

    // 1. Always-available pure-Rust WAV tagging & probe roundtrip.
    let wav_path = sandbox.join("reference_tone.wav");
    write_pcm_wav(&wav_path, 48_000, 1.0, 440.0);
    let wav_tags = AudioTrackInfo {
        title: Some("Qualification Sine — 東京".to_string()),
        artist: Some("Orchestria QA".to_string()),
        album: Some("Release Qualification".to_string()),
        year: Some(2026),
        track_number: Some(1),
        genre: Some("Reference".to_string()),
        lyrics: Some("Calibrated 440 Hz tone".to_string()),
        ..Default::default()
    };
    write_tags(&wav_path, &wav_tags).expect("write WAV tags");
    let wav_read = read_tags(&wav_path).expect("read back WAV tags");
    assert_eq!(wav_read.title.as_deref(), Some("Qualification Sine — 東京"));
    assert_eq!(wav_read.artist.as_deref(), Some("Orchestria QA"));
    assert_eq!(wav_read.album.as_deref(), Some("Release Qualification"));
    assert_eq!(wav_read.sample_rate, Some(48_000));
    assert_eq!(wav_read.channels, Some(2));
    let wav_probe = probe_media(&wav_path).expect("probe generated WAV");
    assert_eq!(wav_probe.sample_rate_hz, Some(48_000));
    records.push(CheckRecord {
        name: "media_roundtrip_wav".to_string(),
        status: "passed",
        detail: "48 kHz 16-bit PCM WAV write_tags/read_tags/probe_media verified".to_string(),
    });

    // 2. Generated FLAC (16-bit & 24-bit), MP3 (320k), and AAC/M4A (128k) roundtrips via ffmpeg.
    let ffmpeg_ok = Command::new("ffmpeg")
        .arg("-version")
        .output()
        .map(|o| o.status.success())
        .unwrap_or(false);
    let ffprobe_ok = Command::new("ffprobe")
        .arg("-version")
        .output()
        .map(|o| o.status.success())
        .unwrap_or(false);
    let require_ffmpeg = std::env::var("ORCHESTRIA_REQUIRE_FFMPEG")
        .map(|v| v == "1" || v.eq_ignore_ascii_case("true"))
        .unwrap_or(false);

    if !ffmpeg_ok || !ffprobe_ok {
        let msg = format!(
            "UNAVAILABLE: ffmpeg={} ffprobe={} (set ORCHESTRIA_REQUIRE_FFMPEG=1 to enforce)",
            ffmpeg_ok, ffprobe_ok
        );
        eprintln!("[QUALIFICATION] {}", msg);
        records.push(CheckRecord {
            name: "media_roundtrip_ffmpeg_codecs".to_string(),
            status: "unavailable",
            detail: msg.clone(),
        });
        write_qualification_report(&records);
        let _ = std::fs::remove_dir_all(&sandbox);
        assert!(
            !require_ffmpeg,
            "ORCHESTRIA_REQUIRE_FFMPEG=1 was set, but {}",
            msg
        );
        return;
    }

    struct CodecCase<'a> {
        filename: &'a str,
        enc_args: &'a [&'a str],
        expected_codec: &'a str,
        expected_depth: Option<u8>,
        expected_lossless: Option<bool>,
    }

    let cases: &[CodecCase<'_>] = &[
        CodecCase {
            filename: "roundtrip_16bit.flac",
            enc_args: &["-c:a", "flac", "-sample_fmt", "s16", "-ar", "44100"],
            expected_codec: "FLAC",
            expected_depth: Some(16),
            expected_lossless: Some(true),
        },
        CodecCase {
            filename: "roundtrip_24bit.flac",
            enc_args: &[
                "-c:a",
                "flac",
                "-sample_fmt",
                "s32",
                "-bits_per_raw_sample",
                "24",
                "-ar",
                "96000",
            ],
            expected_codec: "FLAC",
            expected_depth: Some(24),
            expected_lossless: Some(true),
        },
        CodecCase {
            filename: "roundtrip_320k.mp3",
            enc_args: &["-c:a", "libmp3lame", "-b:a", "320k", "-ar", "44100"],
            expected_codec: "MP3",
            expected_depth: None,
            expected_lossless: Some(false),
        },
        CodecCase {
            filename: "roundtrip_128k.m4a",
            enc_args: &["-c:a", "aac", "-b:a", "128k", "-ar", "48000"],
            expected_codec: "AAC",
            expected_depth: None,
            expected_lossless: Some(false),
        },
    ];

    for &CodecCase {
        filename,
        enc_args,
        expected_codec,
        expected_depth,
        expected_lossless,
    } in cases
    {
        let out_path = sandbox.join(filename);
        let encode = Command::new("ffmpeg")
            .args(["-y", "-v", "error", "-i"])
            .arg(&wav_path)
            .args(enc_args)
            .arg(&out_path)
            .output()
            .expect("invoke ffmpeg");

        if !encode.status.success() {
            let stderr = String::from_utf8_lossy(&encode.stderr);
            records.push(CheckRecord {
                name: format!("media_roundtrip_{}", filename),
                status: "unavailable",
                detail: format!("encoder unavailable in host ffmpeg: {}", stderr.trim()),
            });
            continue;
        }

        let tags = AudioTrackInfo {
            title: Some(format!("Roundtrip {}", expected_codec)),
            artist: Some("Orchestria Verification".to_string()),
            album: Some("Phase 5 Qualification".to_string()),
            year: Some(2026),
            track_number: Some(3),
            genre: Some("Electronic".to_string()),
            lyrics: Some("Verified tag roundtrip".to_string()),
            ..Default::default()
        };
        write_tags(&out_path, &tags).unwrap_or_else(|e| panic!("write_tags({filename}): {e}"));
        let read_back =
            read_tags(&out_path).unwrap_or_else(|e| panic!("read_tags({filename}): {e}"));

        assert_eq!(
            read_back.title.as_deref(),
            tags.title.as_deref(),
            "title mismatch for {}",
            filename
        );
        assert_eq!(
            read_back.artist.as_deref(),
            tags.artist.as_deref(),
            "artist mismatch for {}",
            filename
        );
        assert_eq!(
            read_back.album.as_deref(),
            tags.album.as_deref(),
            "album mismatch for {}",
            filename
        );
        assert_eq!(read_back.year, Some(2026), "year mismatch for {}", filename);
        assert_eq!(
            read_back.track_number,
            Some(3),
            "track_number mismatch for {}",
            filename
        );

        let probed = probe_media(&out_path).unwrap_or_else(|| panic!("probe_media({filename})"));
        assert_eq!(
            probed.codec.as_deref(),
            Some(expected_codec),
            "codec mismatch for {}",
            filename
        );
        assert_eq!(
            probed.is_lossless, expected_lossless,
            "lossless flag mismatch for {}",
            filename
        );
        if let Some(depth) = expected_depth {
            assert_eq!(
                probed.bit_depth,
                Some(depth),
                "bit depth mismatch for {}",
                filename
            );
        }

        // Cross-check sample rate against ffprobe.
        let ff_out = Command::new("ffprobe")
            .args([
                "-v",
                "error",
                "-select_streams",
                "a:0",
                "-show_entries",
                "stream=sample_rate",
                "-of",
                "default=noprint_wrappers=1:nokey=1",
            ])
            .arg(&out_path)
            .output()
            .expect("run ffprobe");
        assert!(ff_out.status.success());
        let ff_sr: u32 = String::from_utf8_lossy(&ff_out.stdout)
            .trim()
            .parse()
            .expect("parse ffprobe sample_rate");
        assert_eq!(
            probed.sample_rate_hz,
            Some(ff_sr),
            "probe_media sample_rate_hz must match ffprobe for {}",
            filename
        );

        records.push(CheckRecord {
            name: format!("media_roundtrip_{}", filename),
            status: "passed",
            detail: format!(
                "codec={:?} depth={:?} sr={}Hz tags & ffprobe verified",
                probed.codec, probed.bit_depth, ff_sr
            ),
        });
    }

    write_qualification_report(&records);
    let _ = std::fs::remove_dir_all(&sandbox);
}

#[test]
fn routing_recovery_never_strands_physical_output() {
    let endpoints = vec![
        AudioEndpoint {
            id: "usb_dac".to_string(),
            name: "Topping DX3 Pro+ USB DAC".to_string(),
            is_virtual: false,
            is_default: true,
            sample_rate_hz: Some(96_000),
        },
        AudioEndpoint {
            id: "bt_headphones".to_string(),
            name: "Sony WH-1000XM5 Bluetooth".to_string(),
            is_virtual: false,
            is_default: false,
            sample_rate_hz: Some(48_000),
        },
        AudioEndpoint {
            id: "builtin".to_string(),
            name: "Built-in Speakers".to_string(),
            is_virtual: false,
            is_default: false,
            sample_rate_hz: Some(48_000),
        },
    ];

    let backend = FakeRoutingBackend::new(endpoints);
    let mut ctrl = RouteController::new(backend);

    // 1. Failed route switch rolls back cleanly to physical default (usb_dac).
    ctrl.backend()
        .inject_switch_failure("PipeWire node suspended");
    let err = ctrl.activate_system_wide(Some("usb_dac")).unwrap_err();
    assert!(matches!(err, RouteError::SwitchFailed { .. }));
    assert_eq!(
        ctrl.backend().default_output().map(|e| e.id),
        Some("usb_dac".to_string())
    );

    // 2. Successful activation routes through virtual sink with usb_dac physical target.
    let lease = ctrl.activate_system_wide(Some("usb_dac")).unwrap();
    assert_eq!(lease.physical_target_id, "usb_dac");
    assert_eq!(
        ctrl.backend().default_output().map(|e| e.id),
        Some("Orchestria_Audio".to_string())
    );

    // 3. Unplug USB DAC -> hotplug moves cleanly to Bluetooth; unplug Bluetooth -> moves to Built-in.
    ctrl.backend().unplug_device("usb_dac");
    assert_eq!(
        ctrl.reconcile_hotplug().unwrap(),
        Some("bt_headphones".to_string())
    );
    ctrl.backend().unplug_device("bt_headphones");
    assert_eq!(
        ctrl.reconcile_hotplug().unwrap(),
        Some("builtin".to_string())
    );

    // 4. Clean quit / restore hands OS default output back to Built-in Speakers and tears down sink.
    let restored = ctrl.restore_physical_output().unwrap();
    assert_eq!(restored, "builtin");
    assert_eq!(
        ctrl.backend().default_output().map(|e| e.id),
        Some("builtin".to_string())
    );
    assert!(ctrl.active_route().is_none());

    // 5. Total device loss (e.g., sleep/wake transient with zero outputs) tears down virtual sink
    //    and reports clear RouteError::NoPhysicalOutput instead of stranding virtual routing.
    let _ = ctrl.activate_system_wide(Some("builtin")).unwrap();
    ctrl.backend().unplug_device("builtin");
    let loss_err = ctrl.reconcile_hotplug().unwrap_err();
    assert_eq!(loss_err, RouteError::NoPhysicalOutput);
    assert!(ctrl.active_route().is_none());
}
