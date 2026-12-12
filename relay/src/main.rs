use std::net::SocketAddr;
use std::path::PathBuf;

use clap::Parser;
use relay::RelayConfig;

/// AInum collaboration relay: lets key owners share model access with guests without handing out API keys.
/// Run it behind a TLS-terminating reverse proxy; see the README.
#[derive(Parser, Debug)]
#[command(name = "ainum-relay", version)]
struct Args {
    /// Address to listen on.
    #[arg(long, env = "AINUM_RELAY_LISTEN")]
    listen: Option<SocketAddr>,
    /// The URL guests reach this relay at (informational).
    #[arg(long, env = "AINUM_RELAY_PUBLIC_URL")]
    public_url: Option<String>,
    /// JSON snapshot file for owners, requests and grants (never keys, tokens or prompts). Default: memory only.
    #[arg(long, env = "AINUM_RELAY_STATE_FILE")]
    state_file: Option<PathBuf>,
    #[arg(long, env = "AINUM_RELAY_SNAPSHOT_INTERVAL_SECS")]
    snapshot_interval_secs: Option<u64>,
    #[arg(long, env = "AINUM_RELAY_MAX_OWNERS")]
    max_owners: Option<usize>,
    /// Require this value in `X-Ainum-Registration` to register an owner.
    #[arg(long, env = "AINUM_RELAY_REGISTRATION_CODE", hide_env_values = true)]
    registration_code: Option<String>,
    /// Requests per minute and client address on unauthenticated endpoints and for failed logins.
    #[arg(long, env = "AINUM_RELAY_IP_RATE_PER_MINUTE")]
    ip_rate_per_minute: Option<u32>,
    /// Header with the client address behind a reverse proxy (for example `X-Forwarded-For`; the last entry is used).
    #[arg(long, env = "AINUM_RELAY_TRUSTED_PROXY_HEADER")]
    trusted_proxy_header: Option<String>,
    #[arg(long, env = "AINUM_RELAY_MAX_BODY_BYTES")]
    max_body_bytes: Option<usize>,
    #[arg(long, env = "AINUM_RELAY_MAX_PENDING_PER_OWNER")]
    max_pending_per_owner: Option<usize>,
    #[arg(long, env = "AINUM_RELAY_MAX_GRANTS_PER_OWNER")]
    max_grants_per_owner: Option<usize>,
    #[arg(long, env = "AINUM_RELAY_PENDING_REQUEST_TTL_SECS")]
    pending_request_ttl_secs: Option<u64>,
    /// Longest lifetime of a grant (seconds).
    #[arg(long, env = "AINUM_RELAY_MAX_GRANT_TTL_SECS")]
    max_grant_ttl_secs: Option<u64>,
    /// Largest token budget of a grant.
    #[arg(long, env = "AINUM_RELAY_MAX_BUDGET_TOKENS")]
    max_budget_tokens: Option<u64>,
    #[arg(long, env = "AINUM_RELAY_MAX_REQUESTS_PER_MINUTE")]
    max_requests_per_minute: Option<u32>,
    #[arg(long, env = "AINUM_RELAY_MAX_CONCURRENCY")]
    max_concurrency: Option<u32>,
    #[arg(long, env = "AINUM_RELAY_SIGNATURE_SKEW_SECS")]
    signature_skew_secs: Option<u64>,
    #[arg(long, env = "AINUM_RELAY_JOB_FIRST_BYTE_TIMEOUT_SECS")]
    job_first_byte_timeout_secs: Option<u64>,
    #[arg(long, env = "AINUM_RELAY_JOB_IDLE_TIMEOUT_SECS")]
    job_idle_timeout_secs: Option<u64>,
    #[arg(long, env = "AINUM_RELAY_ASSUMED_MAX_TOKENS")]
    assumed_max_tokens: Option<u64>,
    #[arg(long, env = "AINUM_RELAY_MAX_USAGE_LOG_ENTRIES")]
    max_usage_log_entries: Option<usize>,
    /// Log events (ids only, never keys, tokens or prompts) to stderr.
    #[arg(long, short)]
    verbose: bool,
}

impl Args {
    fn into_config(self) -> RelayConfig {
        let mut c = RelayConfig::default();
        macro_rules! set {
            ($($field:ident),*) => {$( if let Some(v) = self.$field { c.$field = v; } )*};
        }
        set!(
            listen,
            snapshot_interval_secs,
            max_owners,
            ip_rate_per_minute,
            max_body_bytes,
            max_pending_per_owner,
            max_grants_per_owner,
            pending_request_ttl_secs,
            signature_skew_secs,
            job_first_byte_timeout_secs,
            job_idle_timeout_secs,
            assumed_max_tokens,
            max_usage_log_entries
        );
        c.public_url = self.public_url;
        c.state_file = self.state_file;
        c.registration_code = self.registration_code;
        c.trusted_proxy_header = self.trusted_proxy_header;
        if let Some(v) = self.max_grant_ttl_secs {
            c.limits.max_ttl_secs = v;
        }
        if let Some(v) = self.max_budget_tokens {
            c.limits.max_budget_tokens = v;
        }
        if let Some(v) = self.max_requests_per_minute {
            c.limits.max_requests_per_minute = v;
        }
        if let Some(v) = self.max_concurrency {
            c.limits.max_concurrency = v;
        }
        c.verbose = self.verbose;
        c
    }
}

#[tokio::main]
async fn main() {
    let cfg = Args::parse().into_config();
    eprintln!("ainum-relay listening on {} (TLS is not provided here: put a reverse proxy in front)", cfg.listen);
    if let Err(e) = relay::serve(cfg).await {
        eprintln!("ainum-relay: {e}");
        std::process::exit(1);
    }
}
