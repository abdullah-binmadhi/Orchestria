use super::*;

/// Persisted onboarding state so Orchestria remembers setup completion & post-reboot recovery.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct SetupPersistence {
    pub completed_driver_version: u32,
    pub limited_mode_accepted: bool,
    pub pending_reboot_verification: bool,
    #[serde(default)]
    pub preferred_mode: Option<ListeningMode>,
}

impl SetupPersistence {
    pub fn default_path() -> PathBuf {
        crate::driver::bundle::user_driver_cache_dir().join("setup_state.json")
    }

    pub fn load() -> Self {
        Self::load_from_path(&Self::default_path())
    }

    pub fn load_from_path(path: &Path) -> Self {
        std::fs::read_to_string(path)
            .ok()
            .and_then(|s| serde_json::from_str::<Self>(&s).ok())
            .unwrap_or_default()
    }

    pub fn save(&self) {
        let _ = self.save_to_path(&Self::default_path());
    }

    pub fn save_to_path(&self, path: &Path) -> std::io::Result<()> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let body = serde_json::to_string_pretty(self)?;
        std::fs::write(path, body)
    }
}
