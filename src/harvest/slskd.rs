//! Asynchronous Soulseek / Slskd API Client for Orchestria.
//! Interacts with Slskd daemon to search lossless flac/wav files and monitor transfers.

mod api;
mod config;
mod daemon;
mod models;

pub use models::{
    SlskdApplicationInfo, SlskdDownloadStatus, SlskdFileResult, SlskdServerStatus,
    SlskdTransferFile, SlskdUserInfo, SoulseekLoginStatus,
};

#[derive(Debug, Clone)]
pub struct SlskdClient {
    client: reqwest::Client,
    pub base_url: String,
    pub api_key: Option<String>,
}

impl SlskdClient {
    fn auth_request(&self, req: reqwest::RequestBuilder) -> reqwest::RequestBuilder {
        let req = req.timeout(std::time::Duration::from_secs(10));
        if let Some(ref key) = self.api_key {
            req.header("X-API-KEY", key.as_str())
        } else {
            req
        }
    }

    fn get(&self, url: &str) -> reqwest::RequestBuilder {
        self.auth_request(self.client.get(url))
    }

    fn post(&self, url: &str) -> reqwest::RequestBuilder {
        self.auth_request(self.client.post(url))
    }

    fn put(&self, url: &str) -> reqwest::RequestBuilder {
        self.auth_request(self.client.put(url))
    }

    fn delete(&self, url: &str) -> reqwest::RequestBuilder {
        self.auth_request(self.client.delete(url))
    }

    pub fn new(base_url: &str, api_key: Option<String>) -> Self {
        Self {
            client: crate::harvest::http::shared_client().clone(),
            base_url: base_url.trim_end_matches('/').to_string(),
            api_key,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_slskd_client_url_construction() {
        let client = SlskdClient::new("http://127.0.0.1:5030/", Some("secret".into()));
        assert_eq!(client.base_url, "http://127.0.0.1:5030");
        assert_eq!(client.api_key.as_deref(), Some("secret"));
    }

    #[test]
    fn test_slskd_file_result_parsing() {
        let json_str = r#"{
            "username": "AudiophileMaster",
            "filename": "Pink Floyd - Time (1973).flac",
            "size": 45182900,
            "bitrate": 960,
            "sampleRate": 44100,
            "bitDepth": 16
        }"#;

        let res: Result<SlskdFileResult, _> = serde_json::from_str(json_str);
        assert!(res.is_ok());
        let f = res.unwrap();
        assert_eq!(f.username, "AudiophileMaster");
        assert_eq!(f.bit_depth, Some(16));
    }

    #[test]
    fn test_slskd_detect_local() {
        let client = SlskdClient::detect_local();
        assert_eq!(client.base_url, "http://localhost:5030");
    }

    #[test]
    fn test_slskd_server_status_parsing() {
        let sample = r#"{
            "address": "vps.slsknet.org",
            "ipEndPoint": "208.76.170.59:2271",
            "state": "Connected, LoggedIn",
            "isConnected": true,
            "isConnecting": false,
            "isLoggedIn": true,
            "isLoggingIn": false
        }"#;

        let status: Result<SlskdServerStatus, _> = serde_json::from_str(sample);
        assert!(status.is_ok());
        let s = status.unwrap();
        assert!(s.is_connected);
        assert!(s.is_logged_in);
        assert_eq!(s.address.as_deref(), Some("vps.slsknet.org"));
    }

    #[test]
    fn test_slskd_application_info_parsing() {
        let sample = r#"{
            "user": {
                "username": "abdullah"
            },
            "server": {
                "address": "vps.slsknet.org",
                "state": "Connected, LoggedIn",
                "isConnected": true,
                "isLoggedIn": true
            }
        }"#;

        let app_info: Result<SlskdApplicationInfo, _> = serde_json::from_str(sample);
        assert!(app_info.is_ok());
        let info = app_info.unwrap();
        assert_eq!(
            info.user.and_then(|u| u.username),
            Some("abdullah".to_string())
        );
        let s = info.server.unwrap();
        assert!(s.is_connected);
        assert!(s.is_logged_in);
    }

    #[test]
    fn test_slskd_username_is_read_from_soulseek_section() {
        let config = "web:\n  port: 5030\nsoulseek:\n  username: \"alice\"\n  password: secret\n";
        assert_eq!(
            SlskdClient::username_from_config(config),
            Some("alice".to_string())
        );
        let placeholder = "soulseek:\n  username: YOUR_SOULSEEK_USERNAME\n";
        assert_eq!(SlskdClient::username_from_config(placeholder), None);
    }

    #[test]
    fn test_generate_secure_api_key() {
        let key1 = SlskdClient::generate_secure_api_key();
        let key2 = SlskdClient::generate_secure_api_key();
        assert_eq!(key1.len(), 64);
        assert_eq!(key2.len(), 64);
        assert_ne!(key1, key2);
        assert!(key1.chars().all(|c| c.is_ascii_hexdigit()));
    }

    #[test]
    fn test_login_status_variants() {
        assert!(SoulseekLoginStatus::Valid.is_valid());
        assert_eq!(SoulseekLoginStatus::Valid.display_badge(), "Verified");
        assert!(!SoulseekLoginStatus::InvalidCredentials("bad pass".into()).is_valid());
        assert_eq!(
            SoulseekLoginStatus::InvalidCredentials("bad pass".into()).display_badge(),
            "Wrong Password"
        );
        assert_eq!(
            SoulseekLoginStatus::Connecting.display_badge(),
            "Connecting"
        );
        assert_eq!(SoulseekLoginStatus::Offline.display_badge(), "Offline");
    }

    #[test]
    fn test_ensure_slskd_config() {
        let temp_dir = std::env::temp_dir().join(format!("slskd_test_{}", std::process::id()));
        let temp_path = temp_dir.join("slskd.local.yml");
        let res = SlskdClient::ensure_slskd_config_at(&temp_path, "testuser", "p@ss:word#1");
        assert!(res.is_ok());
        let (path, key) = res.unwrap();
        assert!(path.exists());
        assert_eq!(key.len(), 64);
        let content = std::fs::read_to_string(&path).unwrap();
        assert!(content.contains("username: \"testuser\""));
        assert!(content.contains("password: \"p@ss:word#1\""));
        assert!(content.contains("api_keys:"));
        assert!(content.contains("role: administrator"));
        assert!(content.contains(&key));
        assert_eq!(SlskdClient::extract_api_key_from_yaml(&content), Some(key));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(path.metadata().unwrap().permissions().mode() & 0o777, 0o600);
        }
        let _ = std::fs::remove_dir_all(&temp_dir);
    }

    #[test]
    fn test_extract_api_key_supports_modern_and_legacy_yaml() {
        let modern = "web:\n  port: 5030\n  authentication:\n    api_keys:\n      orchestria:\n        key: \"abcdef1234567890abcdef1234567890\"\n        role: administrator\n";
        assert_eq!(
            SlskdClient::extract_api_key_from_yaml(modern).as_deref(),
            Some("abcdef1234567890abcdef1234567890")
        );

        let legacy = "web:\n  authentication:\n    api_key: legacy_secret_key_123456\n";
        assert_eq!(
            SlskdClient::extract_api_key_from_yaml(legacy).as_deref(),
            Some("legacy_secret_key_123456")
        );
    }

    #[test]
    fn test_parse_log_auth_error() {
        let log = "[INF] Connecting to server...\n[ERR] Login rejected: INVALIDPASS\n";
        let err = SlskdClient::parse_log_auth_error(log);
        assert!(err.is_some());
        assert!(err.unwrap().to_lowercase().contains("password"));
    }

    /// Live end-to-end verification (run with an isolated HOME):
    /// downloads official `slskd`, spawns it with an auto-generated API key, verifies
    /// HTTP 200 on `/api/v0/server` with the key and HTTP 401 without the key, then stops `slskd`.
    #[tokio::test]
    #[ignore]
    async fn test_live_slskd_bootstrap_and_api_key_auth() {
        let cancel = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let bin =
            crate::harvest::bootstrap::ToolBootstrapper::bootstrap_slskd(|_dl, _tot| {}, cancel)
                .await
                .expect("bootstrap_slskd should download and extract slskd binary");
        assert!(
            bin.is_file(),
            "Bootstrapped slskd binary must exist: {:?}",
            bin
        );

        SlskdClient::spawn_managed_daemon_with_credentials(
            "orchestria_smoke_probe",
            "smoke_test_pass_123",
        )
        .expect("spawn_managed_daemon_with_credentials should launch slskd");

        let authed_client = SlskdClient::detect_local();
        assert!(
            authed_client.api_key.is_some(),
            "Auto-generated API key must be active"
        );

        // 1. Authenticated health check must succeed (HTTP 200 + valid JSON)
        let health = authed_client.check_server_health().await;
        assert!(
            health.is_ok(),
            "Authenticated /api/v0/server check failed (API key auth bug!): {:?}",
            health
        );

        // 2. Unauthenticated client against the exact same URL must fail with 401
        let unauthed_client = SlskdClient::new(&authed_client.base_url, None);
        let unauthed = unauthed_client.check_server_health().await;
        assert!(
            matches!(unauthed, Err(ref e) if e.contains("401")),
            "Unauthenticated request should return 401 Unauthorized, got: {:?}",
            unauthed
        );

        SlskdClient::stop_managed_daemon();
    }

    #[test]
    fn test_slskd_file_result_formatters() {
        let f1 = SlskdFileResult {
            username: "peer1".to_string(),
            filename: "Artist/Album/01 - Song.flac".to_string(),
            size: 47_185_920, // ~45 MB
            bitrate: None,
            sample_rate: Some(96000),
            bit_depth: Some(24),
            upload_speed: Some(2_097_152),
            queue_length: 0,
            probed_verdict: None,
        };
        assert!(f1.is_flac());
        assert!(!f1.is_wav());
        assert_eq!(f1.format_tag(), "FLAC");
        assert_eq!(f1.formatted_size(), "45.0 MB");
        assert_eq!(f1.formatted_resolution(), "24-bit/96kHz");
        assert_eq!(f1.formatted_bitrate(), "VBR Lossless");

        let f2 = SlskdFileResult {
            username: "peer2".to_string(),
            filename: "02 - Track.mp3".to_string(),
            size: 10_485_760,
            bitrate: Some(320),
            sample_rate: Some(44100),
            bit_depth: Some(16),
            upload_speed: None,
            queue_length: 2,
            probed_verdict: None,
        };
        assert_eq!(f2.format_tag(), "MP3");
        assert_eq!(f2.formatted_resolution(), "16-bit/44.1kHz");
        assert_eq!(f2.formatted_bitrate(), "320 kbps");
    }

    #[test]
    fn test_slskd_is_daemon_online_probe() {
        // Fast non-blocking probe returns without hanging
        let _online = SlskdClient::is_daemon_online();
    }

    #[test]
    fn minimal_result_accepts_bit_rate_alias() {
        let file: SlskdFileResult = serde_json::from_str(
            r#"{"username":"peer","filename":"song.flac","size":42,"bitRate":960}"#,
        )
        .unwrap();
        assert_eq!(file.bitrate, Some(960));
        assert_eq!(file.queue_length, 0);
        assert!(file.probed_verdict.is_none());
        assert!(file.sample_rate.is_none());
    }
}
