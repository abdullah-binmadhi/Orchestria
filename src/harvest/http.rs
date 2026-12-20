//! Process-wide shared HTTP client for Orchestria network requests.
//! Reuses TLS root certificates, DNS cache, and connection pools across callers.

use std::sync::LazyLock;
use std::time::Duration;

static SHARED_CLIENT: LazyLock<reqwest::Client> = LazyLock::new(|| {
    reqwest::Client::builder()
        .connect_timeout(Duration::from_secs(10))
        .pool_idle_timeout(Duration::from_secs(60))
        .build()
        .unwrap_or_else(|_| reqwest::Client::new())
});

/// Returns the process-wide shared HTTP client.
/// Callers should attach per-request `.timeout(...)` and any custom headers.
pub fn shared_client() -> &'static reqwest::Client {
    &SHARED_CLIENT
}
