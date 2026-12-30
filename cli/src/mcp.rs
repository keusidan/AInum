//! MCP servers: stdio (JSON-RPC, one message per line) and Streamable HTTP (2025-03-26).
//!
//! A server's tools are offered as `mcp_<server>__<tool>`. When the servers together have more tools
//! than `mcp.lazy_threshold`, the model gets three small tools instead (`mcp_find`, `mcp_describe`,
//! `mcp_call`) and reads a definition only when it needs it: long tool lists cost tokens on every
//! request and slow the first word of a reply.

use std::collections::HashMap;
use std::process::Stdio;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use anyhow::{Context, Result, anyhow, bail};
use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::process::{Child, ChildStdin};
use tokio::sync::{Mutex, oneshot};

use crate::llm::ToolSpec;
use crate::settings::McpServer;

const PROTOCOL_VERSION: &str = "2025-06-18";

type Pending = Arc<Mutex<HashMap<u64, oneshot::Sender<Result<Value, String>>>>>;

pub struct Client {
    pub id: String,
    pub tools: Vec<McpTool>,
    timeout: Duration,
    inner: Inner,
}

/// How one server is reached: a child process over stdio, or an HTTP endpoint.
/// The stdio side holds the child and its pipes, and is boxed so the two variants are the same
/// size (clippy's large_enum_variant, which the Windows toolchain flags).
enum Inner {
    Proc(Box<StdioTransport>),
    Http(Http),
}

/// A stdio server: the spawned child and its pending responses.
struct StdioTransport {
    stdin: Mutex<ChildStdin>,
    pending: Pending,
    next: AtomicU64,
    _child: Child,
}

/// A Streamable HTTP server: one JSON-RPC message per POST, answered as JSON or a server-sent
/// event stream.
struct Http {
    http: reqwest::Client,
    url: url::Url,
    next: AtomicU64,
}

#[derive(Clone, Debug)]
pub struct McpTool {
    pub server: String,
    pub name: String,
    pub description: String,
    pub schema: Value,
}

impl McpTool {
    pub fn full_name(&self) -> String {
        format!("mcp_{}__{}", self.server, self.name)
    }
}

impl Client {
    /// Starts [server] and reads its tools. [fill] puts secrets into the environment values.
    /// A server with a `url` is reached over Streamable HTTP; otherwise it is started as a
    /// stdio child process.
    pub async fn start(server: &McpServer, fill: &(dyn Fn(&str) -> String + Sync), timeout: Duration) -> Result<Client> {
        let inner = if server.url.is_empty() {
            Inner::Proc(Box::new(StdioTransport::start(server, fill).await?))
        } else {
            Inner::Http(Http::start(server, fill, timeout).await?)
        };
        let mut client = Client { id: server.id.clone(), tools: vec![], timeout, inner };
        client
            .request("initialize", json!({ "protocolVersion": PROTOCOL_VERSION, "capabilities": {}, "clientInfo": { "name": "arce-ai-cli", "version": env!("CARGO_PKG_VERSION") } }))
            .await
            .with_context(|| format!("failed to initialize {}", server.id))?;
        client.notify("notifications/initialized", json!({})).await?;
        let mut cursor: Option<String> = None;
        loop {
            let params = match &cursor {
                Some(c) => json!({ "cursor": c }),
                None => json!({}),
            };
            let r = client.request("tools/list", params).await?;
            for t in r["tools"].as_array().into_iter().flatten() {
                let Some(name) = t["name"].as_str() else { continue };
                client.tools.push(McpTool {
                    server: server.id.clone(),
                    name: name.to_string(),
                    description: t["description"].as_str().unwrap_or("").to_string(),
                    schema: t.get("inputSchema").cloned().unwrap_or(json!({ "type": "object" })),
                });
            }
            match r["nextCursor"].as_str() {
                Some(c) if !c.is_empty() => cursor = Some(c.to_string()),
                _ => break,
            }
        }
        Ok(client)
    }

    /// Sends a JSON-RPC request and waits for the answer with the matching id.
    async fn request(&self, method: &str, params: Value) -> Result<Value> {
        match &self.inner {
            Inner::Proc(s) => s.request(self, method, params).await,
            Inner::Http(h) => h.request(self, method, params).await,
        }
    }

    async fn notify(&self, method: &str, params: Value) -> Result<()> {
        let msg = json!({ "jsonrpc": "2.0", "method": method, "params": params });
        match &self.inner {
            Inner::Proc(s) => {
                let mut stdin = s.stdin.lock().await;
                stdin.write_all(format!("{msg}\n").as_bytes()).await?;
                stdin.flush().await?;
            }
            Inner::Http(h) => {
                h.notify(msg).await?;
            }
        }
        Ok(())
    }

    /// Calls [tool]; the text of the result, and whether the server said it failed.
    pub async fn call(&self, tool: &str, arguments: Value) -> Result<(String, bool)> {
        let r = self.request("tools/call", json!({ "name": tool, "arguments": arguments })).await?;
        Ok(result_text(&r))
    }
}

impl StdioTransport {
    /// Spawns the child, starts the reader loop, and returns the transport.
    async fn start(server: &McpServer, fill: &(dyn Fn(&str) -> String + Sync)) -> Result<StdioTransport> {
        let mut cmd = tokio::process::Command::new(&server.command);
        cmd.args(&server.args).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null()).kill_on_drop(true);
        for (k, v) in &server.env {
            cmd.env(k, fill(v));
        }
        let mut child = cmd.spawn().with_context(|| format!("cannot start MCP server {} ({})", server.id, server.command))?;
        let stdin = child.stdin.take().ok_or_else(|| anyhow!("no stdin"))?;
        let stdout = child.stdout.take().ok_or_else(|| anyhow!("no stdout"))?;
        let pending: Pending = Arc::new(Mutex::new(HashMap::new()));
        let reader_pending = pending.clone();
        tokio::spawn(async move {
            let mut lines = BufReader::new(stdout).lines();
            while let Ok(Some(line)) = lines.next_line().await {
                let Ok(v) = serde_json::from_str::<Value>(&line) else { continue };
                let Some(id) = v.get("id").and_then(Value::as_u64) else { continue };
                if v.get("method").is_some() {
                    continue; // a request from the server (sampling, roots): not offered
                }
                if let Some(tx) = reader_pending.lock().await.remove(&id) {
                    let r = match v.get("error") {
                        Some(e) => Err(e.get("message").and_then(Value::as_str).unwrap_or("MCP error").to_string()),
                        None => Ok(v.get("result").cloned().unwrap_or(Value::Null)),
                    };
                    let _ = tx.send(r);
                }
            }
            // the server ended: everyone waiting gets an error
            for (_, tx) in reader_pending.lock().await.drain() {
                let _ = tx.send(Err("the MCP server exited".into()));
            }
        });
        Ok(StdioTransport { stdin: Mutex::new(stdin), pending, next: AtomicU64::new(1), _child: child })
    }

    async fn request(&self, client: &Client, method: &str, params: Value) -> Result<Value> {
        let id = self.next.fetch_add(1, Ordering::SeqCst);
        let (tx, rx) = oneshot::channel();
        self.pending.lock().await.insert(id, tx);
        let msg = json!({ "jsonrpc": "2.0", "id": id, "method": method, "params": params });
        let mut stdin = self.stdin.lock().await;
        stdin.write_all(format!("{msg}\n").as_bytes()).await?;
        stdin.flush().await?;
        drop(stdin);
        match tokio::time::timeout(client.timeout, rx).await {
            Err(_) => {
                self.pending.lock().await.remove(&id);
                bail!("MCP server {} did not answer within {}s", client.id, client.timeout.as_secs())
            }
            Ok(Err(_)) => bail!("lost the connection to MCP server {}", client.id),
            Ok(Ok(Err(e))) => bail!("{e}"),
            Ok(Ok(Ok(v))) => Ok(v),
        }
    }
}

/// The token of HTTP server [server] as it is sent: `env:NAME` reads the environment variable NAME, anything
/// else has its `{{secret:ID}}` filled by [fill]. None when there is no token, or when what it names has no
/// value (an id that is not stored, an unset variable).
pub fn token_value(server: &McpServer, fill: &(dyn Fn(&str) -> String + Sync)) -> Option<String> {
    let raw = server.token.trim();
    if raw.is_empty() {
        return None;
    }
    let value = match raw.strip_prefix("env:") {
        Some(name) => std::env::var(name.trim()).unwrap_or_default(),
        None => fill(raw),
    };
    let value = value.trim().to_string();
    (!value.is_empty() && !value.contains("{{")).then_some(value)
}

/// The headers sent with every request to HTTP server [server]: its `headers` (with `{{secret:ID}}` filled by
/// [fill]) and, when its token has a value ([`token_value`]), `Authorization: Bearer <token>`.
pub fn http_headers(server: &McpServer, fill: &(dyn Fn(&str) -> String + Sync)) -> Result<reqwest::header::HeaderMap> {
    use reqwest::header::{AUTHORIZATION, HeaderMap, HeaderName, HeaderValue};
    let mut out = HeaderMap::new();
    for (k, v) in &server.headers {
        let name = HeaderName::from_bytes(k.trim().as_bytes())
            .with_context(|| format!("MCP server {}: \"{k}\" is not a header name", server.id))?;
        let mut value = HeaderValue::from_str(fill(v).trim())
            .map_err(|_| anyhow!("MCP server {}: the value of header {k} cannot be sent", server.id))?;
        value.set_sensitive(true);
        out.insert(name, value);
    }
    if let Some(token) = token_value(server, fill) {
        let mut value = HeaderValue::from_str(&format!("Bearer {token}"))
            .map_err(|_| anyhow!("MCP server {}: the token cannot be sent as a header", server.id))?;
        value.set_sensitive(true);
        out.insert(AUTHORIZATION, value);
    }
    Ok(out)
}

impl Http {
    async fn start(server: &McpServer, fill: &(dyn Fn(&str) -> String + Sync), timeout: Duration) -> Result<Http> {
        let url =
            url::Url::parse(&server.url).with_context(|| format!("MCP server {} has an invalid url \"{}\"", server.id, server.url))?;
        let http = arce_base::http::client_builder()
            .default_headers(http_headers(server, fill)?)
            .timeout(timeout)
            .user_agent(concat!("arce-ai-cli/", env!("CARGO_PKG_VERSION")))
            .build()
            .context("cannot start the HTTP client")?;
        Ok(Http { http, url, next: AtomicU64::new(1) })
    }

    /// A notification: POSTed, the (usually empty) answer is ignored.
    async fn notify(&self, msg: Value) -> Result<()> {
        let r = self.http.post(self.url.as_str()).json(&msg).send().await?;
        if !r.status().is_success() && r.status() != reqwest::StatusCode::ACCEPTED {
            bail!("the MCP server answered {}", r.status());
        }
        Ok(())
    }

    async fn request(&self, client: &Client, method: &str, params: Value) -> Result<Value> {
        let id = self.next.fetch_add(1, Ordering::SeqCst);
        let msg = json!({ "jsonrpc": "2.0", "id": id, "method": method, "params": params });
        let r = self.http.post(self.url.as_str()).json(&msg).send().await?;
        let status = r.status();
        if !status.is_success() {
            bail!("MCP server {} answered {}", client.id, status);
        }
        let body = r.text().await?;
        // the answer may be plain JSON or a server-sent event stream (one `data:` line per event)
        let text = if body.starts_with('{') {
            body
        } else {
            body.lines().filter_map(|l| l.strip_prefix("data:").map(str::trim)).find(|l| l.starts_with('{')).unwrap_or("").to_string()
        };
        let v: Value = serde_json::from_str(&text).with_context(|| format!("cannot read the answer from MCP server {}", client.id))?;
        match v.get("error") {
            Some(e) => bail!("{}", e.get("message").and_then(Value::as_str).unwrap_or("MCP error")),
            None => Ok(v.get("result").cloned().unwrap_or(Value::Null)),
        }
    }
}

/// The text parts of a `tools/call` result (other parts are named), and `isError`.
pub fn result_text(r: &Value) -> (String, bool) {
    let mut out = vec![];
    for part in r["content"].as_array().into_iter().flatten() {
        match part["type"].as_str() {
            Some("text") => out.push(part["text"].as_str().unwrap_or("").to_string()),
            Some("resource") => out.push(
                part["resource"]["text"]
                    .as_str()
                    .map(str::to_string)
                    .unwrap_or_else(|| format!("[resource {}]", part["resource"]["uri"].as_str().unwrap_or(""))),
            ),
            Some(other) => out.push(format!("[{other}]")),
            None => {}
        }
    }
    if out.is_empty()
        && let Some(s) = r.get("structuredContent")
    {
        out.push(s.to_string());
    }
    (out.join("\n"), r["isError"].as_bool().unwrap_or(false))
}
/// The servers of a process with many conversations (the app-server): started the first time a
/// conversation needs them and shared by every conversation after that, one set per configuration
/// (the server list and the lazy threshold), so a project that adds a server gets its own set.
#[derive(Default)]
pub struct Pool {
    started: Mutex<HashMap<String, Arc<Manager>>>,
}

impl Pool {
    /// The servers for [servers], started now when they are not yet. The errors are those of the
    /// start (none when the servers were already running).
    pub async fn get(
        &self,
        servers: &[McpServer],
        lazy_threshold: usize,
        fill: &(dyn Fn(&str) -> String + Sync),
        timeout: Duration,
    ) -> (Arc<Manager>, Vec<String>) {
        let key = format!("{lazy_threshold}:{}", serde_json::to_string(servers).unwrap_or_default());
        // held while starting, so two conversations that start at once do not start them twice
        let mut started = self.started.lock().await;
        if let Some(m) = started.get(&key) {
            return (m.clone(), vec![]);
        }
        let (m, errors) = Manager::start(servers, lazy_threshold, fill, timeout).await;
        let m = Arc::new(m);
        started.insert(key, m.clone());
        (m, errors)
    }

    /// How many sets of servers were started.
    pub async fn sets(&self) -> usize {
        self.started.lock().await.len()
    }
}

/// Every running server.
#[derive(Default)]
pub struct Manager {
    pub clients: Vec<Client>,
    pub lazy: bool,
}

impl Manager {
    pub async fn start(
        servers: &[McpServer],
        lazy_threshold: usize,
        fill: &(dyn Fn(&str) -> String + Sync),
        timeout: Duration,
    ) -> (Manager, Vec<String>) {
        let mut m = Manager::default();
        let mut errors = vec![];
        for s in servers.iter().filter(|s| s.enabled && (!s.command.is_empty() || !s.url.is_empty())) {
            if !crate::secrets::valid_id(&s.id) {
                errors.push(format!("MCP server id \"{}\" cannot be used", s.id));
                continue;
            }
            match Client::start(s, fill, timeout).await {
                Ok(c) => m.clients.push(c),
                Err(e) => errors.push(format!("{e:#}")),
            }
        }
        m.lazy = m.tool_count() > lazy_threshold;
        (m, errors)
    }

    pub fn tool_count(&self) -> usize {
        self.clients.iter().map(|c| c.tools.len()).sum()
    }

    pub fn all_tools(&self) -> impl Iterator<Item = &McpTool> {
        self.clients.iter().flat_map(|c| c.tools.iter())
    }

    pub fn find_tool(&self, full: &str) -> Option<(&Client, &McpTool)> {
        self.clients.iter().find_map(|c| c.tools.iter().find(|t| t.full_name() == full).map(|t| (c, t)))
    }

    pub fn specs(&self) -> Vec<ToolSpec> {
        if self.clients.is_empty() {
            return vec![];
        }
        if self.lazy {
            return vec![
                ToolSpec {
                    name: "mcp_find".into(),
                    description: "Find tools of the MCP servers by words; returns names and one-line descriptions.".into(),
                    parameters: json!({"type":"object","properties":{"query":{"type":"string"}},"required":["query"]}),
                },
                ToolSpec {
                    name: "mcp_describe".into(),
                    description: "The full definition (parameters) of one MCP tool.".into(),
                    parameters: json!({"type":"object","properties":{"name":{"type":"string"}},"required":["name"]}),
                },
                ToolSpec {
                    name: "mcp_call".into(),
                    description: "Call an MCP tool by its full name with its arguments.".into(),
                    parameters: json!({"type":"object","properties":{"name":{"type":"string"},"arguments":{"type":"object"}},"required":["name"]}),
                },
            ];
        }
        self.all_tools()
            .map(|t| ToolSpec {
                name: t.full_name(),
                description: format!("[{}] {}", t.server, t.description),
                parameters: t.schema.clone(),
            })
            .collect()
    }

    /// `mcp_find`: tools whose name or description holds every word.
    pub fn find(&self, query: &str) -> String {
        let words: Vec<String> = query.split_whitespace().map(str::to_lowercase).collect();
        let hits: Vec<String> = self
            .all_tools()
            .filter(|t| {
                let hay = format!("{} {}", t.full_name(), t.description).to_lowercase();
                words.iter().all(|w| hay.contains(w.as_str()))
            })
            .take(30)
            .map(|t| format!("{} — {}", t.full_name(), t.description.lines().next().unwrap_or("")))
            .collect();
        if hits.is_empty() { "(nothing found. Try other words)".into() } else { hits.join("\n") }
    }

    pub fn describe(&self, name: &str) -> String {
        match self.find_tool(name) {
            Some((_, t)) => json!({ "name": t.full_name(), "description": t.description, "parameters": t.schema }).to_string(),
            None => format!("there is no MCP tool named {name} (search with mcp_find)"),
        }
    }
}

#[cfg(test)]
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn result_text_reads_parts() {
        let r = json!({"content":[{"type":"text","text":"a"},{"type":"image","data":"x"},{"type":"resource","resource":{"uri":"file:///x"}}],"isError":true});
        assert_eq!(result_text(&r), ("a\n[image]\n[resource file:///x]".into(), true));
    }

    #[cfg(unix)]
    #[tokio::test(flavor = "multi_thread")]
    async fn a_pool_starts_the_servers_once_for_every_conversation() {
        let dir = tempfile::tempdir().unwrap();
        let log = dir.path().join("starts");
        // writes a line each time it is started, then answers as a server with no tools
        let script = format!(
            r#"echo started >> '{}'
while IFS= read -r line; do
  id=$(printf '%s' "$line" | sed -n 's/.*"id":\([0-9]*\).*/\1/p')
  case "$line" in
    *'"initialize"'*) printf '{{"jsonrpc":"2.0","id":%s,"result":{{"capabilities":{{}}}}}}\n' "$id" ;;
    *'"tools/list"'*) printf '{{"jsonrpc":"2.0","id":%s,"result":{{"tools":[]}}}}\n' "$id" ;;
  esac
done
"#,
            log.display()
        );
        let server =
            McpServer { id: "p".into(), command: "sh".into(), args: vec!["-c".into(), script], enabled: true, ..Default::default() };
        let servers = vec![server];
        let pool = Pool::default();
        let fill = |v: &str| v.to_string();
        let t = Duration::from_secs(5);
        let ((a, e1), (b, e2)) = tokio::join!(pool.get(&servers, 10, &fill, t), pool.get(&servers, 10, &fill, t));
        assert!(e1.is_empty() && e2.is_empty(), "{e1:?} {e2:?}");
        assert!(Arc::ptr_eq(&a, &b));
        assert_eq!(std::fs::read_to_string(&log).unwrap().lines().count(), 1);
        assert_eq!(pool.sets().await, 1);
        // another configuration gets its own set
        let (c, _) = pool.get(&servers, 0, &fill, t).await;
        assert!(!Arc::ptr_eq(&a, &c));
        assert_eq!(pool.sets().await, 2);
    }

    #[tokio::test]
    async fn talks_to_a_stdio_server() {
        // a tiny server in sh: answers initialize, tools/list and one tools/call
        let script = r#"
while IFS= read -r line; do
  id=$(printf '%s' "$line" | sed -n 's/.*"id":\([0-9]*\).*/\1/p')
  case "$line" in
    *'"initialize"'*) printf '{"jsonrpc":"2.0","id":%s,"result":{"capabilities":{}}}\n' "$id" ;;
    *'"tools/list"'*) printf '{"jsonrpc":"2.0","id":%s,"result":{"tools":[{"name":"echo","description":"Echo text","inputSchema":{"type":"object"}}]}}\n' "$id" ;;
    *'"tools/call"'*) printf '{"jsonrpc":"2.0","id":%s,"result":{"content":[{"type":"text","text":"pong"}]}}\n' "$id" ;;
  esac
done
"#;
        let server =
            McpServer { id: "t".into(), command: "sh".into(), args: vec!["-c".into(), script.into()], enabled: true, ..Default::default() };
        let (m, errors) = Manager::start(&[server], 0, &|v| v.to_string(), Duration::from_secs(5)).await;
        assert!(errors.is_empty(), "{errors:?}");
        assert!(m.lazy);
        assert_eq!(m.find("echo"), "mcp_t__echo — Echo text");
        let (c, t) = m.find_tool("mcp_t__echo").unwrap();
        assert_eq!(c.call(&t.name, json!({})).await.unwrap(), ("pong".into(), false));
    }

    /// Reads one full HTTP request (headers plus the Content-Length bytes) from a socket: its body.
    async fn read_request(sock: &mut tokio::net::TcpStream) -> Option<Value> {
        read_request_with_head(sock).await.map(|(_, v)| v)
    }

    /// [read_request] with the request's head (the request line and the headers).
    async fn read_request_with_head(sock: &mut tokio::net::TcpStream) -> Option<(String, Value)> {
        use tokio::io::AsyncReadExt;
        let mut buf = Vec::new();
        let mut chunk = [0u8; 1024];
        // read until the end of the headers
        loop {
            let n = sock.read(&mut chunk).await.ok()?;
            if n == 0 {
                return None;
            }
            buf.extend_from_slice(&chunk[..n]);
            if buf.windows(4).any(|w| w == b"\r\n\r\n") {
                break;
            }
        }
        let head = String::from_utf8_lossy(&buf).to_string();
        let body_start = head.find("\r\n\r\n").unwrap() + 4;
        let mut want = 0usize;
        for line in head.lines() {
            if let Some(v) = line.strip_prefix("Content-Length:") {
                want = v.trim().parse().unwrap_or(0);
            }
        }
        let have = buf.len() - body_start;
        if have < want {
            let mut rest = vec![0u8; want - have];
            sock.read_exact(&mut rest).await.ok()?;
            buf.extend_from_slice(&rest);
        }
        let body = String::from_utf8_lossy(&buf[body_start..]).to_string();
        Some((head[..body_start].to_string(), serde_json::from_str(&body).ok()?))
    }

    #[test]
    fn the_token_is_read_from_a_secret_or_the_environment_and_left_out_without_a_value() {
        let fill = |v: &str| crate::secrets::placeholders::substitute(v, |id| (id == "t").then(|| "S3".to_string()));
        let mut s = McpServer { id: "h".into(), url: "https://h.test/mcp".into(), ..Default::default() };
        assert_eq!(token_value(&s, &fill), None);
        s.token = "{{secret:t}}".into();
        assert_eq!(token_value(&s, &fill).as_deref(), Some("S3"));
        s.token = "{{secret:missing}}".into();
        assert_eq!(token_value(&s, &fill), None, "an id with no value sends nothing");
        s.token = "env:AINUM_TEST_MCP_TOKEN_UNSET_X".into();
        assert_eq!(token_value(&s, &fill), None);
        s.token = "{{secret:t}}".into();
        s.headers.insert("X-Team".into(), "a-{{secret:t}}".into());
        let h = http_headers(&s, &fill).unwrap();
        assert_eq!(h.get("authorization").unwrap().to_str().unwrap(), "Bearer S3");
        assert_eq!(h.get("x-team").unwrap().to_str().unwrap(), "a-S3");
        s.headers.insert("bad name".into(), "x".into());
        assert!(http_headers(&s, &fill).is_err());
    }

    /// The token and the headers of an HTTP server go with every request.
    #[tokio::test]
    async fn an_http_server_gets_the_token_and_the_headers() {
        use tokio::io::AsyncWriteExt;
        use tokio::net::TcpListener;

        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        tokio::spawn(async move {
            loop {
                let Ok((mut sock, _)) = listener.accept().await else { break };
                tokio::spawn(async move {
                    let Some((head, msg)) = read_request_with_head(&mut sock).await else { return };
                    let head = head.to_lowercase();
                    if !head.contains("authorization: bearer tok-1") || !head.contains("x-team: blue") {
                        let _ = sock.write_all(b"HTTP/1.1 401 Unauthorized\r\nConnection: close\r\nContent-Length: 0\r\n\r\n").await;
                        return;
                    }
                    if msg.get("id").is_none() {
                        let _ = sock.write_all(b"HTTP/1.1 202 Accepted\r\nConnection: close\r\nContent-Length: 0\r\n\r\n").await;
                        return;
                    }
                    let id = msg["id"].clone();
                    let ans = match msg["method"].as_str() {
                        Some("initialize") => json!({"jsonrpc":"2.0","id":id,"result":{"capabilities":{}}}),
                        Some("tools/list") => json!({"jsonrpc":"2.0","id":id,"result":{"tools":[{"name":"who"}]}}),
                        _ => return,
                    };
                    let body = ans.to_string();
                    let resp = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{}",
                        body.len(),
                        body
                    );
                    let _ = sock.write_all(resp.as_bytes()).await;
                });
            }
        });
        let fill = |v: &str| crate::secrets::placeholders::substitute(v, |id| (id == "team-token").then(|| "tok-1".to_string()));
        let mut server = McpServer { id: "h".into(), url: url.clone(), enabled: true, ..Default::default() };
        let (_, errors) = Manager::start(std::slice::from_ref(&server), 40, &fill, Duration::from_secs(5)).await;
        assert!(errors[0].contains("401"), "without them it is refused: {errors:?}");
        server.token = "{{secret:team-token}}".into();
        server.headers.insert("X-Team".into(), "blue".into());
        let (m, errors) = Manager::start(&[server], 40, &fill, Duration::from_secs(5)).await;
        assert!(errors.is_empty(), "{errors:?}");
        assert_eq!(m.clients[0].tools[0].name, "who");
    }

    /// A Streamable HTTP server: one JSON-RPC answer per POST, as plain JSON.
    #[tokio::test]
    async fn talks_to_a_streamable_http_server() {
        use tokio::io::AsyncWriteExt;
        use tokio::net::TcpListener;

        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        tokio::spawn(async move {
            loop {
                let Ok((mut sock, _)) = listener.accept().await else { break };
                tokio::spawn(async move {
                    let Some(msg) = read_request(&mut sock).await else { return };
                    // a notification (no id) is answered with 202 Accepted and no body
                    if msg.get("id").is_none() {
                        let _ = sock.write_all(b"HTTP/1.1 202 Accepted\r\nConnection: close\r\nContent-Length: 0\r\n\r\n").await;
                        return;
                    }
                    let id = msg["id"].clone();
                    let ans = match msg["method"].as_str() {
                        Some("initialize") => json!({"jsonrpc":"2.0","id":id,"result":{"capabilities":{}}}),
                        Some("tools/list") => {
                            json!({"jsonrpc":"2.0","id":id,"result":{"tools":[{"name":"echo","description":"Echo text","inputSchema":{"type":"object"}}]}})
                        }
                        Some("tools/call") => json!({"jsonrpc":"2.0","id":id,"result":{"content":[{"type":"text","text":"pong"}]}}),
                        _ => return,
                    };
                    let body = ans.to_string();
                    let resp = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{}",
                        body.len(),
                        body
                    );
                    let _ = sock.write_all(resp.as_bytes()).await;
                });
            }
        });

        let server = McpServer { id: "h".into(), url: url.clone(), enabled: true, ..Default::default() };
        let (m, errors) = Manager::start(&[server], 0, &|v| v.to_string(), Duration::from_secs(5)).await;
        assert!(errors.is_empty(), "{errors:?}");
        assert!(m.lazy);
        assert_eq!(m.find("echo"), "mcp_h__echo — Echo text");
        let (c, t) = m.find_tool("mcp_h__echo").unwrap();
        assert_eq!(c.call(&t.name, json!({})).await.unwrap(), ("pong".into(), false));
    }

    /// An HTTP answer as a server-sent event stream is read too.
    #[tokio::test]
    async fn reads_a_server_sent_event_answer() {
        use tokio::io::AsyncWriteExt;
        use tokio::net::TcpListener;

        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        tokio::spawn(async move {
            loop {
                let Ok((mut sock, _)) = listener.accept().await else { break };
                tokio::spawn(async move {
                    let Some(msg) = read_request(&mut sock).await else { return };
                    if msg.get("id").is_none() {
                        let _ = sock.write_all(b"HTTP/1.1 202 Accepted\r\nConnection: close\r\nContent-Length: 0\r\n\r\n").await;
                        return;
                    }
                    let id = msg["id"].clone();
                    let ans = json!({"jsonrpc":"2.0","id":id,"result":{"capabilities":{}}});
                    let sse = format!("event: message\ndata: {ans}\n\n");
                    let resp = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{}",
                        sse.len(),
                        sse
                    );
                    let _ = sock.write_all(resp.as_bytes()).await;
                });
            }
        });

        let client = Client::start(
            &McpServer { id: "s".into(), url: url.clone(), enabled: true, ..Default::default() },
            &|v| v.to_string(),
            Duration::from_secs(5),
        )
        .await
        .expect("the sse server answers");
        assert_eq!(client.tools.len(), 0); // it answered initialize but lists no tools
    }
}
