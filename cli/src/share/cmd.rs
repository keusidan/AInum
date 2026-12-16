//! `arce share ...` (and `ainum share ...`): the commands of the two roles.
//!
//! Owner: register with a relay, serve, look at requests, approve with limits, deny, block, pause,
//! edit, revoke, usage, rotate the pairing code. Guest: join with an invite, status, leave. The API key
//! of an owner never leaves the owner's device: guests only ever hold a grant token for the relay.

use anyhow::{Result, bail};
use arce_base::collab::grant::GrantState;
use arce_base::collab::protocol::{AccessRequestView, GrantView, RequestStatus};
use clap::{Args, Subcommand};
use tokio_util::sync::CancellationToken;

use super::forms::{self, ApprovalForm, describe_scope, group, jp_duration};
use super::guest::{self, GuestState, JoinOptions, JoinProgress, Poll};
use super::owner::{self, OwnerCtx};
use super::owner_socket::SocketEvent;
use super::serve::{self, ServeEvent};
use crate::settings::{self, Paths, ShareSettings};
use crate::theme::{accent, amber, faint, green, muted, red};
use crate::ui::pad;

#[derive(Subcommand)]
pub enum ShareCmd {
    /// Let other people use a model with your key (the key is never handed over)
    Owner {
        #[command(subcommand)]
        action: OwnerCmd,
    },
    /// Accept an invite and use someone else's model
    Join {
        /// The invite text (ainum-collab://invite?...)
        invite: String,
        /// A note for the owner (who you are, what it's for)
        #[arg(long)]
        note: Option<String>,
        /// Intended use (short)
        #[arg(long = "use")]
        intended_use: Option<String>,
        /// Your name as the owner sees it
        #[arg(long)]
        name: Option<String>,
    },
    /// The shares you use (remaining budget, expiry)
    Status,
    /// Leave a share (removes the provider and the token)
    Leave {
        /// Provider id or owner name (optional when there is only one)
        who: Option<String>,
    },
}

/// The limits of an approval or an edit. What is left out stays as it is (the template, or the grant).
#[derive(Args, Default, Clone)]
pub struct FormArgs {
    /// Models to grant (comma-separated, shared models only)
    #[arg(long, value_delimiter = ',')]
    pub models: Vec<String>,
    /// Budget (tokens)
    #[arg(long)]
    pub budget_tokens: Option<u64>,
    /// Budget period (1d, 12h, none = for the whole grant)
    #[arg(long)]
    pub period: Option<String>,
    /// Requests per minute
    #[arg(long)]
    pub rpm: Option<u32>,
    /// Concurrent requests
    #[arg(long)]
    pub concurrency: Option<u32>,
    /// Grant length (24h, 7d; when editing, counted from now)
    #[arg(long)]
    pub ttl: Option<String>,
    /// Allow tool use
    #[arg(long)]
    pub allow_tools: bool,
    /// Require a signature on every request (the standard AInum connection can't sign yet, so only for guests that can)
    #[arg(long)]
    pub require_signature: bool,
}

impl FormArgs {
    pub fn to_form(&self) -> Result<ApprovalForm> {
        let ttl = |v: &Option<String>| v.as_deref().map(forms::parse_duration).transpose().map_err(anyhow::Error::msg);
        Ok(ApprovalForm {
            models: (!self.models.is_empty()).then(|| self.models.clone()),
            budget_tokens: self.budget_tokens,
            period_secs: self.period.as_deref().map(forms::parse_period).transpose().map_err(anyhow::Error::msg)?,
            requests_per_minute: self.rpm,
            max_concurrency: self.concurrency,
            ttl_secs: ttl(&self.ttl)?,
            allow_tools: self.allow_tools.then_some(true),
            require_signature: self.require_signature.then_some(true),
        })
    }
}

#[derive(Subcommand)]
pub enum OwnerCmd {
    /// Register with a relay (creates a key and an invite; the code is shown only this once)
    Register {
        #[arg(long)]
        relay: Option<String>,
        /// Name shown to guests
        #[arg(long)]
        name: Option<String>,
        /// When the relay asks for a registration code
        #[arg(long)]
        registration_code: Option<String>,
    },
    /// Run the sharing agent (connects to the relay and serves guest requests with your key)
    Serve,
    /// Status (registration, agent, shared models, limits)
    Status,
    /// Requests waiting for approval
    Requests,
    /// Approve (values over the limits are rejected, not rounded down)
    Approve {
        id: String,
        #[command(flatten)]
        form: FormArgs,
    },
    /// Decline
    Deny { id: String },
    /// Decline and block future requests from this key
    Block { id: String },
    /// List grants (with usage)
    Grants,
    /// Pause (from the next request)
    Pause { grant: String },
    /// Resume
    Resume { grant: String },
    /// Revoke (unusable from the next request)
    Revoke { grant: String },
    /// Change the limits
    Edit {
        grant: String,
        #[command(flatten)]
        form: FormArgs,
    },
    /// Usage history (time, model, tokens; content is not kept)
    Usage {
        grant: String,
        #[arg(long, default_value_t = 20)]
        limit: u32,
    },
    /// Make a new invite code (the old code stops working)
    RotateCode,
    /// Shared models and their status
    Models,
    /// Share a model (provider|model)
    Enable { entry: String },
    /// Stop sharing a model (provider|model or model name)
    Disable { entry: String },
    /// Leave the relay (revokes every grant and deletes the key)
    Unregister,
}

pub async fn run(cmd: &ShareCmd, paths: &Paths) -> Result<()> {
    match cmd {
        ShareCmd::Owner { action } => owner_cmd(action, paths).await,
        ShareCmd::Join { invite, note, intended_use, name } => join_cmd(paths, invite, note, intended_use, name).await,
        ShareCmd::Status => status_cmd(paths).await,
        ShareCmd::Leave { who } => {
            let who = guest::leave(paths, who.as_deref()).await?;
            println!("{} Left the share from {who}", green("✓"));
            println!(
                "{}",
                faint(
                    "The grant on the owner's side stays until the owner revokes it. The token and provider were removed from this device"
                )
            );
            Ok(())
        }
    }
}

pub fn fmt_time(secs: u64) -> String {
    chrono::DateTime::from_timestamp(secs as i64, 0)
        .map(|t| t.with_timezone(&chrono::Local).format("%Y-%m-%d %H:%M").to_string())
        .unwrap_or_else(|| secs.to_string())
}

pub fn state_label(s: GrantState) -> &'static str {
    match s {
        GrantState::Active => "active",
        GrantState::Paused => "paused",
        GrantState::Expired => "expired",
        GrantState::Revoked => "revoked",
    }
}

fn state_painted(s: GrantState) -> String {
    match s {
        GrantState::Active => green(state_label(s)),
        GrantState::Paused => amber(state_label(s)),
        _ => red(state_label(s)),
    }
}

fn print_request(r: &AccessRequestView) {
    println!("{} {}  {}", accent(&r.request_id), r.guest_name, faint(&format!("key fingerprint {}", r.guest_fingerprint)));
    if !r.note.is_empty() {
        println!("    Note: {}", r.note);
    }
    if !r.intended_use.is_empty() {
        println!("    Intended use: {}", r.intended_use);
    }
    if let Some(s) = &r.requested {
        println!("    Requested: {}", describe_scope(s));
    }
}

fn print_grant(g: &GrantView) {
    let remaining = match g.scope.budget.period_secs {
        Some(_) => format!("{} / {} tokens left this period", group(g.usage.remaining_tokens), group(g.scope.budget.tokens)),
        None => format!("{} / {} tokens left", group(g.usage.remaining_tokens), group(g.scope.budget.tokens)),
    };
    println!(
        "{} {} {} {}",
        accent(&g.grant_id),
        pad(&g.guest_name, 16),
        state_painted(g.state),
        faint(&format!("fingerprint {}", g.guest_fingerprint))
    );
    println!("    {}", describe_scope(&g.scope));
    println!(
        "    {} · total {} requests, {} tokens · expires {}",
        remaining,
        g.usage.total_requests,
        group(g.usage.total_tokens),
        fmt_time(g.expires_at)
    );
}

async fn owner_cmd(action: &OwnerCmd, paths: &Paths) -> Result<()> {
    match action {
        OwnerCmd::Register { relay, name, registration_code } => {
            let r = owner::register(paths, relay.as_deref(), name.as_deref(), registration_code.as_deref()).await?;
            println!("{} Registered as owner: {}", green("✓"), accent(&r.identity.owner_id));
            println!("  Relay: {}   Name: {}", r.identity.relay_url, r.identity.name);
            println!(
                "  Invite code: {}   {}",
                accent(&r.pairing_code),
                faint("(shown only this once; to make a new one: ainum share owner rotate-code)")
            );
            println!("  Invite text (send it to your guest):");
            println!("  {}", r.invite);
            println!("{}", faint("The key (seed) is stored only in the key store. Your API key never goes to the guest or the relay"));
            if arce_base::provider::sends_secrets_in_the_clear(&r.identity.relay_url) {
                eprintln!("{} This relay address is not encrypted (tokens and requests could be read; use https)", amber("▲"));
            }
            let s = ShareSettings::load(paths);
            if s.models.is_empty() {
                println!("{}", faint("Next: ainum share owner enable <provider|model>  →  ainum share owner serve"));
            } else {
                println!("{}", faint("Next: ainum share owner serve"));
            }
        }
        OwnerCmd::Serve => serve_cmd(paths).await?,
        OwnerCmd::Status => owner_status(paths).await?,
        OwnerCmd::Requests => {
            let ctx = OwnerCtx::load(paths)?;
            let list = ctx.pending().await?;
            if list.is_empty() {
                println!("{}", muted("No requests waiting for approval"));
            }
            for r in &list {
                print_request(r);
            }
            if !list.is_empty() {
                println!("{}", faint("Approve: ainum share owner approve <id>   Decline: deny <id>   Decline and block: block <id>"));
            }
        }
        OwnerCmd::Approve { id, form } => {
            let ctx = OwnerCtx::load(paths)?;
            let view = ctx.approve(id, &form.to_form()?).await?;
            println!("{} Approved: {} → {} (fingerprint {})", green("✓"), accent(&view.grant_id), view.guest_name, view.guest_fingerprint);
            println!("    {}", describe_scope(&view.scope));
            println!("    Expires {} ({})", fmt_time(view.expires_at), jp_duration(view.expires_at.saturating_sub(view.created_at)));
            agent_note(&ctx);
        }
        OwnerCmd::Deny { id } => {
            OwnerCtx::load(paths)?.deny(id, false).await?;
            println!("{} Declined", green("✓"));
        }
        OwnerCmd::Block { id } => {
            OwnerCtx::load(paths)?.deny(id, true).await?;
            println!("{} Declined, and future requests from this key will be blocked", green("✓"));
        }
        OwnerCmd::Grants => {
            let ctx = OwnerCtx::load(paths)?;
            let list = ctx.grants().await?;
            if list.is_empty() {
                println!("{}", muted("No grants"));
            }
            for g in &list {
                print_grant(g);
            }
        }
        OwnerCmd::Pause { grant } => {
            let ctx = OwnerCtx::load(paths)?;
            let g = ctx.set_paused(grant, true).await?;
            println!("{} Paused {} (from the next request)", green("✓"), g.grant_id);
            agent_note(&ctx);
        }
        OwnerCmd::Resume { grant } => {
            let ctx = OwnerCtx::load(paths)?;
            let g = ctx.set_paused(grant, false).await?;
            println!("{} Resumed {}", green("✓"), g.grant_id);
            agent_note(&ctx);
        }
        OwnerCmd::Revoke { grant } => {
            let ctx = OwnerCtx::load(paths)?;
            let g = ctx.revoke(grant).await?;
            println!("{} Revoked {} (unusable from the next request)", green("✓"), g.grant_id);
            agent_note(&ctx);
        }
        OwnerCmd::Edit { grant, form } => {
            let ctx = OwnerCtx::load(paths)?;
            let g = ctx.edit(grant, &form.to_form()?).await?;
            println!("{} Changed {}", green("✓"), g.grant_id);
            println!("    {}", describe_scope(&g.scope));
            println!("    Expires {}", fmt_time(g.expires_at));
            agent_note(&ctx);
        }
        OwnerCmd::Usage { grant, limit } => {
            let ctx = OwnerCtx::load(paths)?;
            let list = ctx.usage(grant, *limit).await?;
            if list.is_empty() {
                println!("{}", muted("Not used yet"));
            }
            for e in list {
                println!(
                    "{} {} in {} out {} {}",
                    fmt_time(e.time),
                    pad(&e.model, 24),
                    group(e.prompt_tokens),
                    group(e.completion_tokens),
                    faint(&format!("HTTP {}", e.status))
                );
            }
            println!("{}", faint("Content (questions and answers) is not recorded"));
        }
        OwnerCmd::RotateCode => {
            let ctx = OwnerCtx::load(paths)?;
            let invite = ctx.rotate_code().await?;
            println!("{} Made a new invite code (the old code no longer works; shown only this once)", green("✓"));
            println!("  {invite}");
        }
        OwnerCmd::Models => {
            let s = ShareSettings::load(paths);
            let e = super::upstream::enabled_models(&s, &super::upstream::owner_providers(paths));
            if s.models.is_empty() {
                println!("{}", muted("No shared models (ainum share owner enable <provider|model>)"));
            }
            for (m, p) in &e.models {
                println!("{} {}", accent(&pad(m, 28)), faint(&format!("← {p}")));
            }
            for p in &e.problems {
                println!("{} {p}", amber("▲"));
            }
        }
        OwnerCmd::Enable { entry } => {
            let mut s = ShareSettings::load(paths);
            let entry = entry.trim().to_string();
            let probe = ShareSettings { models: vec![entry.clone()], ..Default::default() };
            let e = super::upstream::enabled_models(&probe, &super::upstream::owner_providers(paths));
            if let Some(p) = e.problems.first() {
                bail!("{p}");
            }
            if !s.models.contains(&entry) {
                s.models.push(entry.clone());
            }
            settings::set_share_value(paths, "share.models", serde_json::json!(s.models))?;
            println!("{} Shared {entry} (a running agent picks this up on restart)", green("✓"));
        }
        OwnerCmd::Disable { entry } => {
            let mut s = ShareSettings::load(paths);
            let before = s.models.len();
            s.models.retain(|m| m != entry && m.split_once('|').map(|(_, id)| id) != Some(entry.as_str()));
            if s.models.len() == before {
                bail!("{entry} is not shared");
            }
            settings::set_share_value(paths, "share.models", serde_json::json!(s.models))?;
            println!(
                "{} Stopped sharing {entry} (existing grants are refused on their next request; restart the agent to be sure)",
                green("✓")
            );
        }
        OwnerCmd::Unregister => {
            owner::unregister(paths).await?;
            println!("{} Left the relay (all grants revoked, key deleted)", green("✓"));
        }
    }
    Ok(())
}

/// After a change that the running agent must pick up.
fn agent_note(ctx: &OwnerCtx) {
    if ctx.agent_running() {
        println!("{}", faint("Told the running agent"));
    } else {
        println!("{}", amber("▲ The sharing agent is not running. This takes effect the next time you run ainum share owner serve"));
    }
}

async fn owner_status(paths: &Paths) -> Result<()> {
    let ctx = OwnerCtx::load(paths)?;
    println!("{} {}  {}", muted("Owner"), accent(&ctx.identity.owner_id), faint(&ctx.identity.name));
    println!("{} {}", muted("Relay"), ctx.identity.relay_url);
    println!("{} {}", muted("Agent"), if ctx.agent_running() { green("running") } else { amber("stopped (ainum share owner serve)") });
    let e = ctx.enabled();
    println!(
        "{} {}",
        muted("Shared models"),
        if e.models.is_empty() { "none".to_string() } else { e.models.keys().cloned().collect::<Vec<_>>().join(", ") }
    );
    for p in &e.problems {
        println!("{} {p}", amber("▲"));
    }
    let s = &ctx.settings;
    println!(
        "{} budget {} tokens · {} req/min · {} concurrent · length {} · tools {}",
        muted("Limits"),
        group(s.cap_budget_tokens),
        s.cap_requests_per_minute,
        s.cap_concurrency,
        jp_duration(s.cap_ttl_secs),
        if s.cap_allow_tools { "yes" } else { "no" }
    );
    let waiting = super::spool::waiting(&ctx.share.spool_dir());
    if waiting > 0 {
        println!("{} Instructions waiting for the agent: {waiting}", amber("▲"));
    }
    match ctx.pending().await {
        Ok(p) => println!("{} {}", muted("Pending approval:"), p.len()),
        Err(e) => println!("{} Can't reach the relay: {e}", amber("▲")),
    }
    Ok(())
}

fn print_serve_event(e: &ServeEvent) {
    match e {
        ServeEvent::Started { owner_id, relay, models } => {
            println!("{} Started the sharing agent ({owner_id} · {relay})", green("✓"));
            println!("  Shared models: {}", models.join(", "));
            println!("{}", faint("Ctrl+C to stop. Guest questions and answers are neither shown nor saved here"));
        }
        ServeEvent::Socket(SocketEvent::Connecting) => {}
        ServeEvent::Socket(SocketEvent::Connected) => println!("{} Connected to the relay", green("●")),
        ServeEvent::Socket(SocketEvent::Disconnected { reason, retry_in }) => {
            println!("{} Not connected: {reason} (retrying in {:.0}s)", amber("○"), retry_in.as_secs_f64())
        }
        ServeEvent::Socket(SocketEvent::RequestPending(r)) => {
            println!("{} New request: {} {}", amber("▲"), r.guest_name, faint(&format!("fingerprint {}", r.guest_fingerprint)));
            if !r.note.is_empty() {
                println!("    Note: {}", r.note);
            }
            println!("    Approve: ainum share owner approve {}   Decline: ainum share owner deny {}", r.request_id, r.request_id);
        }
        ServeEvent::Socket(SocketEvent::RequestUpdated { request_id, status }) => {
            if matches!(status, RequestStatus::Cancelled | RequestStatus::Expired) {
                println!("{} {request_id} was withdrawn", muted("·"));
            }
        }
        ServeEvent::Note(t) => println!("{} {t}", muted("·")),
        ServeEvent::Warning(t) => eprintln!("{} {t}", amber("▲")),
        ServeEvent::Stopped => println!("{} Stopped (state saved)", muted("·")),
    }
}

/// Resolves when the process is asked to stop (Ctrl+C, and SIGTERM on Unix).
pub async fn stop_signal() {
    #[cfg(unix)]
    {
        use tokio::signal::unix::{SignalKind, signal};
        if let Ok(mut term) = signal(SignalKind::terminate()) {
            tokio::select! {
                _ = term.recv() => {}
                _ = tokio::signal::ctrl_c() => {}
            }
            return;
        }
    }
    let _ = tokio::signal::ctrl_c().await;
}

async fn serve_cmd(paths: &Paths) -> Result<()> {
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    let stop = CancellationToken::new();
    let s2 = stop.clone();
    tokio::spawn(async move {
        stop_signal().await;
        s2.cancel();
    });
    let printer = tokio::spawn(async move {
        while let Some(e) = rx.recv().await {
            print_serve_event(&e);
        }
    });
    let result = serve::run(paths, tx, stop).await;
    let _ = printer.await;
    result
}

async fn join_cmd(paths: &Paths, invite: &str, note: &Option<String>, intended_use: &Option<String>, name: &Option<String>) -> Result<()> {
    let parsed = guest::parse_invite(invite)?;
    if arce_base::provider::sends_secrets_in_the_clear(&parsed.relay_url) {
        eprintln!("{} This relay address is not encrypted (tokens and requests could be read)", amber("▲"));
    }
    let opts = JoinOptions {
        note: note.clone().unwrap_or_default(),
        intended_use: intended_use.clone().unwrap_or_default(),
        guest_name: name.clone(),
    };
    let result = guest::join(paths, invite, &opts, |p| match p {
        JoinProgress::Sent { request_id, resumed } => {
            println!(
                "{} {} {}",
                green("✓"),
                if resumed { "Waiting for a reply to the request already sent" } else { "Request sent. Waiting for the owner's approval" },
                faint(&request_id)
            );
            println!(
                "{}",
                faint("(If you stop waiting with Ctrl+C, the request stays. Pick it up again with the same command or ainum share status)")
            );
        }
    })
    .await?;
    match result {
        Poll::Joined(j) => {
            println!("{} Joined the share from {}", green("✓"), j.owner_name);
            println!("    {}", describe_scope(&j.grant.scope));
            println!("    Expires {}", fmt_time(j.grant.expires_at));
            println!("  Provider {} (it has no key field; the token is only in the key store)", accent(&j.provider_id));
            if let Some(m) = j.models.first() {
                println!("{}", faint(&format!("Use: arce -m \"{}|{m}\"   (in the full-screen view: /model)", j.provider_id)));
            }
        }
        Poll::Ended(RequestStatus::Denied) => bail!("The owner declined"),
        Poll::Ended(RequestStatus::Cancelled) => bail!("The request was withdrawn"),
        Poll::Ended(_) => bail!("The request expired. Run ainum share join again"),
        Poll::TokenLost => bail!(
            "Approved, but the token could not be received (it is handed over only once; the relay may have restarted, or an earlier pickup failed). Run ainum share join again"
        ),
        Poll::Pending => bail!("No reply yet"),
    }
    Ok(())
}

async fn status_cmd(paths: &Paths) -> Result<()> {
    let list = guest::status(paths).await;
    if list.is_empty() {
        println!("{}", muted("You haven't joined any shares (ainum share join <invite>)"));
        return Ok(());
    }
    for s in list {
        let r = &s.record;
        let who = if r.owner_name.is_empty() { r.owner_id.clone() } else { r.owner_name.clone() };
        match (r.state, &s.grant) {
            (GuestState::Pending, _) => {
                println!("{} {} {}", accent(&pad(&who, 20)), amber("pending approval"), faint(&r.request_id));
            }
            (GuestState::Active, Ok(Some(g))) => {
                println!("{} {} {}", accent(&pad(&who, 20)), state_painted(g.state), faint(&format!("provider {}", r.provider_id)));
                println!("    {}", describe_scope(&g.scope));
                let remaining = group(g.usage.remaining_tokens);
                let window = g
                    .usage
                    .window_ends_at
                    .map_or("(budget for the whole grant)".to_string(), |t| format!("allowance ends {}", fmt_time(t)));
                println!("    {remaining} / {} tokens left · {window} · expires {}", group(g.scope.budget.tokens), fmt_time(g.expires_at));
            }
            (GuestState::Active, Ok(None)) => println!("{} {}", accent(&pad(&who, 20)), muted("couldn't read the status")),
            (GuestState::Active, Err(e)) => {
                println!("{} {} {}", accent(&pad(&who, 20)), red("unusable"), faint(&format!("provider {}", r.provider_id)));
                println!("    {e}");
            }
        }
    }
    Ok(())
}
