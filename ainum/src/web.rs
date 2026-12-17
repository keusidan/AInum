//! `ainum web`: the browser version of the app, served on this computer.
//!
//! The files are the release `web-v<version>` of this launcher's own version (`AInum-v<version>-web.zip`,
//! checked against its `.sha256`), kept in the data folder; `--dir` serves a folder instead. They are served
//! on `127.0.0.1` only, together with a few endpoints under `/__ainum/` that only the page opened from the
//! printed address can use (it carries a token in `?t=`, kept in the data folder so the address stays the same):
//!
//! * `GET /__ainum/info`: that this is `ainum web`, and its version
//! * `GET /__ainum/cli/settings`, `PUT /__ainum/cli/settings`: the command line's settings file, which the
//!   app shares with the command line as the desktop app does
//! * `GET /__ainum/cli/keys`: the ids of the providers the command line has a key for (never a key)
//! * `/__ainum/rpc`: a WebSocket carrying the messages of `ainum app-server` (the command line's settings,
//!   keys and conversations, and the turns it runs), except that no key is given out. The turns are the
//!   server's: every socket shares them, and a socket that closes interrupts the turns it started. A
//!   browser cannot add a header to a WebSocket, so this one takes the token as `?t=` and its `Origin`
//!   must be this server.
//! * `/__ainum/fetch`: sends the request to the address in `X-Ainum-Url` and gives back the answer as it
//!   streams. A browser page may not read most other sites (CORS); this lets it. When the request has no
//!   `Authorization` and the address is under a provider's `base_url`, the command line's key for that
//!   provider is added here, so the key never reaches the browser.
//!
//! The `Host` of every request must be this server's own (`127.0.0.1:<port>` or `localhost:<port>`), so a
//! web site cannot reach it under a name of its own (DNS rebinding).

use std::ffi::OsString;
use std::io::{Cursor, Read};
use std::path::{Component, Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use anyhow::{Context, Result, anyhow, bail};
use axum::Router;
use axum::body::Body;
use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
use axum::extract::{Request, State};
use axum::http::{HeaderMap, HeaderName, HeaderValue, Method, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{any, get};
use clap::Parser;
use futures_util::TryStreamExt;

/// The port when none is given. Fixed, because the browser keeps the app's data (the conversations) per
/// address: another port would show an empty app.
pub const DEFAULT_PORT: u16 = 37511;

/// The largest request body passed on (an image or a file in a chat request can be large).
const MAX_REQUEST_BODY: usize = 64 * 1024 * 1024;

/// The largest settings file accepted.
const MAX_SETTINGS: usize = 1024 * 1024;

/// The largest message (and frame) taken on the app-server WebSocket. A session text can be as long
/// as an append takes (32 MiB), and as a JSON string in a message its quotes and backslashes are
/// escaped, so there is room for it to grow to four times its size.
const MAX_RPC_MESSAGE: usize = 4 * arce::session_files::MAX_APPEND;

/// The largest release archive downloaded.
const MAX_ZIP: usize = 200 * 1024 * 1024;

/// The largest file taken out of the archive.
const MAX_FILE: u64 = 64 * 1024 * 1024;

const TOKEN_HEADER: &str = "x-ainum-token";
const URL_HEADER: &str = "x-ainum-url";

/// AInum in the browser, served on this computer.
#[derive(Parser, Debug)]
#[command(name = "ainum web", version = crate::VERSION)]
struct Args {
    /// Port on 127.0.0.1. The app's data is kept per address, so keep the same port.
    #[arg(long, default_value_t = DEFAULT_PORT)]
    port: u16,
    /// Serve this folder (a `flutter build web` output) instead of the release files.
    #[arg(long)]
    dir: Option<PathBuf>,
    /// Do not open the browser; only print the address.
    #[arg(long)]
    no_open: bool,
}

pub async fn run(args: &[OsString]) -> i32 {
    let mut argv = vec![OsString::from("ainum web")];
    argv.extend(args.iter().cloned());
    let args = match Args::try_parse_from(argv) {
        Ok(a) => a,
        Err(e) => {
            let _ = e.print();
            return if e.use_stderr() { 2 } else { 0 };
        }
    };
    match serve(args).await {
        Ok(()) => 0,
        Err(e) => {
            eprintln!("✕ {e:#}");
            1
        }
    }
}

struct Shared {
    root: PathBuf,
    token: String,
    port: u16,
    paths: arce::settings::Paths,
    client: reqwest::Client,
    /// the conversations the app-server runs, shared by every WebSocket
    turns: Arc<arce::turns::Registry>,
}

async fn serve(args: Args) -> Result<()> {
    let paths = arce::settings::Paths::detect();
    let root = match &args.dir {
        Some(dir) => {
            if !dir.join("index.html").is_file() {
                bail!("{} has no index.html (give the folder that `flutter build web` made)", dir.display());
            }
            dir.clone()
        }
        None => release_files(&paths.data_dir.join("web")).await?,
    };
    let token = load_token(&paths.data_dir.join("web-token"))?;
    let listener = tokio::net::TcpListener::bind(("127.0.0.1", args.port))
        .await
        .with_context(|| format!("cannot listen on 127.0.0.1:{} (in use? try --port)", args.port))?;
    let port = listener.local_addr()?.port();
    let client = arce_base::http::client_builder()
        .user_agent(format!("ainum/{}", crate::VERSION))
        .connect_timeout(Duration::from_secs(30))
        .build()?;
    let turns = arce::turns::Registry::new(paths.clone());
    let shared = Arc::new(Shared { root, token, port, paths, client, turns });
    let address = format!("http://127.0.0.1:{port}/?t={}", shared.token);
    println!("AInum in the browser: {address}");
    println!("  files: {}", shared.root.display());
    println!("  keys stay here: the page asks this program, which adds them. Stop with Ctrl-C.");
    if !args.no_open {
        open_browser(&address);
    }
    let app = Router::new()
        .route("/__ainum/info", get(info))
        .route("/__ainum/cli/settings", get(get_settings).put(put_settings))
        .route("/__ainum/cli/keys", get(keys))
        .route("/__ainum/rpc", get(rpc))
        .route("/__ainum/fetch", any(fetch))
        .fallback(get(file))
        .layer(axum::middleware::from_fn_with_state(shared.clone(), guard))
        .with_state(shared);
    axum::serve(listener, app)
        .with_graceful_shutdown(async {
            let _ = tokio::signal::ctrl_c().await;
        })
        .await?;
    Ok(())
}

// ---------------------------------------------------------------- the release files

/// The folder with this version's files, downloaded and checked the first time.
async fn release_files(base: &Path) -> Result<PathBuf> {
    let version = crate::VERSION;
    let dir = base.join(version);
    if dir.join(".complete").is_file() && dir.join("index.html").is_file() {
        return Ok(dir);
    }
    let repo = crate::update::repo()?;
    let tag = format!("web-v{version}");
    let asset = format!("AInum-v{version}-web.zip");
    let sum_asset = format!("{asset}.sha256");
    let client = crate::update::client()?;
    println!("Downloading the browser version: {asset} ({repo}, {tag})");
    let zip = crate::update::get_bytes(&client, &crate::update::download_url(&repo, &tag, &asset), MAX_ZIP, "application/octet-stream")
        .await
        .with_context(|| format!("{tag} may not be published yet; `--dir` serves a folder you built"))?;
    let sums =
        crate::update::get_bytes(&client, &crate::update::download_url(&repo, &tag, &sum_asset), 4096, "application/octet-stream").await?;
    let expected = crate::update::parse_checksum(&String::from_utf8_lossy(&sums), &asset).map_err(|e| anyhow!(e))?;
    crate::update::verify(&zip, &expected).map_err(|e| anyhow!(e))?;
    println!("SHA-256 verified: {expected}");
    std::fs::create_dir_all(base)?;
    let temp = base.join(format!(".{version}.{}.tmp", std::process::id()));
    if temp.exists() {
        std::fs::remove_dir_all(&temp)?;
    }
    unpack(&zip, &temp)?;
    if !temp.join("index.html").is_file() {
        let _ = std::fs::remove_dir_all(&temp);
        bail!("{asset} has no index.html at its top");
    }
    std::fs::write(temp.join(".complete"), expected)?;
    if dir.exists() {
        std::fs::remove_dir_all(&dir)?;
    }
    std::fs::rename(&temp, &dir)?;
    Ok(dir)
}

/// Writes the files of `zip` under `into`. An entry whose name would leave the folder is refused, links
/// are not made, and no file may be larger than [`MAX_FILE`].
pub fn unpack(zip: &[u8], into: &Path) -> Result<()> {
    let mut archive = zip::ZipArchive::new(Cursor::new(zip)).context("reading the zip archive")?;
    std::fs::create_dir_all(into)?;
    for i in 0..archive.len() {
        let mut entry = archive.by_index(i)?;
        let Some(name) = entry.enclosed_name() else {
            bail!("the archive has an entry outside its folder: {}", entry.name());
        };
        if entry.is_symlink() {
            bail!("the archive has a link: {}", entry.name());
        }
        let target = into.join(&name);
        if entry.is_dir() {
            std::fs::create_dir_all(&target)?;
            continue;
        }
        if let Some(parent) = target.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let mut data = Vec::new();
        entry.by_ref().take(MAX_FILE + 1).read_to_end(&mut data)?;
        if data.len() as u64 > MAX_FILE {
            bail!("{} is larger than {MAX_FILE} bytes", entry.name());
        }
        std::fs::write(&target, data)?;
    }
    Ok(())
}

// ---------------------------------------------------------------- the token

/// The token kept in `file`, made the first time (32 random bytes, hex).
fn load_token(file: &Path) -> Result<String> {
    if let Ok(text) = std::fs::read_to_string(file) {
        let t = text.trim();
        if t.len() == 64 && t.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Ok(t.to_string());
        }
    }
    let token: String = arce_base::collab::crypto::random_bytes::<32>().iter().map(|b| format!("{b:02x}")).collect();
    if let Some(dir) = file.parent() {
        std::fs::create_dir_all(dir)?;
    }
    write_private(file, &token).with_context(|| format!("saving {}", file.display()))?;
    Ok(token)
}

fn write_private(file: &Path, text: &str) -> std::io::Result<()> {
    #[cfg(unix)]
    {
        use std::io::Write;
        use std::os::unix::fs::OpenOptionsExt;
        let mut f = std::fs::OpenOptions::new().write(true).create(true).truncate(true).mode(0o600).open(file)?;
        f.write_all(text.as_bytes())
    }
    #[cfg(not(unix))]
    {
        std::fs::write(file, text)
    }
}

/// Compares in time that does not depend on where the two differ.
fn same(a: &str, b: &str) -> bool {
    a.len() == b.len() && a.bytes().zip(b.bytes()).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

// ---------------------------------------------------------------- checks

/// Whether `host` (the request's `Host`) names this server.
pub fn host_allowed(host: Option<&str>, port: u16) -> bool {
    host.is_some_and(|h| h == format!("127.0.0.1:{port}") || h == format!("localhost:{port}"))
}

/// Whether `origin` (a WebSocket request's `Origin`) is a page of this server.
pub fn origin_allowed(origin: Option<&str>, port: u16) -> bool {
    origin.is_some_and(|o| o == format!("http://127.0.0.1:{port}") || o == format!("http://localhost:{port}"))
}

/// The value of `t` in a query.
fn query_token(query: Option<&str>) -> Option<String> {
    query?.split('&').find_map(|pair| pair.strip_prefix("t=")).map(str::to_string)
}

async fn guard(State(s): State<Arc<Shared>>, req: Request, next: axum::middleware::Next) -> Response {
    let host = req.headers().get(header::HOST).and_then(|v| v.to_str().ok());
    if !host_allowed(host, s.port) {
        return (StatusCode::FORBIDDEN, "wrong host").into_response();
    }
    if req.uri().path().starts_with("/__ainum/") {
        let token = if req.uri().path() == "/__ainum/rpc" {
            let origin = req.headers().get(header::ORIGIN).and_then(|v| v.to_str().ok());
            if !origin_allowed(origin, s.port) {
                return (StatusCode::FORBIDDEN, "wrong origin").into_response();
            }
            query_token(req.uri().query()).unwrap_or_default()
        } else {
            req.headers().get(TOKEN_HEADER).and_then(|v| v.to_str().ok()).unwrap_or("").to_string()
        };
        if !same(&token, &s.token) {
            return (StatusCode::UNAUTHORIZED, "no token").into_response();
        }
    }
    next.run(req).await
}

// ---------------------------------------------------------------- the endpoints

/// The messages of `ainum app-server` over a WebSocket, with the settings, keys and sessions of this
/// command line. Each socket is one client with its own [arce::app_server::Handler], so what it last saw
/// (and so what its notifications announce) starts with the socket; the conversations that run are
/// the server's, shared by every socket. `secrets/get` is refused here.
async fn rpc(State(s): State<Arc<Shared>>, ws: WebSocketUpgrade) -> Response {
    let handler = arce::app_server::Handler::with(s.paths.clone(), false);
    let turns = s.turns.clone();
    ws.max_message_size(MAX_RPC_MESSAGE).max_frame_size(MAX_RPC_MESSAGE).on_upgrade(move |socket| rpc_session(socket, turns, handler))
}

async fn rpc_session(mut socket: WebSocket, turns: Arc<arce::turns::Registry>, handler: arce::app_server::Handler) {
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel::<String>();
    let connection = arce::app_server::Connection::new(turns, handler, tx);
    let mut tick = tokio::time::interval(arce::app_server::WATCH_EVERY);
    'socket: loop {
        tokio::select! {
            message = socket.recv() => {
                let text = match message {
                    Some(Ok(Message::Text(t))) => t.to_string(),
                    Some(Ok(Message::Close(_))) | None | Some(Err(_)) => break 'socket,
                    Some(Ok(_)) => continue,
                };
                connection.receive(text).await;
            }
            Some(out) = rx.recv() => {
                if socket.send(Message::Text(out.into())).await.is_err() {
                    break 'socket;
                }
            }
            _ = tick.tick() => {
                for note in connection.changes().await {
                    if socket.send(Message::Text(note.to_string().into())).await.is_err() {
                        break 'socket;
                    }
                }
            }
        }
    }
    // the socket's turns are interrupted; the conversations stay with the server
    connection.close();
}

async fn info() -> Response {
    axum::Json(serde_json::json!({ "app": "ainum", "version": crate::VERSION })).into_response()
}

/// The file's text and a stamp that changes when the file does (its time and size).
async fn get_settings(State(s): State<Arc<Shared>>) -> Response {
    let file = s.paths.settings_file();
    match std::fs::metadata(&file) {
        Err(_) => axum::Json(serde_json::json!({ "path": file.display().to_string(), "text": null, "stamp": null })).into_response(),
        Ok(meta) => match std::fs::read_to_string(&file) {
            Ok(text) => {
                axum::Json(serde_json::json!({ "path": file.display().to_string(), "text": text, "stamp": stamp(&meta) })).into_response()
            }
            Err(e) => (StatusCode::INTERNAL_SERVER_ERROR, format!("cannot read {}: {e}", file.display())).into_response(),
        },
    }
}

fn write_settings(file: &Path, text: &str) -> std::io::Result<std::fs::Metadata> {
    if let Some(dir) = file.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let temp = file.with_extension(format!("toml.{}.tmp", std::process::id()));
    std::fs::write(&temp, text)?;
    if let Err(e) = std::fs::rename(&temp, file) {
        let _ = std::fs::remove_file(&temp);
        return Err(e);
    }
    std::fs::metadata(file)
}

fn stamp(meta: &std::fs::Metadata) -> String {
    let modified = meta.modified().ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map_or(0, |d| d.as_nanos());
    format!("{modified}:{}", meta.len())
}

/// Replaces the file in one step (a temporary file renamed over it), as the desktop app does.
async fn put_settings(State(s): State<Arc<Shared>>, body: Body) -> Response {
    let Ok(bytes) = axum::body::to_bytes(body, MAX_SETTINGS).await else {
        return (StatusCode::PAYLOAD_TOO_LARGE, "too large").into_response();
    };
    let Ok(text) = String::from_utf8(bytes.to_vec()) else {
        return (StatusCode::BAD_REQUEST, "not UTF-8").into_response();
    };
    if let Err(e) = toml::from_str::<toml::Table>(&text) {
        return (StatusCode::BAD_REQUEST, format!("not TOML: {e}")).into_response();
    }
    let file = s.paths.settings_file();
    // the file keeps its comments and layout where the values did not change
    let current = std::fs::read_to_string(&file).ok();
    let text = match arce::settings_text::rewrite_text(current.as_deref(), &text) {
        Ok(t) => t,
        Err(e) => return (StatusCode::BAD_REQUEST, format!("{e:#}")).into_response(),
    };
    let result = write_settings(&file, &text);
    match result {
        Ok(meta) => axum::Json(serde_json::json!({ "stamp": stamp(&meta) })).into_response(),
        Err(e) => (StatusCode::INTERNAL_SERVER_ERROR, format!("cannot write {}: {e}", file.display())).into_response(),
    }
}

/// The providers of the command line, as `ainum` itself reads them here (its settings, the project's when trusted).
fn providers(s: &Shared) -> Vec<arce_base::provider::ProviderConfig> {
    let cwd = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
    arce::settings::load(&s.paths, &cwd).map(|l| l.settings.providers).unwrap_or_default()
}

/// The key of `p` as the command line finds it: its environment variable, else the key store.
fn key_of(store: &arce::secrets::SecretStore, p: &arce_base::provider::ProviderConfig) -> Option<String> {
    if !p.api_key_env.is_empty()
        && let Ok(v) = std::env::var(&p.api_key_env)
        && !v.is_empty()
    {
        return Some(v);
    }
    store.value(&p.id).filter(|v| !v.is_empty())
}

async fn keys(State(s): State<Arc<Shared>>) -> Response {
    let store = arce::secrets::SecretStore::load(s.paths.secrets_file());
    let ids: Vec<String> = providers(&s).into_iter().filter(|p| key_of(&store, p).is_some()).map(|p| p.id).collect();
    axum::Json(serde_json::json!({ "ids": ids })).into_response()
}

/// Whether `url` is `base` or under it (`base/…` or `base?…`); a trailing `/` of `base` is ignored.
pub fn under_base(url: &str, base: &str) -> bool {
    let base = base.trim_end_matches('/');
    if base.is_empty() {
        return false;
    }
    url == base || url.strip_prefix(base).is_some_and(|rest| rest.starts_with('/') || rest.starts_with('?'))
}

/// Request headers that are not passed on: the connection's own, the browser's about the page, and ours.
pub fn drop_request_header(name: &str) -> bool {
    matches!(
        name,
        "host"
            | "origin"
            | "referer"
            | "cookie"
            | "connection"
            | "keep-alive"
            | "proxy-authorization"
            | "proxy-connection"
            | "te"
            | "trailer"
            | "transfer-encoding"
            | "upgrade"
            | "content-length"
            | "accept-encoding"
    ) || name.starts_with("sec-")
        || name.starts_with("x-ainum-")
}

/// Answer headers that are not passed back.
pub fn drop_response_header(name: &str) -> bool {
    matches!(
        name,
        "connection" | "keep-alive" | "transfer-encoding" | "trailer" | "upgrade" | "content-length" | "set-cookie" | "set-cookie2"
    ) || name.starts_with("access-control-")
}

async fn fetch(State(s): State<Arc<Shared>>, req: Request) -> Response {
    match forward(&s, req).await {
        Ok(r) => r,
        Err(e) => (StatusCode::BAD_GATEWAY, format!("{e:#}")).into_response(),
    }
}

async fn forward(s: &Shared, req: Request) -> Result<Response> {
    let (parts, body) = req.into_parts();
    let target = parts.headers.get(URL_HEADER).and_then(|v| v.to_str().ok()).ok_or_else(|| anyhow!("no {URL_HEADER}"))?;
    let url = reqwest::Url::parse(target).with_context(|| format!("not an address: {target}"))?;
    if url.scheme() != "http" && url.scheme() != "https" {
        bail!("only http and https addresses: {target}");
    }
    let body =
        axum::body::to_bytes(body, MAX_REQUEST_BODY).await.map_err(|_| anyhow!("the request is larger than {MAX_REQUEST_BODY} bytes"))?;
    let method = reqwest::Method::from_bytes(parts.method.as_str().as_bytes())?;
    let mut headers = reqwest::header::HeaderMap::new();
    for (name, value) in &parts.headers {
        if drop_request_header(name.as_str()) {
            continue;
        }
        if let (Ok(n), Ok(v)) =
            (reqwest::header::HeaderName::from_bytes(name.as_str().as_bytes()), reqwest::header::HeaderValue::from_bytes(value.as_bytes()))
        {
            headers.append(n, v);
        }
    }
    if !headers.contains_key(reqwest::header::AUTHORIZATION) {
        let store = arce::secrets::SecretStore::load(s.paths.secrets_file());
        let text = url.as_str();
        if let Some(key) = providers(s).iter().filter(|p| under_base(text, &p.base_url)).find_map(|p| key_of(&store, p))
            && let Ok(v) = reqwest::header::HeaderValue::from_str(&format!("Bearer {key}"))
        {
            let mut v = v;
            v.set_sensitive(true);
            headers.insert(reqwest::header::AUTHORIZATION, v);
        }
    }
    let mut upstream = s.client.request(method, url).headers(headers);
    if parts.method != Method::GET && parts.method != Method::HEAD {
        upstream = upstream.body(body);
    }
    let resp = upstream.send().await?;
    let mut out = HeaderMap::new();
    for (name, value) in resp.headers() {
        if drop_response_header(name.as_str()) {
            continue;
        }
        if let (Ok(n), Ok(v)) = (HeaderName::from_bytes(name.as_str().as_bytes()), HeaderValue::from_bytes(value.as_bytes())) {
            out.append(n, v);
        }
    }
    let status = StatusCode::from_u16(resp.status().as_u16())?;
    let stream = resp.bytes_stream().map_err(std::io::Error::other);
    let mut response = Response::new(Body::from_stream(stream));
    *response.status_mut() = status;
    *response.headers_mut() = out;
    response.headers_mut().insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    Ok(response)
}

// ---------------------------------------------------------------- the files

/// The file under `root` for the request path, or None when the path leaves the folder.
pub fn file_for(root: &Path, path: &str) -> Option<PathBuf> {
    let path = path.split(['?', '#']).next().unwrap_or("");
    let rel = path.trim_start_matches('/');
    let rel = if rel.is_empty() || rel.ends_with('/') { format!("{rel}index.html") } else { rel.to_string() };
    let decoded = percent_decode(&rel)?;
    let p = Path::new(&decoded);
    if !p.components().all(|c| matches!(c, Component::Normal(_))) {
        return None;
    }
    Some(root.join(p))
}

fn percent_decode(s: &str) -> Option<String> {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' {
            let hex = std::str::from_utf8(bytes.get(i + 1..i + 3)?).ok()?;
            out.push(u8::from_str_radix(hex, 16).ok()?);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    let text = String::from_utf8(out).ok()?;
    (!text.contains('\0') && !text.contains('\\')).then_some(text)
}

pub fn content_type(path: &Path) -> &'static str {
    match path.extension().and_then(|e| e.to_str()).unwrap_or("").to_ascii_lowercase().as_str() {
        "html" => "text/html; charset=utf-8",
        "js" | "mjs" => "text/javascript; charset=utf-8",
        "json" => "application/json",
        "wasm" => "application/wasm",
        "css" => "text/css; charset=utf-8",
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "svg" => "image/svg+xml",
        "ico" => "image/x-icon",
        "otf" => "font/otf",
        "ttf" => "font/ttf",
        "woff2" => "font/woff2",
        "txt" => "text/plain; charset=utf-8",
        _ => "application/octet-stream",
    }
}

async fn file(State(s): State<Arc<Shared>>, uri: axum::http::Uri) -> Response {
    let Some(path) = file_for(&s.root, uri.path()) else {
        return StatusCode::NOT_FOUND.into_response();
    };
    match tokio::fs::read(&path).await {
        Ok(data) => {
            let mut r = Response::new(Body::from(data));
            let h = r.headers_mut();
            h.insert(header::CONTENT_TYPE, HeaderValue::from_static(content_type(&path)));
            // the page loads the newest files after an update; the files themselves change only with a version
            h.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-cache"));
            h.insert(HeaderName::from_static("x-content-type-options"), HeaderValue::from_static("nosniff"));
            h.insert(HeaderName::from_static("referrer-policy"), HeaderValue::from_static("no-referrer"));
            r
        }
        Err(_) => StatusCode::NOT_FOUND.into_response(),
    }
}

// ---------------------------------------------------------------- the browser

fn open_browser(address: &str) {
    let mut cmd = if cfg!(target_os = "macos") {
        let mut c = std::process::Command::new("open");
        c.arg(address);
        c
    } else if cfg!(windows) {
        let mut c = std::process::Command::new("cmd");
        c.args(["/C", "start", "", address]);
        c
    } else {
        let mut c = std::process::Command::new("xdg-open");
        c.arg(address);
        c
    };
    cmd.stdin(std::process::Stdio::null()).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null());
    if cmd.spawn().is_err() {
        println!("  (could not open a browser: open the address yourself)");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_this_servers_own_host_is_accepted() {
        assert!(host_allowed(Some("127.0.0.1:37511"), 37511));
        assert!(host_allowed(Some("localhost:37511"), 37511));
        assert!(!host_allowed(Some("127.0.0.1:1"), 37511));
        assert!(!host_allowed(Some("evil.example:37511"), 37511));
        assert!(!host_allowed(Some("127.0.0.1"), 37511));
        assert!(!host_allowed(None, 37511));
        assert!(origin_allowed(Some("http://127.0.0.1:37511"), 37511));
        assert!(origin_allowed(Some("http://localhost:37511"), 37511));
        assert!(!origin_allowed(Some("http://evil.example"), 37511));
        assert!(!origin_allowed(Some("http://127.0.0.1:37511.evil.example"), 37511));
        assert!(!origin_allowed(None, 37511));
        assert_eq!(query_token(Some("a=1&t=abc")), Some("abc".to_string()));
        assert_eq!(query_token(Some("a=1")), None);
    }

    #[test]
    fn a_key_goes_only_under_its_providers_address() {
        assert!(under_base("https://api.openai.com/v1/chat/completions", "https://api.openai.com/v1"));
        assert!(under_base("https://api.openai.com/v1/chat/completions", "https://api.openai.com/v1/"));
        assert!(under_base("https://api.openai.com/v1", "https://api.openai.com/v1"));
        assert!(under_base("https://api.openai.com/v1?x=1", "https://api.openai.com/v1"));
        assert!(!under_base("https://api.openai.com/v10/models", "https://api.openai.com/v1"));
        assert!(!under_base("https://api.openai.com.evil.test/v1/models", "https://api.openai.com"));
        assert!(!under_base("https://evil.test/?u=https://api.openai.com/v1", "https://api.openai.com/v1"));
        assert!(!under_base("https://x.test/a", ""));
    }

    #[test]
    fn the_browsers_own_headers_are_not_passed_on() {
        for h in
            ["host", "origin", "referer", "cookie", "sec-fetch-mode", "x-ainum-token", "x-ainum-url", "content-length", "accept-encoding"]
        {
            assert!(drop_request_header(h), "{h}");
        }
        for h in ["authorization", "content-type", "accept", "anthropic-version", "x-goog-api-key"] {
            assert!(!drop_request_header(h), "{h}");
        }
        assert!(drop_response_header("set-cookie"));
        assert!(drop_response_header("access-control-allow-origin"));
        assert!(!drop_response_header("content-type"));
    }

    #[test]
    fn paths_stay_in_the_folder() {
        let root = Path::new("/srv/web");
        assert_eq!(file_for(root, "/"), Some(root.join("index.html")));
        assert_eq!(file_for(root, "/main.dart.js"), Some(root.join("main.dart.js")));
        assert_eq!(file_for(root, "/assets/fonts/x%20y.otf"), Some(root.join("assets/fonts/x y.otf")));
        assert_eq!(file_for(root, "/icons/"), Some(root.join("icons/index.html")));
        assert_eq!(file_for(root, "/../secret"), None);
        assert_eq!(file_for(root, "/a/%2e%2e/%2e%2e/secret"), None);
        assert_eq!(file_for(root, "/a%5c..%5csecret"), None);
        assert_eq!(file_for(root, "/a%00"), None);
        assert_eq!(file_for(root, "/a%zz"), None);
    }

    #[test]
    fn content_types() {
        assert_eq!(content_type(Path::new("a/sqlite3.wasm")), "application/wasm");
        assert_eq!(content_type(Path::new("main.dart.js")), "text/javascript; charset=utf-8");
        assert_eq!(content_type(Path::new("index.html")), "text/html; charset=utf-8");
        assert_eq!(content_type(Path::new("x.unknown")), "application/octet-stream");
    }

    #[test]
    fn tokens_compare_whole() {
        assert!(same("abc", "abc"));
        assert!(!same("abc", "abd"));
        assert!(!same("abc", "ab"));
        assert!(!same("", "a"));
    }

    #[test]
    fn the_token_is_kept_and_made_once() {
        let tmp = tempfile::tempdir().unwrap();
        let file = tmp.path().join("d/web-token");
        let a = load_token(&file).unwrap();
        assert_eq!(a.len(), 64);
        assert_eq!(load_token(&file).unwrap(), a);
        std::fs::write(&file, "short").unwrap();
        let b = load_token(&file).unwrap();
        assert_ne!(b, a);
        assert_eq!(b.len(), 64);
    }

    fn zip_of(entries: &[(&str, &[u8])]) -> Vec<u8> {
        use std::io::Write;
        let mut w = zip::ZipWriter::new(Cursor::new(Vec::new()));
        for (name, data) in entries {
            w.start_file(*name, zip::write::SimpleFileOptions::default()).unwrap();
            w.write_all(data).unwrap();
        }
        w.finish().unwrap().into_inner()
    }

    #[test]
    fn unpacking_writes_only_inside_the_folder() {
        let tmp = tempfile::tempdir().unwrap();
        let ok = zip_of(&[("index.html", b"<html>"), ("assets/a.js", b"x")]);
        unpack(&ok, &tmp.path().join("ok")).unwrap();
        assert_eq!(std::fs::read(tmp.path().join("ok/assets/a.js")).unwrap(), b"x");
        let bad = zip_of(&[("../evil", b"x")]);
        assert!(unpack(&bad, &tmp.path().join("bad")).is_err());
        assert!(!tmp.path().join("evil").exists());
    }
}
