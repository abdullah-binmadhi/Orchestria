use super::{
    daemon, SlskdApplicationInfo, SlskdClient, SlskdDownloadStatus, SlskdFileResult,
    SlskdServerStatus, SlskdTransferFile, SoulseekLoginStatus,
};

impl SlskdClient {
    pub async fn check_server_health(&self) -> Result<SlskdServerStatus, String> {
        let url = format!("{}/api/v0/server", self.base_url);
        let resp = self
            .get(&url)
            .send()
            .await
            .map_err(|e| format!("slskd daemon unreachable: {}", e))?;

        if !resp.status().is_success() {
            return Err(format!(
                "slskd server health query returned status {}",
                resp.status()
            ));
        }

        resp.json::<SlskdServerStatus>()
            .await
            .map_err(|e| format!("Failed to parse server status: {}", e))
    }

    pub async fn get_application_info(&self) -> Result<SlskdApplicationInfo, String> {
        let url = format!("{}/api/v0/application", self.base_url);
        let resp = self
            .get(&url)
            .send()
            .await
            .map_err(|e| format!("slskd daemon unreachable: {}", e))?;

        if !resp.status().is_success() {
            return Err(format!(
                "slskd application query returned status {}",
                resp.status()
            ));
        }

        resp.json::<SlskdApplicationInfo>()
            .await
            .map_err(|e| format!("Failed to parse application info: {}", e))
    }

    /// Checks the server authentication status to detect whether credentials are valid or invalid.
    pub async fn check_login_status(&self) -> Result<SoulseekLoginStatus, String> {
        let status = self.check_server_health().await?;
        let has_managed = daemon::has_managed_child();
        if status.is_logged_in {
            Ok(SoulseekLoginStatus::Valid)
        } else if has_managed {
            if let Some(log_err) = Self::detect_recent_log_auth_error() {
                return Ok(SoulseekLoginStatus::InvalidCredentials(log_err));
            }
            if status.is_connected && !status.is_logging_in {
                let state_low = status.state.as_deref().unwrap_or("").to_ascii_lowercase();
                if state_low.contains("invalid")
                    || state_low.contains("reject")
                    || state_low.contains("fail")
                    || state_low.contains("error")
                {
                    let reason = status
                        .state
                        .unwrap_or_else(|| "Invalid username or password".to_string());
                    return Ok(SoulseekLoginStatus::InvalidCredentials(reason));
                }
                return Ok(SoulseekLoginStatus::Connecting);
            }
            if status.is_connecting || status.is_logging_in {
                Ok(SoulseekLoginStatus::Connecting)
            } else {
                Ok(SoulseekLoginStatus::Offline)
            }
        } else if status.is_connected && !status.is_logging_in {
            let state_low = status.state.as_deref().unwrap_or("").to_ascii_lowercase();
            if state_low.contains("invalid")
                || state_low.contains("reject")
                || state_low.contains("fail")
            {
                let reason = status
                    .state
                    .unwrap_or_else(|| "Invalid username or password".to_string());
                Ok(SoulseekLoginStatus::InvalidCredentials(reason))
            } else {
                Ok(SoulseekLoginStatus::Connecting)
            }
        } else if status.is_connecting || status.is_logging_in {
            Ok(SoulseekLoginStatus::Connecting)
        } else {
            Ok(SoulseekLoginStatus::Offline)
        }
    }

    /// Safely percent-encodes an untrusted URL path segment (`username`, `search_id`, `transfer_id`).
    pub fn percent_encode_path_segment(input: &str) -> String {
        let mut out = String::with_capacity(input.len());
        for b in input.bytes() {
            if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
                out.push(b as char);
            } else {
                out.push_str(&format!("%{:02X}", b));
            }
        }
        out
    }

    /// Initiates a search query on the Soulseek network.
    pub async fn start_search(&self, text: &str) -> Result<String, String> {
        let url = format!("{}/api/v0/searches", self.base_url);
        let body = serde_json::json!({
            "searchText": text
        });

        let resp = self
            .post(&url)
            .json(&body)
            .send()
            .await
            .map_err(|e| format!("Failed to initiate search: {}", e))?;

        if !resp.status().is_success() {
            return Err(format!("Search initiation error: HTTP {}", resp.status()));
        }

        let json: serde_json::Value = resp
            .json()
            .await
            .map_err(|e| format!("Failed to parse response: {}", e))?;

        let id = json["id"]
            .as_str()
            .ok_or_else(|| "Search ID not found in response".to_string())?;

        Ok(id.to_string())
    }

    /// Fetches search results for an active search ID.
    pub async fn get_search_results(
        &self,
        search_id: &str,
    ) -> Result<Vec<SlskdFileResult>, String> {
        let url = format!(
            "{}/api/v0/searches/{}/responses",
            self.base_url,
            Self::percent_encode_path_segment(search_id)
        );
        let resp = self
            .get(&url)
            .send()
            .await
            .map_err(|e| format!("Failed to query search results: {}", e))?;

        if !resp.status().is_success() {
            return Err(format!("Query results error: HTTP {}", resp.status()));
        }

        let json: serde_json::Value = resp
            .json()
            .await
            .map_err(|e| format!("Failed to parse JSON: {}", e))?;

        let mut results = Vec::new();
        let resp_list_opt = json
            .as_array()
            .or_else(|| json.get("responses").and_then(|r| r.as_array()));

        if let Some(responses) = resp_list_opt {
            for r in responses {
                let username = r["username"].as_str().unwrap_or_default().to_string();
                let upload_speed = r["uploadSpeed"].as_u64();
                let queue_length = r["queueLength"].as_u64().map(|v| v as u32).unwrap_or(0);

                if let Some(files) = r["files"].as_array() {
                    for f in files {
                        let filename = f["filename"].as_str().unwrap_or_default().to_string();
                        let size = f["size"].as_u64().unwrap_or_default();
                        let bitrate = f["bitRate"].as_u64().map(|v| v as u32);
                        let sample_rate = f["sampleRate"].as_u64().map(|v| v as u32);
                        let bit_depth = f["bitDepth"].as_u64().map(|v| v as u32);

                        results.push(SlskdFileResult {
                            username: username.clone(),
                            filename,
                            size,
                            bitrate,
                            sample_rate,
                            bit_depth,
                            upload_speed,
                            queue_length,
                            probed_verdict: None,
                        });
                    }
                }
            }
        }

        Ok(results)
    }

    /// Deletes a search on the Soulseek network, stopping peer listening in slskd.
    pub async fn delete_search(&self, search_id: &str) -> Result<(), String> {
        let url = format!(
            "{}/api/v0/searches/{}",
            self.base_url,
            Self::percent_encode_path_segment(search_id)
        );
        let _ = self.delete(&url).send().await;
        Ok(())
    }

    /// Fetches all currently active download transfers across all peers.
    pub async fn get_active_transfers(&self) -> Result<Vec<SlskdTransferFile>, String> {
        self.transfers("downloads").await
    }

    pub(crate) async fn transfers(
        &self,
        direction: &str,
    ) -> Result<Vec<SlskdTransferFile>, String> {
        let url = format!("{}/api/v0/transfers/{}", self.base_url, direction);
        let resp = self
            .get(&url)
            .send()
            .await
            .map_err(|e| format!("Query transfers error: {}", e))?;

        if !resp.status().is_success() {
            return Err(format!("Query transfers error: HTTP {}", resp.status()));
        }

        let json: serde_json::Value = resp
            .json()
            .await
            .map_err(|e| format!("Failed to parse transfers JSON: {}", e))?;

        let mut transfers = Vec::new();
        if let Some(user_arr) = json.as_array() {
            for user_obj in user_arr {
                let username = user_obj["username"]
                    .as_str()
                    .unwrap_or_default()
                    .to_string();
                if let Some(dir_arr) = user_obj["directories"].as_array() {
                    for dir_obj in dir_arr {
                        if let Some(files) = dir_obj["files"].as_array() {
                            for f in files {
                                let filename =
                                    f["filename"].as_str().unwrap_or_default().to_string();
                                let size = f["size"].as_u64().unwrap_or_default();
                                let state = f["state"].as_str().unwrap_or("Unknown").to_string();
                                let bytes_transferred =
                                    f["bytesTransferred"].as_u64().unwrap_or_default();
                                let percent_complete =
                                    f["percentComplete"].as_f64().unwrap_or(0.0) as f32;
                                let average_speed = f["averageSpeed"].as_f64().unwrap_or(0.0);
                                let remaining_time =
                                    f["remainingTime"].as_str().map(|s| s.to_string());

                                transfers.push(SlskdTransferFile {
                                    username: username.clone(),
                                    filename,
                                    size,
                                    state,
                                    bytes_transferred,
                                    percent_complete,
                                    average_speed,
                                    remaining_time,
                                });
                            }
                        }
                    }
                }
            }
        }

        Ok(transfers)
    }

    /// Returns the active download directory for slskd.
    pub async fn get_downloads_dir(&self) -> std::path::PathBuf {
        let url = format!("{}/api/v0/options", self.base_url);
        if let Ok(resp) = self.get(&url).send().await {
            if let Ok(json) = resp.json::<serde_json::Value>().await {
                if let Some(p) = json
                    .get("directories")
                    .and_then(|d| d.get("downloads"))
                    .and_then(|v| v.as_str())
                {
                    let path = std::path::PathBuf::from(p);
                    if path.exists() {
                        return path;
                    }
                }
            }
        }
        let home = std::env::var("HOME").unwrap_or_else(|_| ".".to_string());
        let mac_default =
            std::path::PathBuf::from(&home).join("Library/Application Support/slskd/downloads");
        if mac_default.exists() {
            return mac_default;
        }
        let xdg_default = std::path::PathBuf::from(&home).join(".local/share/slskd/downloads");
        if xdg_default.exists() {
            return xdg_default;
        }
        std::path::PathBuf::from(&home).join("Music")
    }

    pub(crate) async fn sharing_data(&self, endpoint: &str) -> Result<serde_json::Value, String> {
        let url = format!("{}/api/v0/{}", self.base_url, endpoint);
        self.get(&url)
            .send()
            .await
            .and_then(|r| r.error_for_status())
            .map_err(|e| e.to_string())?
            .json()
            .await
            .map_err(|e| e.to_string())
    }

    /// Triggers a re-scan of configured shares in slskd to update published file count.
    pub async fn trigger_shares_scan(&self) -> Result<(), String> {
        let url = format!("{}/api/v0/shares", self.base_url);
        let resp = self
            .put(&url)
            .send()
            .await
            .map_err(|e| format!("Trigger shares scan error: {}", e))?;

        if resp.status().is_success() || resp.status() == reqwest::StatusCode::CONFLICT {
            Ok(())
        } else {
            Err(format!(
                "Trigger shares scan failed: HTTP {}",
                resp.status()
            ))
        }
    }

    /// Queues a file for download from a Soulseek user.
    pub async fn queue_download(
        &self,
        username: &str,
        filename: &str,
        size: u64,
    ) -> Result<(), String> {
        let enc_user = Self::percent_encode_path_segment(username);
        let url = format!("{}/api/v0/transfers/downloads/{}", self.base_url, enc_user);
        let body = serde_json::json!([
            {
                "filename": filename,
                "size": size
            }
        ]);

        let resp = self
            .post(&url)
            .json(&body)
            .send()
            .await
            .map_err(|e| format!("Download request failed: {}", e))?;

        if !resp.status().is_success() {
            return Err(format!("Download error: HTTP {}", resp.status()));
        }

        Ok(())
    }

    /// Cancels an active or queued download in `slskd` by matching `(username, filename)` to its transfer ID.
    pub async fn cancel_download(&self, username: &str, filename: &str) -> Result<(), String> {
        let enc_user = Self::percent_encode_path_segment(username);
        let list_url = format!("{}/api/v0/transfers/downloads/{}", self.base_url, enc_user);
        if let Ok(resp) = self.get(&list_url).send().await {
            if let Ok(json) = resp.json::<serde_json::Value>().await {
                if let Some(dirs) = json.get("directories").and_then(|d| d.as_array()) {
                    for d in dirs {
                        if let Some(files) = d.get("files").and_then(|f| f.as_array()) {
                            for f in files {
                                if f.get("filename").and_then(|v| v.as_str()) == Some(filename) {
                                    if let Some(id) = f.get("id").and_then(|v| v.as_str()) {
                                        let enc_id = Self::percent_encode_path_segment(id);
                                        let del_url = format!(
                                            "{}/api/v0/transfers/downloads/{}/{}?remove=true",
                                            self.base_url, enc_user, enc_id
                                        );
                                        let _ = self.delete(&del_url).send().await;
                                        return Ok(());
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
        Ok(())
    }

    /// Fetches all active downloads and their current transfer states.
    pub async fn get_active_downloads(&self) -> Result<Vec<SlskdDownloadStatus>, String> {
        let url = format!("{}/api/v0/transfers/downloads", self.base_url);
        let resp = self
            .get(&url)
            .send()
            .await
            .map_err(|e| format!("Failed to get downloads: {}", e))?;

        if !resp.status().is_success() {
            return Err(format!("Downloads status error: HTTP {}", resp.status()));
        }

        let json: serde_json::Value = resp
            .json()
            .await
            .map_err(|e| format!("Failed to parse downloads JSON: {}", e))?;

        let mut downloads = Vec::new();
        if let Some(arr) = json.as_array() {
            for item in arr {
                let username = item["username"].as_str().unwrap_or_default().to_string();
                let filename = item["filename"].as_str().unwrap_or_default().to_string();
                let bytes_transferred = item["bytesTransferred"].as_f64().unwrap_or(0.0);
                let size = item["size"].as_f64().unwrap_or(1.0);
                let speed = item["speed"].as_u64().unwrap_or(0);
                let state = item["state"].as_str().unwrap_or("Unknown").to_string();

                let percent = ((bytes_transferred / size.max(1.0)) * 100.0) as f32;

                downloads.push(SlskdDownloadStatus {
                    username,
                    filename,
                    percent: percent.clamp(0.0, 100.0),
                    speed_bytes_per_sec: speed,
                    state,
                });
            }
        }

        Ok(downloads)
    }
}
