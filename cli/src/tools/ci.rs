//! `ci_status`: GitHub Actions, read only: the newest runs of a branch, or the jobs of one run with the
//! steps that failed. The answer the model gets is the app's, word for word.
//!
//! The token: the app's GitHub MCP server's (`gui.mcp.<id>`, the server the app's settings list with the
//! id or name `github`, or an address at api.github.com or githubcopilot.com), else the app's read-only
//! GitHub token (`gui.github`), else the command line's own secret `github`. Without one the public API
//! is used, which answers for a public repository.

use std::path::{Path, PathBuf};
use std::time::Duration;

use serde_json::Value;

use super::Output;
use super::app_ids;

pub const API_URL: &str = "https://api.github.com";

#[derive(Clone, Debug)]
pub struct CiConfig {
    pub token: String,
    /// `owner/name` used when the model names none: the working folder's GitHub remote
    pub default_repo: Option<String>,
    pub api_url: String,
    pub timeout: Duration,
}

impl Default for CiConfig {
    fn default() -> Self {
        CiConfig { token: String::new(), default_repo: None, api_url: API_URL.into(), timeout: Duration::from_secs(30) }
    }
}

impl CiConfig {
    /// The token from the secrets as the module comment says, and the repository of [cwd].
    pub fn load(user_doc: &Value, cwd: &Path, secret: &dyn Fn(&str) -> Option<String>) -> CiConfig {
        let mut ids = vec![];
        for s in user_doc.pointer("/gui/mcpServers").and_then(Value::as_array).into_iter().flatten() {
            let id = s.get("id").and_then(Value::as_str).unwrap_or("");
            let name = s.get("name").and_then(Value::as_str).unwrap_or("").to_lowercase();
            let url = s.get("url").and_then(Value::as_str).unwrap_or("");
            if !id.is_empty()
                && (id.eq_ignore_ascii_case("github")
                    || name == "github"
                    || url.contains("githubcopilot.com")
                    || url.contains("api.github.com"))
            {
                ids.push(app_ids::mcp_token(id));
                break;
            }
        }
        ids.push(app_ids::GITHUB_TOKEN.into());
        ids.push("github".into());
        let token = ids.iter().find_map(|id| secret(id).filter(|v| !v.trim().is_empty())).unwrap_or_default();
        CiConfig { token, default_repo: repo_of(cwd), ..Default::default() }
    }
}

/// The `.git/config` of the repository [cwd] is in (a worktree's `.git` file leads to it).
fn git_config(cwd: &Path) -> Option<PathBuf> {
    let mut dir = Some(cwd);
    while let Some(d) = dir {
        let dot = d.join(".git");
        if dot.is_dir() {
            return Some(dot.join("config"));
        }
        if dot.is_file() {
            let text = std::fs::read_to_string(&dot).ok()?;
            let gitdir = text.lines().find_map(|l| l.strip_prefix("gitdir:"))?.trim();
            let gitdir = if Path::new(gitdir).is_absolute() { PathBuf::from(gitdir) } else { d.join(gitdir) };
            // a worktree keeps its config in the main repository (commondir)
            let common = std::fs::read_to_string(gitdir.join("commondir"))
                .ok()
                .map(|c| if Path::new(c.trim()).is_absolute() { PathBuf::from(c.trim()) } else { gitdir.join(c.trim()) });
            return Some(common.unwrap_or(gitdir).join("config"));
        }
        dir = d.parent();
    }
    None
}

/// `owner/name` of a GitHub remote address (https, ssh or `git@github.com:`).
pub fn repo_of_url(url: &str) -> Option<String> {
    let url = url.trim();
    let rest = ["https://github.com/", "http://github.com/", "ssh://git@github.com/", "git://github.com/", "git@github.com:"]
        .iter()
        .find_map(|p| url.strip_prefix(p))
        .or_else(|| url.strip_prefix("https://").and_then(|u| u.split_once('@')).and_then(|(_, h)| h.strip_prefix("github.com/")))?;
    let rest = rest.trim_end_matches('/');
    let rest = rest.strip_suffix(".git").unwrap_or(rest);
    let (owner, name) = rest.split_once('/')?;
    valid_repo(&format!("{owner}/{name}")).then(|| format!("{owner}/{name}"))
}

/// The GitHub repository of [cwd] from its `origin` remote (else the first remote at GitHub).
pub fn repo_of(cwd: &Path) -> Option<String> {
    let text = std::fs::read_to_string(git_config(cwd)?).ok()?;
    let mut section = String::new();
    let mut found: Vec<(String, String)> = vec![];
    for line in text.lines() {
        let l = line.trim();
        if l.starts_with('[') {
            section = l.to_string();
        } else if let Some((k, v)) = l.split_once('=')
            && k.trim() == "url"
            && section.starts_with("[remote ")
            && let Some(repo) = repo_of_url(v)
        {
            found.push((section.clone(), repo));
        }
    }
    found.iter().find(|(s, _)| s == "[remote \"origin\"]").or(found.first()).map(|(_, r)| r.clone())
}

/// Whether [repository] is `owner/name`.
pub fn valid_repo(repository: &str) -> bool {
    let Some((o, n)) = repository.split_once('/') else { return false };
    let ok = |p: &str| !p.is_empty() && p.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | '-'));
    ok(o) && ok(n)
}

fn text(v: &Value, key: &str) -> String {
    match v.get(key) {
        Some(Value::String(s)) => s.clone(),
        None | Some(Value::Null) => String::new(),
        Some(other) => other.to_string(),
    }
}

/// One workflow run, as the app describes it.
pub fn describe_run(r: &Value) -> String {
    let status = text(r, "status");
    let conclusion = text(r, "conclusion");
    let state = if status != "completed" {
        format!("実行中（{status}）")
    } else if conclusion.is_empty() {
        "終了".into()
    } else {
        conclusion
    };
    let sha = text(r, "head_sha");
    let short: String = if sha.chars().count() > 7 { sha.chars().take(7).collect() } else { sha };
    let event = text(r, "event");
    let label = if event.is_empty() { text(r, "head_branch") } else { event };
    format!("{} [{label}] {state} · {short} · {}", text(r, "name"), text(r, "created_at"))
}

fn failed_steps(job: &Value) -> Vec<String> {
    job.get("steps")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter(|s| matches!(s.get("conclusion").and_then(Value::as_str), Some("failure" | "cancelled")))
        .map(|s| format!("{}（{}）", text(s, "name"), text(s, "conclusion")))
        .collect()
}

/// One job, as the app describes it.
pub fn describe_job(j: &Value) -> String {
    let status = text(j, "status");
    let conclusion = text(j, "conclusion");
    let state = if status == "completed" { if conclusion.is_empty() { "終了".into() } else { conclusion } } else { status };
    let steps = failed_steps(j);
    let steps = if steps.is_empty() { String::new() } else { format!(" — 失敗したステップ: {}", steps.join("、")) };
    format!("{}: {state}{steps}", text(j, "name"))
}

fn job_failed(j: &Value) -> bool {
    matches!(j.get("conclusion").and_then(Value::as_str), Some("failure" | "timed_out"))
}

async fn get(c: &CiConfig, client: &reqwest::Client, path: &str, query: &[(&str, String)]) -> Result<Value, String> {
    let mut req = client
        .get(format!("{}{path}", c.api_url.trim_end_matches('/')))
        .query(query)
        .header("Accept", "application/vnd.github+json")
        .header("X-GitHub-Api-Version", "2022-11-28")
        .header("User-Agent", "AInum")
        .timeout(c.timeout);
    if !c.token.trim().is_empty() {
        req = req.bearer_auth(c.token.trim());
    }
    let r = req.send().await.map_err(|e| if e.is_timeout() { "時間切れです".to_string() } else { e.without_url().to_string() })?;
    let status = r.status().as_u16();
    let bytes = r.bytes().await.map_err(|e| e.to_string())?;
    if status != 200 {
        return Err(if status == 401 || status == 403 {
            format!("HTTP {status}（トークンの権限に Actions: Read があるか確かめてください）")
        } else {
            format!("HTTP {status}")
        });
    }
    let v: Value = serde_json::from_slice(&bytes).map_err(|_| "応答が JSON ではありません".to_string())?;
    if v.is_object() { Ok(v) } else { Err("応答が JSON ではありません".into()) }
}

/// The repository to read: the one the model named, else the default.
fn split(repository: &str, c: &CiConfig) -> Result<String, String> {
    let r = repository.trim();
    if r.is_empty() {
        return c.default_repo.clone().ok_or_else(|| "リポジトリ（owner/name）を指定してください".to_string());
    }
    if valid_repo(r) { Ok(r.to_string()) } else { Err("リポジトリは owner/name の形式で指定してください".into()) }
}

/// Checks the arguments the way the app's parser does; Err is told to the model.
pub fn check(a: &serde_json::Map<String, Value>) -> Result<(), String> {
    if let Some(r) = a.get("repository").and_then(Value::as_str).map(str::trim).filter(|r| !r.is_empty())
        && !valid_repo(r)
    {
        return Err("repository must look like owner/name".into());
    }
    for k in ["limit", "run_id"] {
        if a.get(k).is_some_and(|v| !v.is_null() && !v.is_number()) {
            return Err(format!("argument has the wrong type: {k}"));
        }
    }
    Ok(())
}

pub async fn run(a: &serde_json::Map<String, Value>, c: &CiConfig, client: &reqwest::Client) -> Output {
    let repository = a.get("repository").and_then(Value::as_str).unwrap_or("").trim().to_string();
    let branch = a.get("branch").and_then(Value::as_str).unwrap_or("").trim().to_string();
    let limit = a.get("limit").and_then(Value::as_f64).map(|l| l as i64).unwrap_or(10).clamp(1, 30);
    let run_id = a.get("run_id").and_then(Value::as_f64).map(|r| r as i64);
    let result: Result<Output, String> = async {
        let repo = split(&repository, c)?;
        if let Some(id) = run_id {
            let v = get(c, client, &format!("/repos/{repo}/actions/runs/{id}/jobs"), &[("per_page", "50".into())]).await?;
            let jobs: Vec<&Value> = v.get("jobs").and_then(Value::as_array).into_iter().flatten().filter(|j| j.is_object()).collect();
            let failed = jobs.iter().filter(|j| job_failed(j)).count();
            let mut b = format!("Run {id} のジョブ（{} 件、失敗 {failed} 件）:\n", jobs.len());
            for j in &jobs {
                b.push_str(&format!("- {}\n", describe_job(j)));
            }
            if !jobs.is_empty() && failed == 0 && jobs.iter().all(|j| j.get("status").and_then(Value::as_str) == Some("completed")) {
                b.push_str("→ すべて成功しました。\n");
            }
            let summary = format!("run {id}: {} jobs ({failed} failed)", jobs.len());
            return Ok(Output { content: b.trim_end().to_string(), ok: true, summary, external: false });
        }
        let mut query = vec![("per_page", limit.to_string())];
        if !branch.is_empty() {
            query.push(("branch", branch.clone()));
        }
        let v = get(c, client, &format!("/repos/{repo}/actions/runs"), &query).await?;
        let runs: Vec<&Value> = v.get("workflow_runs").and_then(Value::as_array).into_iter().flatten().filter(|r| r.is_object()).collect();
        if runs.is_empty() {
            return Ok(Output::ok("この条件のワークフローの実行はありませんでした。".into(), "no runs".into()));
        }
        let mut b =
            format!("直近の実行（{} 件{}）:\n", runs.len(), if branch.is_empty() { String::new() } else { format!("、ブランチ {branch}") });
        for r in &runs {
            let url = r.get("html_url").and_then(Value::as_str).map(|u| format!("  {u}")).unwrap_or_default();
            b.push_str(&format!("- {}{url}\n", describe_run(r)));
        }
        b.push_str("失敗した実行は run_id を渡すと、失敗したステップまで出します。\n");
        let red = runs.iter().filter(|r| matches!(r.get("conclusion").and_then(Value::as_str), Some("failure" | "timed_out"))).count();
        Ok(Output {
            content: b.trim_end().to_string(),
            ok: true,
            summary: format!("{} runs of {repo} ({red} red)", runs.len()),
            external: false,
        })
    }
    .await;
    result.unwrap_or_else(|e| Output {
        content: format!("CI を読めませんでした: {e}"),
        ok: false,
        summary: format!("CI: {e}"),
        external: false,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tools::testserver::{Reply, serve};
    use serde_json::json;

    fn args(v: Value) -> serde_json::Map<String, Value> {
        v.as_object().unwrap().clone()
    }

    #[test]
    fn remotes_are_read_as_owner_and_name() {
        assert_eq!(repo_of_url("https://github.com/keusidan/AInum.git").as_deref(), Some("keusidan/AInum"));
        assert_eq!(repo_of_url("git@github.com:keusidan/AInum.git").as_deref(), Some("keusidan/AInum"));
        assert_eq!(repo_of_url("ssh://git@github.com/a/b").as_deref(), Some("a/b"));
        assert_eq!(repo_of_url("https://x-access-token:t@github.com/a/b.git").as_deref(), Some("a/b"));
        assert_eq!(repo_of_url("https://gitlab.com/a/b.git"), None);
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join(".git")).unwrap();
        std::fs::write(
            dir.path().join(".git/config"),
            "[core]\n\tbare = false\n[remote \"upstream\"]\n\turl = https://github.com/up/stream.git\n[remote \"origin\"]\n\turl = git@github.com:me/mine.git\n",
        )
        .unwrap();
        std::fs::create_dir_all(dir.path().join("src/deep")).unwrap();
        assert_eq!(repo_of(&dir.path().join("src/deep")).as_deref(), Some("me/mine"));
    }

    #[test]
    fn the_token_is_the_apps_github_servers_then_its_github_token() {
        let doc = json!({"gui": {"mcpServers": [{"id": "fs", "url": "http://x"}, {"id": "gh", "name": "GitHub", "url": "https://api.githubcopilot.com/mcp/"}]}});
        let dir = tempfile::tempdir().unwrap();
        let c = CiConfig::load(&doc, dir.path(), &|id| match id {
            "gui.mcp.gh" => Some("MCP".into()),
            "gui.github" => Some("APP".into()),
            _ => None,
        });
        assert_eq!(c.token, "MCP");
        let c = CiConfig::load(&json!({}), dir.path(), &|id| (id == "gui.github").then(|| "APP".to_string()));
        assert_eq!(c.token, "APP");
        let c = CiConfig::load(&json!({}), dir.path(), &|id| (id == "github").then(|| "OWN".to_string()));
        assert_eq!(c.token, "OWN");
        assert!(c.default_repo.is_none());
    }

    #[tokio::test]
    async fn runs_and_jobs_are_written_like_the_app_writes_them() {
        let server = serve(|req| {
            assert_eq!(req.header("authorization").as_deref(), Some("Bearer T"));
            assert_eq!(req.header("x-github-api-version").as_deref(), Some("2022-11-28"));
            if req.path.starts_with("/repos/o/r/actions/runs/7/jobs") {
                Reply::json(
                    r#"{"jobs":[{"name":"linux","status":"completed","conclusion":"success","steps":[]},
                        {"name":"windows","status":"completed","conclusion":"failure","steps":[{"name":"test","conclusion":"failure"},{"name":"build","conclusion":"success"}]}]}"#,
                )
            } else if req.path.starts_with("/repos/o/r/actions/runs") {
                Reply::json(
                    r#"{"workflow_runs":[{"id":7,"name":"CI","head_branch":"dev","head_sha":"0123456789ab","event":"push","status":"completed","conclusion":"failure","created_at":"2026-12-17T01:02:03Z","html_url":"https://github.com/o/r/actions/runs/7"},
                        {"id":8,"name":"CI","head_branch":"dev","head_sha":"fedcba","event":"","status":"in_progress","conclusion":null,"created_at":"2026-12-17T02:00:00Z"}]}"#,
                )
            } else {
                Reply::status(404, "{}")
            }
        })
        .await;
        let c =
            CiConfig { token: "T".into(), default_repo: Some("o/r".into()), api_url: server.base.clone(), timeout: Duration::from_secs(5) };
        let client = reqwest::Client::new();
        let out = run(&args(json!({"branch": "dev", "limit": 2})), &c, &client).await;
        assert_eq!(
            out.content,
            "直近の実行（2 件、ブランチ dev）:\n- CI [push] failure · 0123456 · 2026-12-17T01:02:03Z  https://github.com/o/r/actions/runs/7\n- CI [dev] 実行中（in_progress） · fedcba · 2026-12-17T02:00:00Z\n失敗した実行は run_id を渡すと、失敗したステップまで出します。"
        );
        assert!(server.requests()[0].path.contains("per_page=2&branch=dev"), "{}", server.requests()[0].path);
        let out = run(&args(json!({"run_id": 7})), &c, &client).await;
        assert_eq!(
            out.content,
            "Run 7 のジョブ（2 件、失敗 1 件）:\n- linux: success\n- windows: failure — 失敗したステップ: test（failure）"
        );
        // a repository that does not answer
        let out = run(&args(json!({"repository": "x/y"})), &c, &client).await;
        assert!(!out.ok);
        assert_eq!(out.content, "CI を読めませんでした: HTTP 404");
        // no repository at all
        let none = CiConfig { default_repo: None, ..c.clone() };
        assert_eq!(
            run(&args(json!({})), &none, &client).await.content,
            "CI を読めませんでした: リポジトリ（owner/name）を指定してください"
        );
        assert!(check(&args(json!({"repository": "not a repo"}))).is_err());
        assert!(check(&args(json!({"run_id": "7"}))).is_err());
    }
}
