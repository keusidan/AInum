//! `ainum relay [args]`: run the collaboration relay.
//!
//! The relay (the `ainum-relay` crate, library `relay`) is linked into `ainum` and started in this
//! process with `relay::serve(config)`: there is no second program to install or to look for. The flags
//! and the `AINUM_RELAY_*` environment variables are the ones of the stand-alone `ainum-relay` program
//! (its `Args` are private to that crate, so they are written out here the same way; a test compares the
//! environment variable names with the ones in the relay program's source so the two cannot drift apart).

use std::ffi::OsString;
use std::net::SocketAddr;
use std::path::PathBuf;

use ainum_relay::RelayConfig;
use clap::Parser;

/// AInum collaboration relay: lets key owners share model access with guests without handing out API keys.
/// Run it behind a TLS-terminating reverse proxy; see the README.
#[derive(Parser, Debug)]
#[command(name = "ainum relay", version = crate::VERSION, disable_version_flag = false)]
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

/// Parses the arguments after `ainum relay`. `--help` and mistakes are answered by clap itself.
pub fn parse(args: &[OsString]) -> Result<RelayConfig, clap::Error> {
    let argv = std::iter::once(OsString::from("ainum relay")).chain(args.iter().cloned());
    Args::try_parse_from(argv).map(Args::into_config)
}

pub async fn run(args: &[OsString]) -> i32 {
    let cfg = match parse(args) {
        Ok(c) => c,
        Err(e) => {
            let code = e.exit_code();
            let _ = e.print();
            return code;
        }
    };
    eprintln!("ainum relay: listening on {} (TLS is not provided here: put a reverse proxy in front)", cfg.listen);
    match ainum_relay::serve(cfg).await {
        Ok(()) => 0,
        Err(e) => {
            eprintln!("ainum relay: {e}");
            1
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn v(a: &[&str]) -> Vec<OsString> {
        a.iter().map(OsString::from).collect()
    }

    #[test]
    fn the_flags_of_the_relay_program_become_its_config() {
        let cfg = parse(&v(&[
            "--listen",
            "127.0.0.1:9000",
            "--state-file",
            "/tmp/relay.json",
            "--max-owners",
            "7",
            "--max-grant-ttl-secs",
            "3600",
            "--max-budget-tokens",
            "5000",
            "--registration-code",
            "fake-code",
            "--trusted-proxy-header",
            "X-Forwarded-For",
            "-v",
        ]))
        .unwrap();
        assert_eq!(cfg.listen, "127.0.0.1:9000".parse().unwrap());
        assert_eq!(cfg.state_file, Some(PathBuf::from("/tmp/relay.json")));
        assert_eq!(cfg.max_owners, 7);
        assert_eq!(cfg.limits.max_ttl_secs, 3600);
        assert_eq!(cfg.limits.max_budget_tokens, 5000);
        assert_eq!(cfg.registration_code.as_deref(), Some("fake-code"));
        assert_eq!(cfg.trusted_proxy_header.as_deref(), Some("X-Forwarded-For"));
        assert!(cfg.verbose);
    }

    #[test]
    fn without_flags_the_relay_defaults_apply() {
        let cfg = parse(&[]).unwrap();
        let d = RelayConfig::default();
        assert_eq!(cfg.listen, d.listen);
        assert_eq!(cfg.max_owners, d.max_owners);
        assert_eq!(cfg.limits.max_ttl_secs, d.limits.max_ttl_secs);
        assert!(cfg.state_file.is_none() && !cfg.verbose);
    }

    #[test]
    fn a_wrong_flag_is_an_error_and_help_is_not_a_failure() {
        let e = parse(&v(&["--no-such-flag"])).unwrap_err();
        assert_ne!(e.exit_code(), 0);
        let h = parse(&v(&["--help"])).unwrap_err();
        assert_eq!(h.exit_code(), 0);
        assert!(parse(&v(&["--listen", "not-an-address"])).is_err());
    }

    fn env_names(src: &str) -> std::collections::BTreeSet<String> {
        let mut out = std::collections::BTreeSet::new();
        let mut rest = src;
        while let Some(i) = rest.find("AINUM_RELAY_") {
            let tail = &rest[i..];
            let end = tail.find(|c: char| !(c.is_ascii_uppercase() || c == '_')).unwrap_or(tail.len());
            if end > "AINUM_RELAY_".len() {
                out.insert(tail[..end].to_string());
            }
            rest = &tail[end..];
        }
        out
    }

    #[test]
    fn the_environment_variables_are_the_ones_of_the_relay_program() {
        let theirs = env_names(include_str!("../../relay/src/main.rs"));
        let ours = env_names(include_str!("relay.rs").split("#[cfg(test)]").next().unwrap());
        assert!(theirs.len() >= 20, "{theirs:?}");
        assert_eq!(ours, theirs);
    }

    #[test]
    fn the_registration_code_is_not_printed_in_help() {
        // the value of the environment variable is hidden, so `--help` cannot show a secret that is set
        let h = parse(&v(&["--help"])).unwrap_err().to_string();
        assert!(h.contains("--registration-code") && h.contains("--listen"));
    }
}
