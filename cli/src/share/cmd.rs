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
    /// 自分のキーで、ほかの人にモデルを使ってもらう（キーは渡しません）
    Owner {
        #[command(subcommand)]
        action: OwnerCmd,
    },
    /// 招待を受けて、誰かのモデルを使わせてもらう
    Join {
        /// 招待のテキスト（ainum-collab://invite?...）
        invite: String,
        /// オーナーに見せる一言（誰で、何に使うか）
        #[arg(long)]
        note: Option<String>,
        /// 使い道（短く）
        #[arg(long = "use")]
        intended_use: Option<String>,
        /// オーナーに見せる自分の名前
        #[arg(long)]
        name: Option<String>,
    },
    /// 使わせてもらっている共有の様子（残りの予算・期限）
    Status,
    /// 共有から抜ける（プロバイダとトークンを消す）
    Leave {
        /// プロバイダ id かオーナー名（1 件だけなら省略可）
        who: Option<String>,
    },
}

/// The limits of an approval or an edit. What is left out stays as it is (the template, or the grant).
#[derive(Args, Default, Clone)]
pub struct FormArgs {
    /// 使わせるモデル（カンマ区切り。共有に出しているものだけ）
    #[arg(long, value_delimiter = ',')]
    pub models: Vec<String>,
    /// 予算（トークン）
    #[arg(long)]
    pub budget_tokens: Option<u64>,
    /// 予算の期間（1d・12h・none=許可の間ずっと）
    #[arg(long)]
    pub period: Option<String>,
    /// 1 分あたりの回数
    #[arg(long)]
    pub rpm: Option<u32>,
    /// 同時に動かす数
    #[arg(long)]
    pub concurrency: Option<u32>,
    /// 許可の長さ（24h・7d。編集のときは今から数える）
    #[arg(long)]
    pub ttl: Option<String>,
    /// 道具（tools）の利用を許す
    #[arg(long)]
    pub allow_tools: bool,
    /// すべてのリクエストに署名を求める（いまの AInum の標準の接続では署名できないので、署名できる相手だけに）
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
    /// リレーに登録する（鍵を作り、招待を出す。コードはこのとき 1 回だけ表示）
    Register {
        #[arg(long)]
        relay: Option<String>,
        /// ゲストに見せる名前
        #[arg(long)]
        name: Option<String>,
        /// リレーが登録コードを求めるとき
        #[arg(long)]
        registration_code: Option<String>,
    },
    /// 共有エージェントを動かす（リレーにつなぎ、ゲストのリクエストをあなたのキーで処理する）
    Serve,
    /// 状態（登録・エージェント・共有に出すモデル・上限）
    Status,
    /// 承認待ちのリクエスト
    Requests,
    /// 承認する（上限を超える値は断ります。丸めません）
    Approve {
        id: String,
        #[command(flatten)]
        form: FormArgs,
    },
    /// 断る
    Deny { id: String },
    /// 断って、この鍵からの申し込みを今後受けない
    Block { id: String },
    /// 許可の一覧（使用量つき）
    Grants,
    /// 一時停止（次のリクエストから）
    Pause { grant: String },
    /// 再開
    Resume { grant: String },
    /// 取り消す（次のリクエストから使えなくなります）
    Revoke { grant: String },
    /// 上限を変える
    Edit {
        grant: String,
        #[command(flatten)]
        form: FormArgs,
    },
    /// 使用の履歴（時刻・モデル・トークン数。中身は残りません）
    Usage {
        grant: String,
        #[arg(long, default_value_t = 20)]
        limit: u32,
    },
    /// 招待コードを作り直す（古いコードは使えなくなります）
    RotateCode,
    /// 共有に出しているモデルと、その状態
    Models,
    /// モデルを共有に出す（プロバイダ|モデル）
    Enable { entry: String },
    /// 共有から外す（プロバイダ|モデル か モデル名）
    Disable { entry: String },
    /// リレーから抜ける（許可はすべて取り消され、鍵を消します）
    Unregister,
}

pub async fn run(cmd: &ShareCmd, paths: &Paths) -> Result<()> {
    match cmd {
        ShareCmd::Owner { action } => owner_cmd(action, paths).await,
        ShareCmd::Join { invite, note, intended_use, name } => join_cmd(paths, invite, note, intended_use, name).await,
        ShareCmd::Status => status_cmd(paths).await,
        ShareCmd::Leave { who } => {
            let who = guest::leave(paths, who.as_deref()).await?;
            println!("{} {who} の共有から抜けました", green("✓"));
            println!("{}", faint("オーナー側の許可はオーナーが取り消すまで残ります。トークンとプロバイダはこの端末から消しました"));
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
        GrantState::Active => "有効",
        GrantState::Paused => "一時停止",
        GrantState::Expired => "期限切れ",
        GrantState::Revoked => "取り消し済み",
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
    println!("{} {}  {}", accent(&r.request_id), r.guest_name, faint(&format!("鍵の指紋 {}", r.guest_fingerprint)));
    if !r.note.is_empty() {
        println!("    一言: {}", r.note);
    }
    if !r.intended_use.is_empty() {
        println!("    使い道: {}", r.intended_use);
    }
    if let Some(s) = &r.requested {
        println!("    希望: {}", describe_scope(s));
    }
}

fn print_grant(g: &GrantView) {
    let remaining = match g.scope.budget.period_secs {
        Some(_) => format!("この期間の残り {} / {} トークン", group(g.usage.remaining_tokens), group(g.scope.budget.tokens)),
        None => format!("残り {} / {} トークン", group(g.usage.remaining_tokens), group(g.scope.budget.tokens)),
    };
    println!(
        "{} {} {} {}",
        accent(&g.grant_id),
        pad(&g.guest_name, 16),
        state_painted(g.state),
        faint(&format!("指紋 {}", g.guest_fingerprint))
    );
    println!("    {}", describe_scope(&g.scope));
    println!(
        "    {} · 合計 {} 回 {} トークン · 期限 {}",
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
            println!("{} オーナーとして登録しました: {}", green("✓"), accent(&r.identity.owner_id));
            println!("  リレー: {}   名前: {}", r.identity.relay_url, r.identity.name);
            println!(
                "  招待コード: {}   {}",
                accent(&r.pairing_code),
                faint("（表示はこの 1 回だけ。作り直すなら arce share owner rotate-code）")
            );
            println!("  招待テキスト（ゲストに送ってください）:");
            println!("  {}", r.invite);
            println!("{}", faint("鍵（シード）はキーの保管庫にだけ置きました。あなたの API キーはゲストにも、リレーにも渡りません"));
            if arce_base::provider::sends_secrets_in_the_clear(&r.identity.relay_url) {
                eprintln!(
                    "{} このリレーのアドレスは暗号化されません（トークンやリクエストが読まれるおそれがあります。https にしてください）",
                    amber("▲")
                );
            }
            let s = ShareSettings::load(paths);
            if s.models.is_empty() {
                println!("{}", faint("次に: arce share owner enable <プロバイダ|モデル>  →  arce share owner serve"));
            } else {
                println!("{}", faint("次に: arce share owner serve"));
            }
        }
        OwnerCmd::Serve => serve_cmd(paths).await?,
        OwnerCmd::Status => owner_status(paths).await?,
        OwnerCmd::Requests => {
            let ctx = OwnerCtx::load(paths)?;
            let list = ctx.pending().await?;
            if list.is_empty() {
                println!("{}", muted("承認待ちはありません"));
            }
            for r in &list {
                print_request(r);
            }
            if !list.is_empty() {
                println!("{}", faint("承認: arce share owner approve <id>   断る: deny <id>   断って今後も受けない: block <id>"));
            }
        }
        OwnerCmd::Approve { id, form } => {
            let ctx = OwnerCtx::load(paths)?;
            let view = ctx.approve(id, &form.to_form()?).await?;
            println!("{} 承認しました: {} → {}（指紋 {}）", green("✓"), accent(&view.grant_id), view.guest_name, view.guest_fingerprint);
            println!("    {}", describe_scope(&view.scope));
            println!("    期限 {}（{}）", fmt_time(view.expires_at), jp_duration(view.expires_at.saturating_sub(view.created_at)));
            agent_note(&ctx);
        }
        OwnerCmd::Deny { id } => {
            OwnerCtx::load(paths)?.deny(id, false).await?;
            println!("{} 断りました", green("✓"));
        }
        OwnerCmd::Block { id } => {
            OwnerCtx::load(paths)?.deny(id, true).await?;
            println!("{} 断って、この鍵からの申し込みを今後受けないことにしました", green("✓"));
        }
        OwnerCmd::Grants => {
            let ctx = OwnerCtx::load(paths)?;
            let list = ctx.grants().await?;
            if list.is_empty() {
                println!("{}", muted("許可はありません"));
            }
            for g in &list {
                print_grant(g);
            }
        }
        OwnerCmd::Pause { grant } => {
            let ctx = OwnerCtx::load(paths)?;
            let g = ctx.set_paused(grant, true).await?;
            println!("{} {} を一時停止しました（次のリクエストから）", green("✓"), g.grant_id);
            agent_note(&ctx);
        }
        OwnerCmd::Resume { grant } => {
            let ctx = OwnerCtx::load(paths)?;
            let g = ctx.set_paused(grant, false).await?;
            println!("{} {} を再開しました", green("✓"), g.grant_id);
            agent_note(&ctx);
        }
        OwnerCmd::Revoke { grant } => {
            let ctx = OwnerCtx::load(paths)?;
            let g = ctx.revoke(grant).await?;
            println!("{} {} を取り消しました（次のリクエストから使えません）", green("✓"), g.grant_id);
            agent_note(&ctx);
        }
        OwnerCmd::Edit { grant, form } => {
            let ctx = OwnerCtx::load(paths)?;
            let g = ctx.edit(grant, &form.to_form()?).await?;
            println!("{} {} を変えました", green("✓"), g.grant_id);
            println!("    {}", describe_scope(&g.scope));
            println!("    期限 {}", fmt_time(g.expires_at));
            agent_note(&ctx);
        }
        OwnerCmd::Usage { grant, limit } => {
            let ctx = OwnerCtx::load(paths)?;
            let list = ctx.usage(grant, *limit).await?;
            if list.is_empty() {
                println!("{}", muted("まだ使われていません"));
            }
            for e in list {
                println!(
                    "{} {} 入力 {} 出力 {} {}",
                    fmt_time(e.time),
                    pad(&e.model, 24),
                    group(e.prompt_tokens),
                    group(e.completion_tokens),
                    faint(&format!("HTTP {}", e.status))
                );
            }
            println!("{}", faint("中身（質問・答え）は記録していません"));
        }
        OwnerCmd::RotateCode => {
            let ctx = OwnerCtx::load(paths)?;
            let invite = ctx.rotate_code().await?;
            println!("{} 招待コードを作り直しました（古いコードは使えません。表示はこの 1 回だけ）", green("✓"));
            println!("  {invite}");
        }
        OwnerCmd::Models => {
            let s = ShareSettings::load(paths);
            let e = super::upstream::enabled_models(&s, &super::upstream::owner_providers(paths));
            if s.models.is_empty() {
                println!("{}", muted("共有に出しているモデルはありません（arce share owner enable <プロバイダ|モデル>）"));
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
            println!("{} {entry} を共有に出しました（動いているエージェントは再起動で反映）", green("✓"));
        }
        OwnerCmd::Disable { entry } => {
            let mut s = ShareSettings::load(paths);
            let before = s.models.len();
            s.models.retain(|m| m != entry && m.split_once('|').map(|(_, id)| id) != Some(entry.as_str()));
            if s.models.len() == before {
                bail!("{entry} は共有に出していません");
            }
            settings::set_share_value(paths, "share.models", serde_json::json!(s.models))?;
            println!(
                "{} {entry} を共有から外しました（すでにある許可は、次のリクエストで断られます。エージェントの再起動で確実に反映）",
                green("✓")
            );
        }
        OwnerCmd::Unregister => {
            owner::unregister(paths).await?;
            println!("{} リレーから抜けました（許可はすべて取り消し済み。鍵は消しました）", green("✓"));
        }
    }
    Ok(())
}

/// After a change that the running agent must pick up.
fn agent_note(ctx: &OwnerCtx) {
    if ctx.agent_running() {
        println!("{}", faint("動いているエージェントに伝えました"));
    } else {
        println!("{}", amber("▲ 共有エージェントは動いていません。次に arce share owner serve を動かしたときに反映されます"));
    }
}

async fn owner_status(paths: &Paths) -> Result<()> {
    let ctx = OwnerCtx::load(paths)?;
    println!("{} {}  {}", muted("オーナー"), accent(&ctx.identity.owner_id), faint(&ctx.identity.name));
    println!("{} {}", muted("リレー  "), ctx.identity.relay_url);
    println!(
        "{} {}",
        muted("エージェント"),
        if ctx.agent_running() { green("動いています") } else { amber("止まっています（arce share owner serve）") }
    );
    let e = ctx.enabled();
    println!(
        "{} {}",
        muted("共有に出すモデル"),
        if e.models.is_empty() { "なし".to_string() } else { e.models.keys().cloned().collect::<Vec<_>>().join("・") }
    );
    for p in &e.problems {
        println!("{} {p}", amber("▲"));
    }
    let s = &ctx.settings;
    println!(
        "{} 予算 {} トークン · {} 回/分 · 同時 {} · 長さ {} · tools {}",
        muted("上限"),
        group(s.cap_budget_tokens),
        s.cap_requests_per_minute,
        s.cap_concurrency,
        jp_duration(s.cap_ttl_secs),
        if s.cap_allow_tools { "可" } else { "不可" }
    );
    let waiting = super::spool::waiting(&ctx.share.spool_dir());
    if waiting > 0 {
        println!("{} エージェントへの指示が {waiting} 件、待っています", amber("▲"));
    }
    match ctx.pending().await {
        Ok(p) => println!("{} {} 件", muted("承認待ち"), p.len()),
        Err(e) => println!("{} リレーに問い合わせられません: {e}", amber("▲")),
    }
    Ok(())
}

fn print_serve_event(e: &ServeEvent) {
    match e {
        ServeEvent::Started { owner_id, relay, models } => {
            println!("{} 共有エージェントを始めました（{owner_id} · {relay}）", green("✓"));
            println!("  共有に出しているモデル: {}", models.join("・"));
            println!("{}", faint("止めるには Ctrl+C。ゲストの質問と答えはここに表示も保存もしません"));
        }
        ServeEvent::Socket(SocketEvent::Connecting) => {}
        ServeEvent::Socket(SocketEvent::Connected) => println!("{} リレーにつながりました", green("●")),
        ServeEvent::Socket(SocketEvent::Disconnected { reason, retry_in }) => {
            println!("{} つながっていません: {reason}（{:.0} 秒後にやり直します）", amber("○"), retry_in.as_secs_f64())
        }
        ServeEvent::Socket(SocketEvent::RequestPending(r)) => {
            println!("{} 新しいリクエスト: {} {}", amber("▲"), r.guest_name, faint(&format!("指紋 {}", r.guest_fingerprint)));
            if !r.note.is_empty() {
                println!("    一言: {}", r.note);
            }
            println!("    承認: arce share owner approve {}   断る: arce share owner deny {}", r.request_id, r.request_id);
        }
        ServeEvent::Socket(SocketEvent::RequestUpdated { request_id, status }) => {
            if matches!(status, RequestStatus::Cancelled | RequestStatus::Expired) {
                println!("{} {request_id} は取り下げられました", muted("·"));
            }
        }
        ServeEvent::Note(t) => println!("{} {t}", muted("·")),
        ServeEvent::Warning(t) => eprintln!("{} {t}", amber("▲")),
        ServeEvent::Stopped => println!("{} 止めました（状態を保存しました）", muted("·")),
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
        eprintln!("{} このリレーのアドレスは暗号化されません（トークンやリクエストが読まれるおそれがあります）", amber("▲"));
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
                if resumed {
                    "送ってあったリクエストの返事を待ちます"
                } else {
                    "リクエストを送りました。オーナーの承認を待っています"
                },
                faint(&request_id)
            );
            println!("{}", faint("（Ctrl+C で待つのをやめても、リクエストは残ります。同じコマンドか arce share status で続きができます）"));
        }
    })
    .await?;
    match result {
        Poll::Joined(j) => {
            println!("{} {} さんの共有に参加しました", green("✓"), j.owner_name);
            println!("    {}", describe_scope(&j.grant.scope));
            println!("    期限 {}", fmt_time(j.grant.expires_at));
            println!("  プロバイダ {}（キーの欄はありません。トークンは保管庫にだけあります）", accent(&j.provider_id));
            if let Some(m) = j.models.first() {
                println!("{}", faint(&format!("使う: arce -m \"{}|{m}\"   （全画面では /model）", j.provider_id)));
            }
        }
        Poll::Ended(RequestStatus::Denied) => bail!("オーナーが断りました"),
        Poll::Ended(RequestStatus::Cancelled) => bail!("リクエストは取り下げられました"),
        Poll::Ended(_) => bail!("リクエストの期限が切れました。もう一度 arce share join してください"),
        Poll::TokenLost => bail!(
            "承認されましたが、トークンを受け取れませんでした（トークンは 1 回しか渡されません。リレーが再起動したか、前に受け取りに失敗した可能性があります）。もう一度 arce share join してください"
        ),
        Poll::Pending => bail!("まだ返事がありません"),
    }
    Ok(())
}

async fn status_cmd(paths: &Paths) -> Result<()> {
    let list = guest::status(paths).await;
    if list.is_empty() {
        println!("{}", muted("参加している共有はありません（arce share join <招待>）"));
        return Ok(());
    }
    for s in list {
        let r = &s.record;
        let who = if r.owner_name.is_empty() { r.owner_id.clone() } else { r.owner_name.clone() };
        match (r.state, &s.grant) {
            (GuestState::Pending, _) => {
                println!("{} {} {}", accent(&pad(&who, 20)), amber("承認待ち"), faint(&r.request_id));
            }
            (GuestState::Active, Ok(Some(g))) => {
                println!("{} {} {}", accent(&pad(&who, 20)), state_painted(g.state), faint(&format!("プロバイダ {}", r.provider_id)));
                println!("    {}", describe_scope(&g.scope));
                let remaining = group(g.usage.remaining_tokens);
                let window =
                    g.usage.window_ends_at.map_or("（全期間の予算）".to_string(), |t| format!("枠の終わり {}", fmt_time(t)));
                println!("    残り {remaining} / {} トークン · {window} · 期限 {}", group(g.scope.budget.tokens), fmt_time(g.expires_at));
            }
            (GuestState::Active, Ok(None)) => println!("{} {}", accent(&pad(&who, 20)), muted("様子を読めませんでした")),
            (GuestState::Active, Err(e)) => {
                println!("{} {} {}", accent(&pad(&who, 20)), red("使えません"), faint(&format!("プロバイダ {}", r.provider_id)));
                println!("    {e}");
            }
        }
    }
    Ok(())
}
