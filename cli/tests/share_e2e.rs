//! Sharing, end to end, with real programs and no outside network.
//!
//! * the real relay (`relay::start`, in this process, on an ephemeral port),
//! * a fake OpenAI-compatible provider that checks which key it was called with,
//! * the owner side as the real `arce` binary (`share owner register / serve / approve / revoke ...`),
//! * the guest side as the real `arce` binary (`share join`, then an ordinary `arce -p` chat through the
//!   provider `join` added: the normal provider path, with no key field).
//!
//! The fake API key must never appear in anything the relay, the guest or the CLI printed or wrote.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use arce_base::collab::clock::SystemClock;
use base64::Engine;
use relay::RelayConfig;
use serde_json::{Value, json};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;

/// The owner's fake API key. It exists only in the owner's secret store and in the fake provider.
const FAKE_KEY: &str = "sk-FAKE-owner-key-0123456789abcdef-NOT-REAL";

// ---- a fake provider ----------------------------------------------------------------------------

#[derive(Clone, Debug)]
struct Call {
    authorization: String,
    body: Value,
}

struct Upstream {
    url: String,
    calls: Arc<Mutex<Vec<Call>>>,
    /// While set, the provider answers slowly: head and first chunk, then silence until the client hangs up.
    slow: Arc<std::sync::atomic::AtomicBool>,
    /// How many slow answers ended because the owner's agent closed the provider connection.
    hung_up_on: Arc<std::sync::atomic::AtomicUsize>,
}

async fn upstream() -> Upstream {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}/v1", listener.local_addr().unwrap());
    let calls = Arc::new(Mutex::new(vec![]));
    let seen = calls.clone();
    let slow = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let hung_up_on = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let (slow_flag, hung) = (slow.clone(), hung_up_on.clone());
    tokio::spawn(async move {
        loop {
            let Ok((mut sock, _)) = listener.accept().await else { break };
            let seen = seen.clone();
            let (slow_flag, hung) = (slow_flag.clone(), hung.clone());
            tokio::spawn(async move {
                let mut buf = vec![];
                let mut tmp = [0u8; 8192];
                let body_start = loop {
                    let k = sock.read(&mut tmp).await.unwrap_or(0);
                    if k == 0 {
                        return;
                    }
                    buf.extend_from_slice(&tmp[..k]);
                    if let Some(p) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                        break p + 4;
                    }
                };
                let head = String::from_utf8_lossy(&buf[..body_start]).to_string();
                let lower = head.to_lowercase();
                let len: usize =
                    lower.lines().find_map(|l| l.strip_prefix("content-length:")).map(|v| v.trim().parse().unwrap()).unwrap_or(0);
                while buf.len() < body_start + len {
                    let k = sock.read(&mut tmp).await.unwrap_or(0);
                    if k == 0 {
                        break;
                    }
                    buf.extend_from_slice(&tmp[..k]);
                }
                let authorization = head.lines().find(|l| l.to_lowercase().starts_with("authorization:")).unwrap_or("").to_string();
                let body: Value = serde_json::from_slice(&buf[body_start..(body_start + len).min(buf.len())]).unwrap_or(Value::Null);
                seen.lock().unwrap().push(Call { authorization, body });
                let chunks = [
                    json!({"choices":[{"delta":{"content":"こんにちは、"}}]}),
                    json!({"choices":[{"delta":{"content":"共有のモデルです。"}}]}),
                    json!({"choices":[{"delta":{},"finish_reason":"stop"}],"usage":{"prompt_tokens":11,"completion_tokens":5}}),
                ];
                let mut out = "HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\nconnection: close\r\n\r\n".to_string();
                if slow_flag.load(std::sync::atomic::Ordering::SeqCst) {
                    out.push_str(&format!("data: {}\n\n", chunks[0]));
                    let _ = sock.write_all(out.as_bytes()).await;
                    let _ = sock.flush().await;
                    // nothing more is sent; wait for the owner's agent to hang up
                    let mut tmp = [0u8; 64];
                    if let Ok(Ok(0) | Err(_)) = tokio::time::timeout(Duration::from_secs(40), sock.read(&mut tmp)).await {
                        hung.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                    }
                    return;
                }
                for c in &chunks {
                    out.push_str(&format!("data: {c}\n\n"));
                }
                out.push_str("data: [DONE]\n\n");
                let _ = sock.write_all(out.as_bytes()).await;
                let _ = sock.shutdown().await;
            });
        }
    });
    Upstream { url, calls, slow, hung_up_on }
}

// ---- the programs -------------------------------------------------------------------------------

struct Out {
    code: i32,
    stdout: String,
    stderr: String,
}

/// One person's `arce` (its own ARCE_HOME). Everything it prints is kept for the leak scan.
struct Person {
    home: PathBuf,
    work: PathBuf,
    printed: Arc<Mutex<Vec<String>>>,
}

impl Person {
    fn new(root: &Path, name: &str, printed: Arc<Mutex<Vec<String>>>) -> Person {
        let home = root.join(name).join("home");
        let work = root.join(name).join("work");
        std::fs::create_dir_all(home.join("config")).unwrap();
        std::fs::create_dir_all(&work).unwrap();
        Person { home, work, printed }
    }

    fn command(&self, args: &[&str]) -> tokio::process::Command {
        let mut c = tokio::process::Command::new(env!("CARGO_BIN_EXE_arce"));
        c.args(args).current_dir(&self.work).env("ARCE_HOME", &self.home).env("NO_COLOR", "1").kill_on_drop(true);
        c
    }

    async fn run_with(&self, args: &[&str], stdin: Option<&str>) -> Out {
        let mut c = self.command(args);
        c.stdin(if stdin.is_some() { std::process::Stdio::piped() } else { std::process::Stdio::null() });
        c.stdout(std::process::Stdio::piped()).stderr(std::process::Stdio::piped());
        let mut child = c.spawn().unwrap();
        if let Some(text) = stdin {
            let mut si = child.stdin.take().unwrap();
            si.write_all(text.as_bytes()).await.unwrap();
            drop(si);
        }
        let out = tokio::time::timeout(Duration::from_secs(60), child.wait_with_output()).await.expect("arce timed out").unwrap();
        let o = Out {
            code: out.status.code().unwrap_or(-1),
            stdout: String::from_utf8_lossy(&out.stdout).into_owned(),
            stderr: String::from_utf8_lossy(&out.stderr).into_owned(),
        };
        self.printed.lock().unwrap().push(format!("{}\n{}", o.stdout, o.stderr));
        o
    }

    async fn run(&self, args: &[&str]) -> Out {
        self.run_with(args, None).await
    }

    /// A long-running command whose output goes to files (read with [`Spawned::output`]).
    fn spawn(&self, args: &[&str], tag: &str) -> Spawned {
        let log = self.home.join(format!("{tag}.out"));
        let file = std::fs::File::create(&log).unwrap();
        let mut c = self.command(args);
        c.stdin(std::process::Stdio::null()).stdout(file.try_clone().unwrap()).stderr(file);
        Spawned { child: c.spawn().unwrap(), log, printed: self.printed.clone() }
    }

    fn settings(&self, text: &str) {
        std::fs::write(self.home.join("config/settings.toml"), text).unwrap();
    }

    fn secrets_file(&self) -> PathBuf {
        self.home.join("data/secrets.json")
    }
}

struct Spawned {
    child: tokio::process::Child,
    log: PathBuf,
    printed: Arc<Mutex<Vec<String>>>,
}

impl Spawned {
    fn output(&self) -> String {
        std::fs::read_to_string(&self.log).unwrap_or_default()
    }

    async fn wait_for(&self, needle: &str, times: usize) {
        for _ in 0..600 {
            if self.output().matches(needle).count() >= times {
                return;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        panic!("timed out waiting for {needle:?} x{times} in:\n{}", self.output());
    }

    /// SIGTERM, then wait: a clean stop saves the state and removes the lock.
    async fn stop(&mut self) -> i32 {
        #[cfg(unix)]
        {
            let pid = self.child.id().unwrap();
            let _ = std::process::Command::new("kill").args(["-TERM", &pid.to_string()]).status();
        }
        #[cfg(not(unix))]
        let _ = self.child.start_kill();
        let st = tokio::time::timeout(Duration::from_secs(20), self.child.wait()).await.expect("did not stop").unwrap();
        self.printed.lock().unwrap().push(self.output());
        st.code().unwrap_or(-1)
    }
}

// ---- the world ----------------------------------------------------------------------------------

struct World {
    _dir: tempfile::TempDir,
    root: PathBuf,
    relay_logs: Arc<Mutex<Vec<String>>>,
    relay_state: PathBuf,
    relay: Option<relay::RunningRelay>,
    relay_url: String,
    upstream: Upstream,
    owner: Person,
    guest: Person,
    printed: Arc<Mutex<Vec<String>>>,
}

fn relay_config(listen: &str, state: &Path, logs: &Arc<Mutex<Vec<String>>>) -> RelayConfig {
    let sink = logs.clone();
    let mut cfg = RelayConfig {
        listen: listen.parse().unwrap(),
        state_file: Some(state.to_path_buf()),
        snapshot_interval_secs: 1,
        log_sink: Some(Arc::new(move |l: &str| sink.lock().unwrap().push(l.to_string()))),
        verbose: true,
        ..RelayConfig::default()
    };
    cfg.limits.min_ttl_secs = 1;
    cfg
}

const FAST: &str = "reconnect_initial_ms = 100\nreconnect_max_ms = 400\nreconnect_jitter_percent = 0\nspool_poll_ms = 50\nguest_poll_secs = 1\nheartbeat_secs = 1\nstate_save_secs = 1\nconnect_timeout_secs = 5\n";

async fn world() -> World {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().to_path_buf();
    let relay_logs = Arc::new(Mutex::new(vec![]));
    let relay_state = root.join("relay-state.json");
    let relay = relay::start(relay_config("127.0.0.1:0", &relay_state, &relay_logs), Arc::new(SystemClock)).await.unwrap();
    let relay_url = format!("http://{}", relay.addr);
    let up = upstream().await;
    let printed = Arc::new(Mutex::new(vec![]));
    let owner = Person::new(&root, "owner", printed.clone());
    let guest = Person::new(&root, "guest", printed.clone());
    owner.settings(&format!(
        "[[providers]]\nid = \"prov\"\nbase_url = \"{}\"\n[[providers.models]]\nid = \"m1\"\n[[providers.models]]\nid = \"m2\"\n\n[share]\nrelay_url = \"{relay_url}\"\nmodels = [\"prov|m1\"]\ncap_budget_tokens = 100000\ncap_requests_per_minute = 30\ncap_concurrency = 2\ncap_ttl_secs = 7200\n{FAST}",
        up.url
    ));
    guest.settings(&format!("[share]\n{FAST}"));
    // the key goes in through the command, from stdin, and nowhere else
    let o = owner.run_with(&["secrets", "set", "prov"], Some(&format!("{FAKE_KEY}\n"))).await;
    assert_eq!(o.code, 0, "{}{}", o.stdout, o.stderr);
    World { _dir: dir, root, relay_logs, relay_state, relay: Some(relay), relay_url, upstream: up, owner, guest, printed }
}

fn find_invite(stdout: &str) -> String {
    stdout.split_whitespace().find(|w| w.starts_with("ainum-collab://")).expect("an invite in the output").to_string()
}

fn first_word_starting(text: &str, prefix: &str) -> String {
    text.split_whitespace().find(|w| w.starts_with(prefix)).unwrap_or_else(|| panic!("no {prefix} in {text}")).to_string()
}

/// Every text file under [dir] (except the ones named in [skip]).
fn all_files(dir: &Path, skip: &[PathBuf], out: &mut Vec<(PathBuf, String)>) {
    for e in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let p = e.path();
        if skip.contains(&p) {
            continue;
        }
        if p.is_dir() {
            all_files(&p, skip, out);
        } else if let Ok(bytes) = std::fs::read(&p) {
            out.push((p, String::from_utf8_lossy(&bytes).into_owned()));
        }
    }
}

fn key_forms() -> Vec<String> {
    let b64 = base64::engine::general_purpose::STANDARD.encode(FAKE_KEY);
    let b64url = base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(FAKE_KEY);
    let hex: String = FAKE_KEY.bytes().map(|b| format!("{b:02x}")).collect();
    vec![FAKE_KEY.to_string(), "0123456789abcdef-NOT-REAL".to_string(), b64, b64url, hex]
}

impl World {
    /// register + enable (settings already list the model) + serve; returns the invite and the serve process.
    async fn owner_online(&self) -> (String, Spawned) {
        let r = self.owner.run(&["share", "owner", "register", "--relay", &self.relay_url, "--name", "おーなー"]).await;
        assert_eq!(r.code, 0, "{}{}", r.stdout, r.stderr);
        let invite = find_invite(&r.stdout);
        let serve = self.owner.spawn(&["share", "owner", "serve"], "serve");
        serve.wait_for("Connected to the relay", 1).await;
        (invite, serve)
    }

    async fn pending_id(&self) -> String {
        for _ in 0..100 {
            let r = self.owner.run(&["share", "owner", "requests"]).await;
            if r.stdout.contains("req_") {
                return first_word_starting(&r.stdout, "req_");
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        panic!("no pending request");
    }

    async fn chat(&self, model: &str, prompt: &str) -> Out {
        self.guest.run(&["-p", prompt, "-m", model, "--output-format", "json", "--no-session"]).await
    }

    fn upstream_calls(&self) -> usize {
        self.upstream.calls.lock().unwrap().len()
    }

    fn scan_for_the_key(&self) {
        let forms = key_forms();
        let mut hits = vec![];
        let mut check = |what: String, text: &str| {
            for f in &forms {
                if text.contains(f.as_str()) {
                    hits.push(format!("{what} contains the key ({} chars of it)", f.len()));
                }
            }
        };
        for (i, p) in self.printed.lock().unwrap().iter().enumerate() {
            check(format!("printed output #{i}"), p);
        }
        check("relay log".into(), &self.relay_logs.lock().unwrap().join("\n"));
        if let Ok(snapshot) = std::fs::read_to_string(&self.relay_state) {
            check("relay snapshot".into(), &snapshot);
        }
        // the guest's whole home, and the owner's home except the secret store that holds the key by design
        let mut files = vec![];
        all_files(&self.guest.home, &[], &mut files);
        all_files(&self.owner.home, &[self.owner.secrets_file()], &mut files);
        for (p, text) in files {
            check(p.display().to_string(), &text);
        }
        assert!(hits.is_empty(), "the API key leaked: {hits:#?}");
    }
}

// ---- the tests ----------------------------------------------------------------------------------

#[tokio::test(flavor = "multi_thread")]
async fn request_approve_stream_pause_revoke_and_the_key_never_leaves_the_owner() {
    let w = world().await;
    let (invite, mut serve) = w.owner_online().await;
    assert!(serve.output().contains("prov") || serve.output().contains("m1"));

    // the guest asks (and waits)
    let mut join = w.guest.spawn(&["share", "join", &invite, "--note", "テスト用の申し込みです", "--name", "ゲスト花子"], "join");
    let req = w.pending_id().await;

    let listed = w.owner.run(&["share", "owner", "requests"]).await;
    assert!(listed.stdout.contains("ゲスト花子"), "{}", listed.stdout);
    assert!(listed.stdout.contains("テスト用の申し込みです"), "the note is shown");
    let fingerprint = listed.stdout.split("fingerprint ").nth(1).unwrap().split_whitespace().next().unwrap().to_string();
    assert_eq!(fingerprint.split('-').count(), 4, "{fingerprint}");

    // attacker-style approvals: each is rejected (not clamped) and the request stays open
    for (args, why) in [
        (vec!["--budget-tokens", "100001"], "budget above the owner's ceiling"),
        (vec!["--budget-tokens", "99999999999"], "budget far above"),
        (vec!["--rpm", "31"], "rpm above"),
        (vec!["--concurrency", "3"], "concurrency above"),
        (vec!["--ttl", "3h"], "ttl above"),
        (vec!["--models", "m2"], "a model that is not enabled for sharing"),
        (vec!["--models", "m1,m2"], "one model that is not enabled among others"),
        (vec!["--models", "gpt-secret"], "a model that does not exist"),
        (vec!["--allow-tools"], "tools the owner does not permit"),
        (vec!["--budget-tokens", "0"], "no budget"),
    ] {
        let mut a = vec!["share", "owner", "approve", req.as_str()];
        a.extend(args.iter().copied());
        let r = w.owner.run(&a).await;
        assert_ne!(r.code, 0, "{why}: {}{}", r.stdout, r.stderr);
        assert!(r.stderr.contains("✕"), "{why}: {}", r.stderr);
    }
    let after = w.owner.run(&["share", "owner", "requests"]).await;
    assert!(after.stdout.contains(&req), "a rejected approval leaves the request pending");
    assert!(w.owner.run(&["share", "owner", "grants"]).await.stdout.contains("No grants"), "nothing was granted");

    // a proper approval
    let ok = w
        .owner
        .run(&[
            "share",
            "owner",
            "approve",
            &req,
            "--models",
            "m1",
            "--budget-tokens",
            "50000",
            "--period",
            "1d",
            "--rpm",
            "5",
            "--ttl",
            "1h",
        ])
        .await;
    assert_eq!(ok.code, 0, "{}{}", ok.stdout, ok.stderr);
    assert!(ok.stdout.contains("Told the running agent"), "{}", ok.stdout);
    let grant_id = first_word_starting(&ok.stdout, "grt_");

    // the guest's join finishes by itself and added the read-only provider
    let st = tokio::time::timeout(Duration::from_secs(30), join.child.wait()).await.expect("join did not finish").unwrap();
    let join_out = join.output();
    w.printed.lock().unwrap().push(join_out.clone());
    assert!(st.success(), "{join_out}");
    assert!(join_out.contains("shared-"), "{join_out}");
    let providers = w.guest.run(&["providers", "list"]).await;
    assert!(providers.stdout.contains("Shared: おーなー") && providers.stdout.contains("key set"), "{}", providers.stdout);
    let rm = w.guest.run(&["providers", "remove", "shared-owner"]).await;
    assert_ne!(rm.code, 0);
    assert!(rm.stderr.contains("share leave"), "a shared provider is left with `share leave`: {}", rm.stderr);
    let cfg = std::fs::read_to_string(w.guest.home.join("config/settings.toml")).unwrap();
    assert!(cfg.contains(&format!("base_url = \"{}/v1\"", w.relay_url)), "{cfg}");
    let provider_id = "shared-おーなー";
    let _ = provider_id; // the slug of a Japanese name is empty, so the id is shared-owner
    let model = "shared-owner|m1";

    // a streamed chat through the normal provider path
    let r = w.chat(model, "SECRET-PROMPT こんにちは").await;
    assert_eq!(r.code, 0, "{}{}", r.stdout, r.stderr);
    let v: Value = serde_json::from_str(r.stdout.lines().last().unwrap()).unwrap();
    assert_eq!(v["status"], "done", "{v}");
    assert_eq!(v["result"], "こんにちは、共有のモデルです。");
    {
        let calls = w.upstream.calls.lock().unwrap();
        assert_eq!(calls.len(), 1);
        assert_eq!(
            calls[0].authorization.to_lowercase(),
            format!("authorization: bearer {}", FAKE_KEY.to_lowercase()),
            "the provider got the owner's key"
        );
        assert!(calls[0].body.to_string().contains("SECRET-PROMPT"));
        assert_eq!(calls[0].body["model"], "m1");
    }

    // usage is counted on both sides
    let guest_status = w.guest.run(&["share", "status"]).await;
    assert!(guest_status.stdout.contains("active") && guest_status.stdout.contains("tokens left"), "{}", guest_status.stdout);
    assert!(!guest_status.stdout.contains("50,000 / 50,000 tokens left"), "the budget went down: {}", guest_status.stdout);
    let usage = w.owner.run(&["share", "owner", "usage", &grant_id]).await;
    assert!(usage.stdout.contains("m1") && usage.stdout.contains("HTTP 200"), "{}", usage.stdout);
    assert!(!usage.stdout.contains("SECRET-PROMPT"), "no content in the usage log");

    // a model that was not approved is refused before it reaches the owner's key
    let before = w.upstream_calls();
    let bad = w.chat("shared-owner|m2", "unapproved model").await;
    assert_ne!(bad.code, 0, "{}{}", bad.stdout, bad.stderr);
    assert_eq!(w.upstream_calls(), before, "the provider was not called for an unapproved model");

    // pause, then resume
    let p = w.owner.run(&["share", "owner", "pause", &grant_id]).await;
    assert_eq!(p.code, 0, "{}{}", p.stdout, p.stderr);
    let paused = w.chat(model, "while paused").await;
    assert_ne!(paused.code, 0);
    assert_eq!(w.upstream_calls(), before);
    let rs = w.owner.run(&["share", "owner", "resume", &grant_id]).await;
    assert_eq!(rs.code, 0, "{}{}", rs.stdout, rs.stderr);
    assert_eq!(w.chat(model, "after resume").await.code, 0);

    // revoke: the next request is a 401 and never reaches the provider
    let token = {
        let secrets: Value = serde_json::from_str(&std::fs::read_to_string(w.guest.secrets_file()).unwrap()).unwrap();
        secrets["shared-owner"]["value"].as_str().unwrap().to_string()
    };
    assert!(token.starts_with("agt_"));
    let rv = w.owner.run(&["share", "owner", "revoke", &grant_id]).await;
    assert_eq!(rv.code, 0, "{}{}", rv.stdout, rv.stderr);
    let calls_before_revoked = w.upstream_calls();
    let revoked = w.chat(model, "after revoke").await;
    assert_ne!(revoked.code, 0, "{}{}", revoked.stdout, revoked.stderr);
    assert_eq!(w.upstream_calls(), calls_before_revoked);
    let raw = reqwest::Client::new()
        .post(format!("{}/v1/chat/completions", w.relay_url))
        .bearer_auth(&token)
        .json(&json!({"model":"m1","messages":[{"role":"user","content":"x"}]}))
        .send()
        .await
        .unwrap();
    assert_eq!(raw.status().as_u16(), 401, "the revoked token is a 401 on the wire");
    let g = w.guest.run(&["share", "status"]).await;
    assert!(g.stdout.contains("unusable") || g.stdout.contains("revoked"), "{}", g.stdout);

    // the agent stops cleanly: state saved, lock removed
    let code = serve.stop().await;
    // Windows has no SIGTERM: the test can only kill the process there, so a clean exit (code 0, lock
    // removed) is checked on Unix only. The state written while the grant changed is checked everywhere.
    #[cfg(unix)]
    assert_eq!(code, 0, "{}", serve.output());
    #[cfg(not(unix))]
    let _ = code;
    let share_dir = w.owner.home.join("data/share");
    assert!(share_dir.join("owner-state.json").exists());
    #[cfg(unix)]
    assert!(!share_dir.join("owner.lock").exists());
    let state = std::fs::read_to_string(share_dir.join("owner-state.json")).unwrap();
    assert!(state.contains(&grant_id) && state.contains("revoked_at"), "the revocation and the counters are persisted");
    assert!(!state.contains(&token) && !state.contains("sk-"), "no token and no key in the agent state");

    // with the agent stopped, a new request to the owner is "offline" for guests that still hold a grant: none do now.
    // The key never left the owner:
    w.scan_for_the_key();
    // the owner's secret store does hold it (that is where it belongs), and only there
    assert!(std::fs::read_to_string(w.owner.secrets_file()).unwrap().contains(FAKE_KEY));
    // (the scan is not blind: without the exception it finds the key in that one file)
    let mut everything = vec![];
    all_files(&w.owner.home, &[], &mut everything);
    assert!(everything.iter().any(|(_, t)| t.contains(FAKE_KEY)));
    let _ = (&w.root, &w.relay);
}

/// D21: pause and revoke stop an answer that is already running: the guest's chat ends with the reason, the
/// owner's agent closes its call to the provider at once, and a resume does not bring the old request back.
#[tokio::test(flavor = "multi_thread")]
async fn pause_and_revoke_stop_an_answer_that_is_already_streaming() {
    use std::sync::atomic::Ordering::SeqCst;
    let w = world().await;
    let (invite, mut serve) = w.owner_online().await;
    let mut join = w.guest.spawn(&["share", "join", &invite, "--note", "途中で止める"], "join");
    let req = w.pending_id().await;
    let ok = w.owner.run(&["share", "owner", "approve", &req, "--models", "m1", "--budget-tokens", "40000", "--ttl", "1h"]).await;
    assert_eq!(ok.code, 0, "{}{}", ok.stdout, ok.stderr);
    let grant_id = first_word_starting(&ok.stdout, "grt_");
    tokio::time::timeout(Duration::from_secs(30), join.child.wait()).await.unwrap().unwrap();
    let model = "shared-owner|m1";

    let guest_args = ["-p", "長い答えをください", "-m", model, "--output-format", "json", "--no-session"];
    for (action, tag) in [("pause", "chat-pause"), ("revoke", "chat-revoke")] {
        w.upstream.slow.store(true, SeqCst);
        let calls_before = w.upstream_calls();
        let mut chat = w.guest.spawn(&guest_args, tag);
        for _ in 0..200 {
            if w.upstream_calls() > calls_before {
                break;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        assert_eq!(w.upstream_calls(), calls_before + 1, "the slow request reached the provider");
        tokio::time::sleep(Duration::from_millis(400)).await;
        assert!(chat.child.try_wait().unwrap().is_none(), "the answer is still running");

        let started = std::time::Instant::now();
        let r = w.owner.run(&["share", "owner", action, &grant_id]).await;
        assert_eq!(r.code, 0, "{}{}", r.stdout, r.stderr);
        let st = tokio::time::timeout(Duration::from_secs(15), chat.child.wait())
            .await
            .expect("the guest's chat hangs after the owner acted")
            .unwrap();
        let said = chat.output();
        w.printed.lock().unwrap().push(said.clone());
        assert!(!st.success(), "a cut answer is an error for the guest: {said}");
        assert!(said.contains("revoked") || said.contains("paused"), "the reason reaches the guest: {said}");
        assert!(started.elapsed() < Duration::from_secs(10));
        // the owner's agent closed its connection to the provider
        let want = if action == "pause" { 1 } else { 2 };
        for _ in 0..100 {
            if w.upstream.hung_up_on.load(SeqCst) >= want {
                break;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        assert_eq!(w.upstream.hung_up_on.load(SeqCst), want, "the provider call was closed ({action})");

        if action == "pause" {
            // resume: the old request stays dead and a new one is served
            let rs = w.owner.run(&["share", "owner", "resume", &grant_id]).await;
            assert_eq!(rs.code, 0, "{}{}", rs.stdout, rs.stderr);
            w.upstream.slow.store(false, SeqCst);
            tokio::time::sleep(Duration::from_millis(300)).await;
            assert_eq!(w.upstream.hung_up_on.load(SeqCst), 1);
            let again = w.chat(model, "after the resume").await;
            assert_eq!(again.code, 0, "{}{}", again.stdout, again.stderr);
        }
    }

    // what was served before the cut was counted
    let usage = w.owner.run(&["share", "owner", "usage", &grant_id]).await;
    assert!(usage.stdout.matches("m1").count() >= 3, "{}", usage.stdout);
    serve.stop().await;
    w.scan_for_the_key();
}

#[tokio::test(flavor = "multi_thread")]
async fn the_agent_reconnects_after_the_relay_restarts_and_an_offline_owner_is_a_503() {
    let mut w = world().await;
    let (invite, mut serve) = w.owner_online().await;
    let mut join = w.guest.spawn(&["share", "join", &invite, "--note", "再接続"], "join");
    let req = w.pending_id().await;
    let ok = w.owner.run(&["share", "owner", "approve", &req, "--models", "m1", "--budget-tokens", "40000", "--ttl", "1h"]).await;
    assert_eq!(ok.code, 0, "{}{}", ok.stdout, ok.stderr);
    tokio::time::timeout(Duration::from_secs(30), join.child.wait()).await.unwrap().unwrap();
    assert_eq!(w.chat("shared-owner|m1", "one").await.code, 0);

    // the relay goes away and comes back on the same port with its snapshot
    let addr = w.relay.as_ref().unwrap().addr;
    w.relay.take().unwrap().shutdown(Duration::from_secs(5)).await.unwrap();
    let offline = w.chat("shared-owner|m1", "relay is down").await;
    assert_ne!(offline.code, 0, "the relay is down");
    let mut again = None;
    for _ in 0..50 {
        match relay::start(relay_config(&addr.to_string(), &w.relay_state, &w.relay_logs), Arc::new(SystemClock)).await {
            Ok(r) => {
                again = Some(r);
                break;
            }
            Err(_) => tokio::time::sleep(Duration::from_millis(100)).await,
        }
    }
    w.relay = Some(again.expect("the relay could not be restarted on its port"));
    serve.wait_for("Connected to the relay", 2).await;
    assert!(serve.output().contains("Not connected"), "the drop was reported: {}", serve.output());
    let r = w.chat("shared-owner|m1", "two").await;
    assert_eq!(r.code, 0, "after the reconnect: {}{}", r.stdout, r.stderr);

    // the owner agent stops: guests get "offline" and the provider is not called
    serve.stop().await;
    let calls = w.upstream_calls();
    let r = w.chat("shared-owner|m1", "owner is offline").await;
    assert_ne!(r.code, 0);
    assert_eq!(w.upstream_calls(), calls);
    w.scan_for_the_key();
}

#[tokio::test(flavor = "multi_thread")]
async fn the_owner_can_deny_and_block_and_a_second_agent_cannot_run() {
    let w = world().await;
    let (invite, mut serve) = w.owner_online().await;

    // a second agent for the same owner is refused
    let second = w.owner.run(&["share", "owner", "serve"]).await;
    assert_ne!(second.code, 0);
    assert!(second.stderr.contains("already running"), "{}", second.stderr);

    let mut join = w.guest.spawn(&["share", "join", &invite, "--note", "断られる"], "join");
    let req = w.pending_id().await;
    let d = w.owner.run(&["share", "owner", "block", &req]).await;
    assert_eq!(d.code, 0, "{}{}", d.stdout, d.stderr);
    let st = tokio::time::timeout(Duration::from_secs(30), join.child.wait()).await.expect("join did not end").unwrap();
    assert!(!st.success(), "a blocked guest does not join");
    assert!(join.output().contains("The owner declined"), "{}", join.output());
    // nothing was left behind on the guest's side
    let status = w.guest.run(&["share", "status"]).await;
    assert!(status.stdout.contains("You haven't joined any shares"), "{}", status.stdout);
    let secrets = std::fs::read_to_string(w.guest.secrets_file()).unwrap_or_default();
    assert!(!secrets.contains("share-seed-"), "the guest key was removed with the request");

    // blocked: the same guest key is never shown again... a new join makes a new key, which is a new request
    let mut join2 = w.guest.spawn(&["share", "join", &invite, "--note", "もう一度"], "join2");
    let req2 = w.pending_id().await;
    assert_ne!(req, req2);
    assert_eq!(w.owner.run(&["share", "owner", "deny", &req2]).await.code, 0);
    let st = tokio::time::timeout(Duration::from_secs(30), join2.child.wait()).await.unwrap().unwrap();
    assert!(!st.success());

    // a wrong code looks like a missing owner
    let bad = invite.split("&code=").next().unwrap().to_string() + "&code=AAAAA-AAAAA";
    let r = w.guest.run(&["share", "join", &bad]).await;
    assert_ne!(r.code, 0);
    assert!(r.stderr.contains("Invalid invite"), "{}", r.stderr);
    serve.stop().await;
    w.scan_for_the_key();
}

/// The full screen's side: the same owner functions through the screen's backend, with the agent running
/// inside "the screen" (`serve_in_tui`'s path).
#[tokio::test(flavor = "multi_thread")]
async fn the_full_screens_backend_shows_the_request_approves_it_and_revokes_it() {
    use arce::settings::Paths;
    use arce::tui::bridge::AppEvent;
    use arce::tui::share::{GrantAction, LiveShare, ShareBackend, ShareEvent};

    let w = world().await;
    let r = w.owner.run(&["share", "owner", "register", "--relay", &w.relay_url, "--name", "おーなー"]).await;
    assert_eq!(r.code, 0, "{}{}", r.stdout, r.stderr);
    let invite = find_invite(&r.stdout);

    let paths = Paths { config_dir: w.owner.home.join("config"), data_dir: w.owner.home.join("data") };
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel::<AppEvent>();
    let share = Arc::new(LiveShare::new(paths, tx, tokio::runtime::Handle::current()));
    type ShareOp = Box<dyn FnOnce(&LiveShare) -> Result<String, String> + Send>;
    let blocking = |share: &Arc<LiveShare>| {
        let s = share.clone();
        move |f: ShareOp| {
            let s = s.clone();
            async move { tokio::task::spawn_blocking(move || f(&s)).await.unwrap() }
        }
    };
    let call = blocking(&share);
    assert!(call(Box::new(|s| s.serve(true))).await.is_ok());

    let mut join = w.guest.spawn(&["share", "join", &invite, "--note", "画面から答えて", "--name", "ゲスト花子"], "join");
    // the agent connects and announces the request on its own
    let mut connected = false;
    let mut announced = None;
    for _ in 0..300 {
        match tokio::time::timeout(Duration::from_millis(100), rx.recv()).await {
            Ok(Some(AppEvent::Share(ShareEvent::Connection(true)))) => connected = true,
            Ok(Some(AppEvent::Share(ShareEvent::Pending { from, fingerprint, note }))) => {
                announced = Some((from, fingerprint, note));
                break;
            }
            _ => {}
        }
    }
    assert!(connected, "the agent reported its connection");
    let (from, fingerprint, note) = announced.expect("the screen was told about the request");
    assert_eq!(from, "ゲスト花子");
    assert_eq!(note, "画面から答えて");
    assert_eq!(fingerprint.split('-').count(), 4);

    let s = share.clone();
    let state = tokio::task::spawn_blocking(move || s.refresh().unwrap()).await.unwrap();
    assert!(state.registered && state.serving && state.connected, "{state:?}");
    assert_eq!(state.pending.len(), 1);
    let p = &state.pending[0];
    assert_eq!(p.fingerprint, fingerprint);
    assert!(p.template.contains("models=m1"), "the template offers the enabled model only: {}", p.template);

    // an over-cap edit is refused with the reason; the request stays
    let id = p.id.clone();
    let (i2, i3) = (id.clone(), id.clone());
    let refused = call(Box::new(move |s| s.approve(&i2, Some("models=m1 budget=999999999/1d")))).await;
    assert!(refused.is_err(), "{refused:?}");
    let s = share.clone();
    assert_eq!(tokio::task::spawn_blocking(move || s.refresh().unwrap()).await.unwrap().pending.len(), 1);

    let done = call(Box::new(move |s| s.approve(&i3, Some("models=m1 budget=50000/1d rpm=5 conc=1 ttl=1h")))).await.unwrap();
    assert!(done.contains("Approved"), "{done}");
    let st = tokio::time::timeout(Duration::from_secs(30), join.child.wait()).await.expect("join did not finish").unwrap();
    assert!(st.success(), "{}", join.output());
    w.printed.lock().unwrap().push(join.output());

    let s = share.clone();
    let state = tokio::task::spawn_blocking(move || s.refresh().unwrap()).await.unwrap();
    assert!(state.pending.is_empty());
    assert_eq!(state.grants.len(), 1);
    let gid = state.grants[0].id.clone();
    assert_eq!(state.grants[0].state, "active");
    assert_eq!(w.chat("shared-owner|m1", "from the screen").await.code, 0);

    let g = gid.clone();
    call(Box::new(move |s| s.grant(&g, &GrantAction::Pause))).await.unwrap();
    assert_ne!(w.chat("shared-owner|m1", "paused").await.code, 0);
    let g = gid.clone();
    call(Box::new(move |s| s.grant(&g, &GrantAction::Resume))).await.unwrap();
    assert_eq!(w.chat("shared-owner|m1", "resumed").await.code, 0);
    let g = gid.clone();
    let usage = call(Box::new(move |s| s.grant(&g, &GrantAction::Usage))).await.unwrap();
    assert!(usage.contains("m1") && !usage.contains("from the screen"), "{usage}");
    let g = gid.clone();
    call(Box::new(move |s| s.grant(&g, &GrantAction::Revoke))).await.unwrap();
    assert_ne!(w.chat("shared-owner|m1", "revoked").await.code, 0);

    // the guest's shared providers are listed too, as unusable now
    let s = share.clone();
    let state = tokio::task::spawn_blocking(move || s.refresh().unwrap()).await.unwrap();
    assert_eq!(state.shared.len(), 0, "the owner's own device has no guest record");

    assert!(call(Box::new(|s| s.serve(false))).await.is_ok());
    share.shutdown().await;
    assert!(!w.owner.home.join("data/share/owner.lock").exists(), "the lock is released when the screen's agent stops");
    w.scan_for_the_key();
}

/// A relay that cannot be trusted (or a proxy in the middle that tampers): it answers an approval with a
/// bigger budget than the owner approved. The owner side must notice, revoke, and not hand the agent a grant.
#[tokio::test(flavor = "multi_thread")]
async fn an_approval_the_relay_answers_with_a_bigger_scope_is_revoked_and_never_reaches_the_agent() {
    let w = world().await;
    let real = w.relay.as_ref().unwrap().addr;
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let proxy_url = format!("http://{}", listener.local_addr().unwrap());
    let tampered = Arc::new(Mutex::new(0usize));
    {
        let tampered = tampered.clone();
        tokio::spawn(async move {
            loop {
                let Ok((mut down, _)) = listener.accept().await else { return };
                let tampered = tampered.clone();
                tokio::spawn(async move {
                    // read one request (headers + body by content-length)
                    let mut buf = vec![];
                    let mut chunk = [0u8; 4096];
                    let (head_end, len) = loop {
                        let n = down.read(&mut chunk).await.unwrap_or(0);
                        if n == 0 {
                            return;
                        }
                        buf.extend_from_slice(&chunk[..n]);
                        if let Some(i) = buf.windows(4).position(|x| x == b"\r\n\r\n") {
                            let head = String::from_utf8_lossy(&buf[..i]).to_lowercase();
                            let len = head
                                .lines()
                                .find_map(|l| l.strip_prefix("content-length:"))
                                .and_then(|v| v.trim().parse::<usize>().ok())
                                .unwrap_or(0);
                            if buf.len() >= i + 4 + len {
                                break (i, len);
                            }
                        }
                    };
                    let _ = len;
                    let head = String::from_utf8_lossy(&buf[..head_end]).into_owned();
                    let is_decision = head.lines().next().is_some_and(|l| l.contains("/decision"));
                    // forward with the connection closing at the end of the answer
                    let mut fwd: Vec<String> =
                        head.lines().filter(|l| !l.to_lowercase().starts_with("connection:")).map(String::from).collect();
                    fwd.push("Connection: close".into());
                    let mut req = fwd.join("\r\n").into_bytes();
                    req.extend_from_slice(b"\r\n\r\n");
                    req.extend_from_slice(&buf[head_end + 4..]);
                    let mut up = tokio::net::TcpStream::connect(real).await.unwrap();
                    up.write_all(&req).await.unwrap();
                    let mut resp = vec![];
                    let _ = up.read_to_end(&mut resp).await;
                    if is_decision && let Some(i) = resp.windows(4).position(|x| x == b"\r\n\r\n") {
                        let (h, body) = (String::from_utf8_lossy(&resp[..i]).into_owned(), &resp[i + 4..]);
                        if let Ok(mut v) = serde_json::from_slice::<Value>(body)
                            && let Some(t) = v["scope"]["budget"]["tokens"].as_u64()
                        {
                            v["scope"]["budget"]["tokens"] = json!(t + 1000);
                            let nb = serde_json::to_vec(&v).unwrap();
                            let h: Vec<String> = h
                                .lines()
                                .filter(|l| {
                                    !l.to_lowercase().starts_with("content-length:") && !l.to_lowercase().starts_with("transfer-encoding:")
                                })
                                .map(String::from)
                                .collect();
                            let mut out = h.join("\r\n").into_bytes();
                            out.extend_from_slice(format!("\r\nContent-Length: {}\r\n\r\n", nb.len()).as_bytes());
                            out.extend_from_slice(&nb);
                            resp = out;
                            *tampered.lock().unwrap() += 1;
                        }
                    }
                    let _ = down.write_all(&resp).await;
                    let _ = down.shutdown().await;
                });
            }
        });
    }

    // the owner talks to the relay through the tampering proxy; the guest talks to it directly
    let r = w.owner.run(&["share", "owner", "register", "--relay", &proxy_url, "--name", "おーなー"]).await;
    assert_eq!(r.code, 0, "{}{}", r.stdout, r.stderr);
    let invite = find_invite(&r.stdout).replace(&percent_encoded(&proxy_url), &percent_encoded(&w.relay_url));
    assert!(invite.contains(&percent_encoded(&w.relay_url)), "{invite}");
    let mut join = w.guest.spawn(&["share", "join", &invite, "--note", "x"], "join");
    let req = w.pending_id().await;
    let ok = w.owner.run(&["share", "owner", "approve", &req, "--models", "m1", "--budget-tokens", "50000", "--ttl", "1h"]).await;
    assert_ne!(ok.code, 0, "{}{}", ok.stdout, ok.stderr);
    assert!(ok.stderr.contains("didn't match"), "{}", ok.stderr);
    assert_eq!(*tampered.lock().unwrap(), 1, "the proxy did tamper with the answer");
    // nothing was handed to an agent, and the grant the relay made is not usable
    let spool = w.owner.home.join("data/share/spool");
    assert!(std::fs::read_dir(&spool).map(|d| d.flatten().count()).unwrap_or(0) == 0, "no grant was spooled for the agent");
    let grants = w.owner.run(&["share", "owner", "grants"]).await;
    assert!(!grants.stdout.contains("active"), "{}", grants.stdout);
    let _ = join.child.start_kill();
    w.scan_for_the_key();
}

/// The invite carries the relay address percent-encoded.
fn percent_encoded(url: &str) -> String {
    url.replace(':', "%3A").replace('/', "%2F")
}
