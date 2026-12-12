//! Every setting of the relay. The defaults live here and nowhere else; `main.rs` only overrides them.

use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::Arc;

use arce_base::collab::scope::ScopeLimits;

/// Receives log lines (already scrubbed of tokens). Without one, lines go to stderr.
pub type LogSink = Arc<dyn Fn(&str) + Send + Sync>;

#[derive(Clone)]
pub struct RelayConfig {
    pub listen: SocketAddr,
    /// The URL guests use to reach the relay (shown in invites); informational.
    pub public_url: Option<String>,
    /// JSON snapshot of owners, requests and grants (no key, no token, no prompt). `None` = memory only.
    pub state_file: Option<PathBuf>,
    pub snapshot_interval_secs: u64,
    pub sweep_interval_secs: u64,
    pub max_owners: usize,
    /// When set, `POST /v1/collab/owners` needs this value in `X-Ainum-Registration`.
    pub registration_code: Option<String>,
    /// Per client address and minute: unauthenticated endpoints and failed authentications.
    pub ip_rate_per_minute: u32,
    /// Header that carries the client address when the relay runs behind a reverse proxy (the last entry is used).
    pub trusted_proxy_header: Option<String>,
    pub max_body_bytes: usize,
    pub max_ws_message_bytes: usize,
    pub max_pending_per_owner: usize,
    pub max_grants_per_owner: usize,
    pub pending_request_ttl_secs: u64,
    /// Wrong pairing codes tolerated per owner and minute.
    pub pairing_failures_per_minute: u32,
    /// The operator's ceiling for grants (an owner agent applies its own, lower, ones as well).
    pub limits: ScopeLimits,
    pub signature_skew_secs: u64,
    pub job_first_byte_timeout_secs: u64,
    pub job_idle_timeout_secs: u64,
    pub assumed_max_tokens: u64,
    pub max_usage_log_entries: usize,
    pub ended_grant_retention_secs: u64,
    pub ws_ping_secs: u64,
    /// How long a stop waits for running requests.
    pub shutdown_grace_secs: u64,
    pub verbose: bool,
    pub log_sink: Option<LogSink>,
}

impl Default for RelayConfig {
    fn default() -> Self {
        Self {
            listen: "127.0.0.1:8787".parse().expect("valid default address"),
            public_url: None,
            state_file: None,
            snapshot_interval_secs: 60,
            sweep_interval_secs: 30,
            max_owners: 100,
            registration_code: None,
            ip_rate_per_minute: 60,
            trusted_proxy_header: None,
            max_body_bytes: 1 << 20,
            max_ws_message_bytes: 4 << 20,
            max_pending_per_owner: 20,
            max_grants_per_owner: 50,
            pending_request_ttl_secs: 86_400,
            pairing_failures_per_minute: 10,
            limits: ScopeLimits::default(),
            signature_skew_secs: 300,
            job_first_byte_timeout_secs: 60,
            job_idle_timeout_secs: 120,
            assumed_max_tokens: 4096,
            max_usage_log_entries: 1000,
            ended_grant_retention_secs: 7 * 86_400,
            ws_ping_secs: 30,
            shutdown_grace_secs: 10,
            verbose: false,
            log_sink: None,
        }
    }
}

impl std::fmt::Debug for RelayConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RelayConfig")
            .field("listen", &self.listen)
            .field("public_url", &self.public_url)
            .field("state_file", &self.state_file)
            .field("max_owners", &self.max_owners)
            .field("registration_code", &self.registration_code.as_ref().map(|_| "***"))
            .finish_non_exhaustive()
    }
}
