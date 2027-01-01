//! `ainum update`: replace this program, and the installed GUI app (`gui_update.rs`), with the latest
//! release from GitHub Releases. `ainum cli update` and `ainum gui update` do one of them.
//!
//! The release is `ainum-v<version>` of this repository. Its assets are named
//! `ainum-v<version>-<os>-<arch>.tar.gz` (`.zip` on Windows) with a `<asset>.sha256` next to each.
//! The archive is downloaded into memory, its SHA-256 is checked against that file, and only then is
//! the `ainum` binary taken out of it and put in place of the running one (and of the `arce` copy
//! next to it, if there is one). `--check` only reports; nothing is downloaded or written.
//!
//! Nothing here runs in the tests against the network: they cover the version comparison, the asset
//! names, the checksum, the archive reading and the file replacement.

use std::cmp::Ordering;
use std::ffi::OsString;
use std::fmt;
use std::io::{Cursor, Read, Write};
use std::path::{Path, PathBuf};
use std::time::Duration;

use anyhow::{Context, Result, anyhow, bail};
use serde::Deserialize;
use sha2::{Digest, Sha256};

pub const DEFAULT_REPO: &str = "keusidan/AInum";
pub const TAG_PREFIX: &str = "ainum-v";
/// The release list is read at most this many pages (100 releases each) looking for `ainum-v*`.
const MAX_PAGES: usize = 5;
/// Largest archive accepted.
const MAX_ARCHIVE: usize = 200 * 1024 * 1024;
/// Largest binary taken out of an archive.
const MAX_BINARY: usize = 400 * 1024 * 1024;

// ---------------------------------------------------------------- versions

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Version {
    pub major: u64,
    pub minor: u64,
    pub patch: u64,
}

impl Version {
    /// `1.2.3` or `v1.2.3`. Anything else (`1.2`, `1.2.3-beta`, `1.2.x`, ` 1.2.3`) is refused.
    pub fn parse(text: &str) -> Option<Version> {
        let text = text.strip_prefix('v').unwrap_or(text);
        let mut parts = text.split('.');
        let mut next = || -> Option<u64> {
            let p = parts.next()?;
            if p.is_empty() || !p.bytes().all(|b| b.is_ascii_digit()) {
                return None;
            }
            p.parse().ok()
        };
        let v = Version { major: next()?, minor: next()?, patch: next()? };
        if parts.next().is_some() {
            return None;
        }
        Some(v)
    }
}

impl fmt::Display for Version {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}.{}.{}", self.major, self.minor, self.patch)
    }
}

/// `ainum-v0.2.0` -> 0.2.0 (other tags, like `v1.12.0` or `linux-v1.12.0`, are not AInum's).
pub fn tag_version(tag: &str) -> Option<Version> {
    Version::parse(tag.strip_prefix(TAG_PREFIX)?)
}

// ---------------------------------------------------------------- releases

#[derive(Debug, Clone, Deserialize)]
pub struct Asset {
    pub name: String,
}

#[derive(Debug, Clone, Deserialize)]
pub struct Release {
    pub tag_name: String,
    #[serde(default)]
    pub draft: bool,
    #[serde(default)]
    pub prerelease: bool,
    #[serde(default)]
    pub assets: Vec<Asset>,
}

impl Release {
    pub fn has_asset(&self, name: &str) -> bool {
        self.assets.iter().any(|a| a.name == name)
    }
}

/// The newest published `ainum-v*` release. "Newest" is by version, not by date.
pub fn latest_release(list: &[Release]) -> Option<(Version, &Release)> {
    list.iter().filter(|r| !r.draft && !r.prerelease).filter_map(|r| Some((tag_version(&r.tag_name)?, r))).max_by_key(|(v, _)| *v)
}

/// The published release of exactly this version.
pub fn release_for(list: &[Release], version: Version) -> Option<&Release> {
    list.iter().filter(|r| !r.draft && !r.prerelease).find(|r| tag_version(&r.tag_name) == Some(version))
}

// ---------------------------------------------------------------- asset names

/// `os` and `arch` as in `std::env::consts` (`linux`, `macos`, `windows`; `x86_64`, `aarch64`).
/// Returns the OS and architecture words used in the asset name, or why there is none.
pub fn platform(os: &str, arch: &str) -> Result<(&'static str, &'static str), String> {
    let os_word = match os {
        "linux" => "linux",
        "macos" => "macos",
        "windows" => "windows",
        other => return Err(format!("this OS ({other}) has no AInum release")),
    };
    let arch_word = match arch {
        "x86_64" => "x86_64",
        "aarch64" => "aarch64",
        other => return Err(format!("this architecture ({other}) has no AInum release")),
    };
    // the release has no Windows on ARM
    if os_word == "windows" && arch_word != "x86_64" {
        return Err(format!("no AInum release for {os} {arch}"));
    }
    Ok((os_word, arch_word))
}

/// `ainum-v0.1.0-linux-x86_64.tar.gz`, `ainum-v0.1.0-windows-x86_64.zip`.
pub fn asset_name(version: Version, os: &str, arch: &str) -> Result<String, String> {
    let (os_word, arch_word) = platform(os, arch)?;
    let ext = if os_word == "windows" { "zip" } else { "tar.gz" };
    Ok(format!("ainum-v{version}-{os_word}-{arch_word}.{ext}"))
}

/// The program's file name inside the archive and on disk.
pub fn binary_name(os: &str) -> &'static str {
    if os == "windows" { "ainum.exe" } else { "ainum" }
}

// ---------------------------------------------------------------- checksum

pub fn sha256_hex(data: &[u8]) -> String {
    let digest = Sha256::digest(data);
    digest.iter().map(|b| format!("{b:02x}")).collect()
}

/// Reads the hash out of a `.sha256` file: `<64 hex>  <name>` (the `sha256sum` format, with or
/// without the `*` of binary mode) or just the 64 hex digits. If the line names a file, it must be
/// `asset`, so a checksum file of another asset cannot be used for this one.
pub fn parse_checksum(text: &str, asset: &str) -> Result<String, String> {
    for line in text.lines().map(str::trim).filter(|l| !l.is_empty()) {
        let mut it = line.splitn(2, char::is_whitespace);
        let hash = it.next().unwrap_or("");
        let name = it.next().map(|n| n.trim().trim_start_matches('*'));
        if hash.len() != 64 || !hash.bytes().all(|b| b.is_ascii_hexdigit()) {
            continue;
        }
        match name {
            None | Some("") => return Ok(hash.to_ascii_lowercase()),
            Some(n) if n == asset => return Ok(hash.to_ascii_lowercase()),
            Some(_) => continue,
        }
    }
    Err(format!("the checksum file has no SHA-256 for {asset}"))
}

pub fn verify(data: &[u8], expected_hex: &str) -> Result<(), String> {
    let actual = sha256_hex(data);
    if actual.eq_ignore_ascii_case(expected_hex) {
        Ok(())
    } else {
        Err(format!("SHA-256 does not match (expected {expected_hex}, got {actual})"))
    }
}

// ---------------------------------------------------------------- archives

fn read_capped(mut r: impl Read, limit: usize) -> Result<Vec<u8>> {
    let mut buf = Vec::new();
    r.by_ref().take(limit as u64 + 1).read_to_end(&mut buf)?;
    if buf.len() > limit {
        bail!("a file in the archive is larger than {limit} bytes");
    }
    Ok(buf)
}

/// The file called `bin_name` (at any depth) from a `.tar.gz` or `.zip`, chosen by `asset`'s ending.
/// Only the file name of an entry is looked at, nothing is ever written where an entry says.
pub fn extract_binary(archive: &[u8], asset: &str, bin_name: &str) -> Result<Vec<u8>> {
    if asset.ends_with(".tar.gz") {
        let mut tar = tar::Archive::new(flate2::read::GzDecoder::new(Cursor::new(archive)));
        for entry in tar.entries().context("reading the tar archive")? {
            let entry = entry?;
            if !entry.header().entry_type().is_file() {
                continue;
            }
            let is_it = entry.path()?.file_name().is_some_and(|n| n == bin_name);
            if is_it {
                return read_capped(entry, MAX_BINARY);
            }
        }
    } else if asset.ends_with(".zip") {
        let mut zip = zip::ZipArchive::new(Cursor::new(archive)).context("reading the zip archive")?;
        for i in 0..zip.len() {
            let file = zip.by_index(i)?;
            if !file.is_file() {
                continue;
            }
            let is_it = file.enclosed_name().and_then(|p| p.file_name().map(|n| n == bin_name)).unwrap_or(false);
            if is_it {
                return read_capped(file, MAX_BINARY);
            }
        }
    } else {
        bail!("unknown archive type: {asset}");
    }
    bail!("{asset} has no file named {bin_name}")
}

// ---------------------------------------------------------------- replacing files

/// A `target/debug` or `target/release` build is a developer's, not an installation.
pub fn is_dev_build(path: &Path) -> bool {
    let parts: Vec<_> = path.components().map(|c| c.as_os_str().to_string_lossy().into_owned()).collect();
    parts.windows(2).any(|w| w[0] == "target" && (w[1] == "debug" || w[1] == "release"))
        || parts.windows(3).any(|w| w[0] == "target" && (w[2] == "debug" || w[2] == "release"))
}

fn temp_sibling(target: &Path) -> PathBuf {
    let stem = target.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_else(|| "ainum".into());
    let ext = target.extension().map(|e| format!(".{}", e.to_string_lossy())).unwrap_or_default();
    target.with_file_name(format!("{stem}.new-{}{ext}", std::process::id()))
}

/// Writes `data` next to `target` as an executable file and returns its path.
pub fn write_temp(target: &Path, data: &[u8]) -> Result<PathBuf> {
    let tmp = temp_sibling(target);
    let mut f = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&tmp)
        .with_context(|| format!("cannot write {} (no permission to the folder?)", tmp.display()))?;
    f.write_all(data)?;
    f.sync_all()?;
    drop(f);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o755))?;
    }
    Ok(tmp)
}

/// Puts the finished temp file in place of `target`. Unix renames over it (a running program keeps its
/// old file). Windows cannot overwrite a running .exe but can rename it, so the old file is moved to
/// `<name>.old` first and put back if the new one cannot be moved in.
pub fn install_temp(tmp: &Path, target: &Path) -> Result<()> {
    #[cfg(unix)]
    {
        std::fs::rename(tmp, target).map_err(|e| {
            let _ = std::fs::remove_file(tmp);
            anyhow!("cannot replace {}: {e}", target.display())
        })
    }
    #[cfg(not(unix))]
    {
        let old = target.with_extension("old");
        let _ = std::fs::remove_file(&old);
        let had_old = target.exists();
        if had_old {
            std::fs::rename(target, &old).map_err(|e| {
                let _ = std::fs::remove_file(tmp);
                anyhow!("cannot move {} out of the way: {e}", target.display())
            })?;
        }
        if let Err(e) = std::fs::rename(tmp, target) {
            if had_old {
                let _ = std::fs::rename(&old, target);
            }
            let _ = std::fs::remove_file(tmp);
            return Err(anyhow!("cannot replace {}: {e}", target.display()));
        }
        let _ = std::fs::remove_file(&old); // fails while it is still running; the next update removes it
        Ok(())
    }
}

/// `data` becomes the content of `target`.
pub fn replace_binary(target: &Path, data: &[u8]) -> Result<()> {
    let tmp = write_temp(target, data)?;
    install_temp(&tmp, target)
}

// ---------------------------------------------------------------- command line

#[derive(Debug, Default, PartialEq, Eq)]
pub struct Options {
    pub check: bool,
    pub force: bool,
    pub version: Option<Version>,
    pub help: bool,
}

pub fn parse_args(args: &[OsString]) -> Result<Options, String> {
    let mut o = Options::default();
    let mut it = args.iter();
    while let Some(arg) = it.next() {
        let arg = arg.to_str().ok_or_else(|| "arguments must be text".to_string())?;
        match arg {
            "--check" => o.check = true,
            "--force" => o.force = true,
            "-h" | "--help" => o.help = true,
            "--version" => {
                let v = it.next().and_then(|v| v.to_str()).ok_or("--version needs a version like 0.2.0")?;
                o.version = Some(Version::parse(v).ok_or_else(|| format!("'{v}' is not a version like 0.2.0"))?);
            }
            other => {
                if let Some(v) = other.strip_prefix("--version=") {
                    o.version = Some(Version::parse(v).ok_or_else(|| format!("'{v}' is not a version like 0.2.0"))?);
                } else {
                    return Err(format!("unknown option: {other}"));
                }
            }
        }
    }
    Ok(o)
}

/// What one `update` command replaces.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Scope {
    /// `ainum update`: the command line and the installed GUI app, to the same version
    Both,
    /// `ainum cli update`: the command line only
    Cli,
    /// `ainum gui update`: the GUI app only (with the command line inside it)
    Gui,
}

pub fn usage(scope: Scope) -> String {
    let (line, what) = match scope {
        Scope::Both => (
            "ainum update",
            "Updates this program and the installed GUI app to the latest release, so both are the same version.\n  `ainum cli update` and `ainum gui update` update only one of them.",
        ),
        Scope::Cli => ("ainum cli update", "Updates only this program (the command line)."),
        Scope::Gui => ("ainum gui update", "Updates only the installed GUI app (with the command line that ships inside it)."),
    };
    format!(
        "Usage: {line} [--check] [--version X.Y.Z] [--force]

  {what}

  --check          Only check for a newer version (no download, nothing replaced)
  --version X.Y.Z  Switch to that version (older versions work too)
  --force          Reinstall even if it is the current version
  Set AINUM_REPO=owner/name to change the repository to fetch from."
    )
}

/// The repository whose releases are read: `AINUM_REPO` or [`DEFAULT_REPO`].
pub fn repo() -> Result<String> {
    let repo = std::env::var("AINUM_REPO").ok().filter(|v| !v.is_empty()).unwrap_or_else(|| DEFAULT_REPO.to_string());
    let ok = repo.split_once('/').is_some_and(|(o, n)| {
        let valid = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'));
        valid(o) && valid(n)
    });
    if !ok {
        bail!("AINUM_REPO must look like owner/name, not '{repo}'");
    }
    Ok(repo)
}

// ---------------------------------------------------------------- inside an app release

/// What `ainum update` says instead of replacing itself when it ships inside an app release: the
/// app and its CLI are one release, so the app's own update brings the matching CLI.
pub fn bundled_message(bundle: &crate::gui::Bundle, os: crate::gui::Os) -> String {
    use crate::gui::{Bundle, Os};
    let (where_, how) = match bundle {
        Bundle::Android => (
            "inside the Android app".to_string(),
            "Update the app (its Update menu, or install the newer APK from the release page).".to_string(),
        ),
        Bundle::Desktop(found) => {
            let tag = match os {
                Os::Linux => " (tags starting with `linux-v`)",
                Os::Mac => " (tags starting with `macos-v`)",
                Os::Windows => " (tags starting with `windows-v`)",
                Os::Other => "",
            };
            (
                format!("inside the app at {}", found.path.display()),
                format!("Update the app from its own Update menu, or download the newer app release{tag}."),
            )
        }
    };
    format!("This ainum ships {where_} and is updated together with it; it does not replace itself.\n{how}\n  {}", crate::gui::RELEASES_URL)
}

// ---------------------------------------------------------------- network (never used by the tests)

pub(crate) fn client() -> Result<reqwest::Client> {
    // GitHub (api.github.com / github.com) is an unmanaged external service that does not yet
    // negotiate ML-KEM over HTTPS; offer X25519MLKEM768 first with TLS 1.3 classical fallback.
    Ok(arce_base::http::client_builder_unmanaged_fallback()
        .user_agent(format!("ainum/{}", crate::VERSION))
        .connect_timeout(Duration::from_secs(15))
        .timeout(Duration::from_secs(300))
        .build()?)
}

pub(crate) async fn get_bytes(client: &reqwest::Client, url: &str, limit: usize, accept: &str) -> Result<Vec<u8>> {
    let mut resp = client.get(url).header(reqwest::header::ACCEPT, accept).send().await.with_context(|| format!("GET {url}"))?;
    if !resp.status().is_success() {
        bail!("GET {url}: {}", resp.status());
    }
    if resp.content_length().is_some_and(|n| n as usize > limit) {
        bail!("{url} is larger than {limit} bytes");
    }
    let mut buf = Vec::new();
    while let Some(chunk) = resp.chunk().await.with_context(|| format!("reading {url}"))? {
        if buf.len() + chunk.len() > limit {
            bail!("{url} is larger than {limit} bytes");
        }
        buf.extend_from_slice(&chunk);
    }
    Ok(buf)
}

/// The releases of `repo`, newest created first, read page by page until `ainum-v*` ones are found.
/// The app releases (`linux-v*`, ...) published with them are kept too.
///
/// GitHub answers at most 60 questions an hour from one address without a sign-in. When it refuses one
/// for that (403 or 429), the list is asked for again with the token of the `gh` command line, when
/// `gh` is installed and signed in to github.com. The token only ever goes to api.github.com.
async fn fetch_releases(client: &reqwest::Client, repo: &str) -> Result<Vec<Release>> {
    // a test server never gets a sign-in
    match test_server() {
        Some(base) => fetch_releases_at(client, &base, repo, || None).await,
        None => fetch_releases_at(client, "https://api.github.com", repo, gh_token).await,
    }
}

/// `AINUM_RELEASES_URL`: a server on this computer that answers in GitHub's place, for the end-to-end checks
/// (`ainum/tests/tmux_e2e.rs`). Only a loopback `http://` address is taken, so it cannot send updates elsewhere.
pub(crate) fn test_server() -> Option<String> {
    let v = std::env::var("AINUM_RELEASES_URL").ok()?;
    loopback_base(&v)
}

fn loopback_base(v: &str) -> Option<String> {
    let rest = v.trim().strip_prefix("http://")?;
    let host = rest.split(['/', ':']).next()?;
    (host == "127.0.0.1" || host == "localhost").then(|| v.trim().trim_end_matches('/').to_string())
}

async fn fetch_releases_at(client: &reqwest::Client, api: &str, repo: &str, token: impl Fn() -> Option<String>) -> Result<Vec<Release>> {
    let mut auth: Option<String> = None;
    let mut found: Vec<Release> = Vec::new();
    let mut page = 1;
    while page <= MAX_PAGES {
        let url = format!("{api}/repos/{repo}/releases?per_page=100&page={page}");
        let body = match api_get(client, &url, auth.as_deref()).await? {
            ApiAnswer::Body(b) => b,
            ApiAnswer::Limited(status) => {
                if auth.is_some() {
                    bail!("GET {url}: {status} (GitHub refused it even with the gh sign-in)");
                }
                let Some(t) = token() else {
                    bail!(
                        "GET {url}: {status}\n  GitHub allows 60 questions an hour without a sign-in, and this address has used them. \
                         Try again later, or sign in with `gh auth login` and ainum update will use that sign-in."
                    );
                };
                println!("GitHub's limit without a sign-in was reached; asking again with the gh sign-in");
                auth = Some(t);
                continue;
            }
        };
        let batch: Vec<Release> = serde_json::from_slice(&body).context("the release list is not what GitHub sends")?;
        let n = batch.len();
        found.extend(batch);
        if n < 100 || found.iter().any(|r| r.tag_name.starts_with(TAG_PREFIX)) {
            break;
        }
        page += 1;
    }
    Ok(found)
}

/// What api.github.com answered: the body, or a refusal that a sign-in may lift.
enum ApiAnswer {
    Body(Vec<u8>),
    Limited(reqwest::StatusCode),
}

async fn api_get(client: &reqwest::Client, url: &str, token: Option<&str>) -> Result<ApiAnswer> {
    let mut req = client.get(url).header(reqwest::header::ACCEPT, "application/vnd.github+json");
    if let Some(t) = token {
        req = req.bearer_auth(t);
    }
    let resp = req.send().await.with_context(|| format!("GET {url}"))?;
    let status = resp.status();
    if is_limited(status) {
        return Ok(ApiAnswer::Limited(status));
    }
    if !status.is_success() {
        bail!("GET {url}: {status}");
    }
    let body = resp.bytes().await.with_context(|| format!("reading {url}"))?;
    if body.len() > 8 * 1024 * 1024 {
        bail!("{url} is larger than {} bytes", 8 * 1024 * 1024);
    }
    Ok(ApiAnswer::Body(body.to_vec()))
}

/// A refusal of api.github.com that its limit for questions without a sign-in explains.
fn is_limited(status: reqwest::StatusCode) -> bool {
    status == reqwest::StatusCode::FORBIDDEN || status == reqwest::StatusCode::TOO_MANY_REQUESTS
}

/// The token of the `gh` command line for github.com, when it is installed and signed in. Never printed.
fn gh_token() -> Option<String> {
    let out = std::process::Command::new("gh")
        .args(["auth", "token", "--hostname", "github.com"])
        .stdin(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .output()
        .ok()?;
    parse_gh_token(out.status.success(), &out.stdout)
}

/// The token in what `gh auth token` printed: one line of visible characters, else none.
fn parse_gh_token(ok: bool, stdout: &[u8]) -> Option<String> {
    if !ok {
        return None;
    }
    let text = String::from_utf8(stdout.to_vec()).ok()?;
    let t = text.trim();
    (!t.is_empty() && t.chars().all(|c| c.is_ascii_graphic())).then(|| t.to_string())
}

pub(crate) fn download_url(repo: &str, tag: &str, asset: &str) -> String {
    match test_server() {
        Some(base) => format!("{base}/{repo}/releases/download/{tag}/{asset}"),
        None => format!("https://github.com/{repo}/releases/download/{tag}/{asset}"),
    }
}

// ---------------------------------------------------------------- the command

pub async fn run(args: &[OsString], scope: Scope) -> i32 {
    match run_inner(args, scope).await {
        Ok(()) => 0,
        Err(e) => {
            eprintln!("✕ {e:#}");
            1
        }
    }
}

async fn run_inner(args: &[OsString], scope: Scope) -> Result<()> {
    use crate::gui::Bundle;
    let opts = parse_args(args).map_err(|e| anyhow!("{e}\n{}", usage(scope)))?;
    if opts.help {
        println!("{}", usage(scope));
        return Ok(());
    }
    let os = crate::gui::Os::current();
    let bundle = crate::gui::current_bundle();
    match (&bundle, scope) {
        (Some(Bundle::Android), _) => {
            println!("{}", bundled_message(&Bundle::Android, os));
            return Ok(());
        }
        (Some(b @ Bundle::Desktop(_)), Scope::Cli) => {
            println!("{}\n`ainum gui update` (or `ainum update`) updates the app and this command line together.", bundled_message(b, os));
            return Ok(());
        }
        _ => {}
    }

    let current = Version::parse(crate::VERSION).context("this program's version is not X.Y.Z")?;
    let repo = repo()?;
    let client = client()?;
    println!("Current version: {current}  ({} {}, {repo})", std::env::consts::OS, std::env::consts::ARCH);
    let releases = fetch_releases(&client, &repo).await?;
    let (target, release) = match opts.version {
        Some(v) => (v, release_for(&releases, v).ok_or_else(|| anyhow!("{repo} has no ainum-v{v} release"))?),
        None => latest_release(&releases).ok_or_else(|| anyhow!("{repo} has no ainum-v* release yet"))?,
    };
    println!("Target version:  {target}  ({})", release.tag_name);

    let mut failed = Vec::new();
    match (&bundle, scope) {
        (_, Scope::Gui) => {}
        // the app's own update below brings the command line inside it
        (Some(Bundle::Desktop(_)), _) => println!("This ainum ships inside the GUI app, so it is updated with the app."),
        _ => {
            if let Err(e) = update_cli(&client, &repo, release, target, current, &opts).await {
                if scope == Scope::Cli {
                    return Err(e);
                }
                eprintln!("✕ command line: {e:#}");
                failed.push("the command line");
            }
        }
    }

    if scope != Scope::Cli {
        let found = match &bundle {
            Some(Bundle::Desktop(found)) => Some(found.clone()),
            _ => crate::gui::find_installed(),
        };
        match found {
            None if scope == Scope::Gui => bail!("{}", crate::gui::download_hint(os)),
            None => println!("No installed GUI app was found, so only the command line was checked."),
            Some(found) => {
                if let Err(e) = crate::gui_update::update(&client, &repo, &releases, target, &found, &opts).await {
                    if scope == Scope::Gui {
                        return Err(e);
                    }
                    eprintln!("✕ GUI app: {e:#}");
                    failed.push("the GUI app");
                }
            }
        }
    }
    if !failed.is_empty() {
        bail!("{} could not be updated (see above)", failed.join(" and "));
    }
    Ok(())
}

/// Replaces this program with [release]'s build for this computer.
async fn update_cli(
    client: &reqwest::Client,
    repo: &str,
    release: &Release,
    target: Version,
    current: Version,
    opts: &Options,
) -> Result<()> {
    let os = std::env::consts::OS;
    let asset = asset_name(target, os, std::env::consts::ARCH).map_err(|e| anyhow!(e))?;
    let sum_asset = format!("{asset}.sha256");
    let tag = &release.tag_name;

    let missing: Vec<&str> = [asset.as_str(), sum_asset.as_str()].into_iter().filter(|n| !release.has_asset(n)).collect();
    if !missing.is_empty() {
        bail!("{tag} is missing {} (not published for this OS yet)", missing.join(" and "));
    }

    let relation = target.cmp(&current);
    if relation == Ordering::Equal && !opts.force {
        println!("Command line already up to date");
        return Ok(());
    }
    let what = match relation {
        Ordering::Greater => "A newer version is available",
        Ordering::Equal => "Same version (reinstall with --force)",
        Ordering::Less => "Older than the current version",
    };
    if opts.check {
        println!("{what}: {asset}");
        println!("(nothing downloaded because of --check)");
        return Ok(());
    }
    if relation == Ordering::Less && opts.version.is_none() {
        println!("The current version is newer, so it is left as is");
        return Ok(());
    }

    let exe = std::env::current_exe().context("cannot find this program's own path")?;
    if is_dev_build(&exe) && !opts.force {
        bail!("{} looks like a cargo build and will not be replaced (use --force to install anyway)", exe.display());
    }

    println!("Downloading: {asset}");
    let archive = get_bytes(client, &download_url(repo, tag, &asset), MAX_ARCHIVE, "application/octet-stream").await?;
    let sums = get_bytes(client, &download_url(repo, tag, &sum_asset), 4096, "application/octet-stream").await?;
    let expected = parse_checksum(&String::from_utf8_lossy(&sums), &asset).map_err(|e| anyhow!(e))?;
    verify(&archive, &expected).map_err(|e| anyhow!(e))?;
    println!("SHA-256 verified: {expected}");

    let binary = extract_binary(&archive, &asset, binary_name(os))?;
    install(&exe, &binary, target)?;
    println!("Updated the command line {current} -> {target}: {}", exe.display());
    Ok(())
}

/// Replaces `exe` and the `arce` copy next to it (when it is a plain file; a link follows by itself).
fn install(exe: &Path, binary: &[u8], version: Version) -> Result<()> {
    let tmp = write_temp(exe, binary)?;
    // run it once before it replaces anything: a wrong build must not take the working one away
    let out = std::process::Command::new(&tmp).arg("--version").output();
    let expect = format!("ainum {version}");
    match out {
        Ok(o) if o.status.success() && String::from_utf8_lossy(&o.stdout).trim() == expect => {}
        Ok(o) => {
            let _ = std::fs::remove_file(&tmp);
            bail!("the downloaded file does not report the expected version ({expect}): {}", String::from_utf8_lossy(&o.stdout).trim());
        }
        Err(e) => {
            let _ = std::fs::remove_file(&tmp);
            bail!("cannot run the downloaded file ({e})");
        }
    }
    install_temp(&tmp, exe)?;

    let arce_name = if cfg!(windows) { "arce.exe" } else { "arce" };
    let arce = exe.with_file_name(arce_name);
    if arce != exe && std::fs::symlink_metadata(&arce).is_ok_and(|m| m.is_file()) {
        match replace_binary(&arce, binary) {
            Ok(()) => println!("Also updated {}", arce.display()),
            Err(e) => eprintln!("▲ Could not update {}: {e:#}", arce.display()),
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn v(s: &str) -> Version {
        Version::parse(s).unwrap()
    }

    #[test]
    fn versions_parse_strictly() {
        assert_eq!(Version::parse("1.2.3"), Some(Version { major: 1, minor: 2, patch: 3 }));
        assert_eq!(Version::parse("v0.10.0"), Some(Version { major: 0, minor: 10, patch: 0 }));
        for bad in ["", "1", "1.2", "1.2.3.4", "1.2.3-beta", "1.2.x", " 1.2.3", "1.2.3 ", "+1.2.3", "1..3", "-1.2.3", "vv1.2.3", "1.2.3+4"]
        {
            assert_eq!(Version::parse(bad), None, "{bad:?}");
        }
    }

    #[test]
    fn versions_compare_numerically_not_as_text() {
        assert!(v("0.10.0") > v("0.9.9"));
        assert!(v("1.0.0") > v("0.99.99"));
        assert!(v("0.1.10") > v("0.1.9"));
        assert!(v("0.1.0") == v("v0.1.0"));
        assert_eq!(v("1.2.3").cmp(&v("1.2.3")), Ordering::Equal);
        assert_eq!(v("1.2.3").to_string(), "1.2.3");
        assert!(Version::parse("99999999999999999999.0.0").is_none());
    }

    #[test]
    fn only_ainum_tags_have_an_ainum_version() {
        assert_eq!(tag_version("ainum-v0.2.0"), Some(v("0.2.0")));
        assert_eq!(tag_version("v1.12.0"), None);
        assert_eq!(tag_version("linux-v1.12.0"), None);
        assert_eq!(tag_version("ainum-v0.2"), None);
        assert_eq!(tag_version("ainum-v0.2.0-rc1"), None);
        assert_eq!(tag_version("ainum-0.2.0"), None);
    }

    /// A server that refuses a request without `Authorization: Bearer secret` with 403 and gives the
    /// release list to one with it; it counts the requests that carried the token.
    async fn limited_server() -> (String, std::sync::Arc<std::sync::atomic::AtomicUsize>) {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let with_token = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let counter = with_token.clone();
        tokio::spawn(async move {
            loop {
                let Ok((mut sock, _)) = listener.accept().await else { return };
                let mut buf = vec![0u8; 8192];
                let n = sock.read(&mut buf).await.unwrap_or(0);
                let req = String::from_utf8_lossy(&buf[..n]).to_ascii_lowercase();
                let reply = if req.contains("authorization: bearer secret") {
                    counter.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                    let body = r#"[{"tag_name":"ainum-v9.9.9","assets":[]}]"#;
                    format!("HTTP/1.1 200 OK\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}", body.len())
                } else {
                    "HTTP/1.1 403 Forbidden\r\ncontent-length: 0\r\nconnection: close\r\n\r\n".to_string()
                };
                let _ = sock.write_all(reply.as_bytes()).await;
            }
        });
        (format!("http://{addr}"), with_token)
    }

    #[tokio::test]
    async fn a_refusal_for_the_limit_is_asked_again_with_the_gh_sign_in() {
        let (api, with_token) = limited_server().await;
        let client = reqwest::Client::new();
        let list = fetch_releases_at(&client, &api, "o/r", || Some("secret".to_string())).await.unwrap();
        assert_eq!(list[0].tag_name, "ainum-v9.9.9");
        assert_eq!(with_token.load(std::sync::atomic::Ordering::SeqCst), 1);
        // without a gh sign-in, the error says what the limit is and how to lift it
        let e = fetch_releases_at(&client, &api, "o/r", || None).await.unwrap_err().to_string();
        assert!(e.contains("403") && e.contains("gh auth login"), "{e}");
        // a token that GitHub refuses too is not tried again and again
        let e = fetch_releases_at(&client, &api, "o/r", || Some("wrong".to_string())).await.unwrap_err().to_string();
        assert!(e.contains("even with the gh sign-in"), "{e}");
    }

    #[test]
    fn the_gh_token_is_one_line_of_visible_characters() {
        assert_eq!(parse_gh_token(true, b"gho_abc123\n"), Some("gho_abc123".to_string()));
        assert_eq!(parse_gh_token(false, b"gho_abc123\n"), None);
        assert_eq!(parse_gh_token(true, b"\n"), None);
        assert_eq!(parse_gh_token(true, b"two words\n"), None);
    }

    #[test]
    fn only_403_and_429_are_the_limit() {
        assert!(is_limited(reqwest::StatusCode::FORBIDDEN));
        assert!(is_limited(reqwest::StatusCode::TOO_MANY_REQUESTS));
        assert!(!is_limited(reqwest::StatusCode::NOT_FOUND));
        assert!(!is_limited(reqwest::StatusCode::OK));
    }

    fn release(tag: &str, draft: bool, prerelease: bool) -> Release {
        Release { tag_name: tag.into(), draft, prerelease, assets: vec![] }
    }

    #[test]
    fn latest_is_by_version_and_skips_drafts_prereleases_and_other_tags() {
        let list = vec![
            release("v1.12.0", false, false),
            release("ainum-v0.9.0", false, false),
            release("ainum-v0.10.0", false, false),
            release("ainum-v0.11.0", true, false),
            release("ainum-v0.12.0", false, true),
            release("linux-v2.0.0", false, false),
        ];
        let (ver, r) = latest_release(&list).unwrap();
        assert_eq!(ver, v("0.10.0"));
        assert_eq!(r.tag_name, "ainum-v0.10.0");
        assert!(latest_release(&[release("v1.0.0", false, false)]).is_none());
        assert!(latest_release(&[]).is_none());
        assert_eq!(release_for(&list, v("0.9.0")).unwrap().tag_name, "ainum-v0.9.0");
        assert!(release_for(&list, v("0.11.0")).is_none());
    }

    #[test]
    fn release_list_json_is_read() {
        let json = r#"[{"tag_name":"ainum-v0.1.0","draft":false,"prerelease":false,"name":"x",
            "assets":[{"name":"ainum-v0.1.0-linux-x86_64.tar.gz","size":1,"id":2}]},
            {"tag_name":"v1.0.0","assets":[]}]"#;
        let list: Vec<Release> = serde_json::from_str(json).unwrap();
        assert_eq!(list.len(), 2);
        assert!(list[0].has_asset("ainum-v0.1.0-linux-x86_64.tar.gz"));
        assert!(!list[0].has_asset("ainum-v0.1.0-linux-aarch64.tar.gz"));
    }

    #[test]
    fn asset_names_for_every_supported_platform() {
        let ver = v("0.1.0");
        assert_eq!(asset_name(ver, "linux", "x86_64").unwrap(), "ainum-v0.1.0-linux-x86_64.tar.gz");
        assert_eq!(asset_name(ver, "linux", "aarch64").unwrap(), "ainum-v0.1.0-linux-aarch64.tar.gz");
        assert_eq!(asset_name(ver, "macos", "aarch64").unwrap(), "ainum-v0.1.0-macos-aarch64.tar.gz");
        assert_eq!(asset_name(ver, "macos", "x86_64").unwrap(), "ainum-v0.1.0-macos-x86_64.tar.gz");
        assert_eq!(asset_name(ver, "windows", "x86_64").unwrap(), "ainum-v0.1.0-windows-x86_64.zip");
    }

    #[test]
    fn unsupported_platforms_are_refused() {
        let ver = v("0.1.0");
        assert!(asset_name(ver, "freebsd", "x86_64").is_err());
        assert!(asset_name(ver, "linux", "riscv64").is_err());
        assert!(asset_name(ver, "linux", "x86").is_err());
        assert!(asset_name(ver, "windows", "aarch64").is_err());
        assert!(asset_name(ver, "android", "aarch64").is_err());
    }

    #[test]
    fn current_platform_has_a_name_in_the_ci_matrix() {
        // the machines CI runs on are all supported
        assert!(asset_name(v("0.1.0"), std::env::consts::OS, std::env::consts::ARCH).is_ok());
        assert_eq!(binary_name("windows"), "ainum.exe");
        assert_eq!(binary_name("linux"), "ainum");
    }

    #[test]
    fn sha256_of_known_input() {
        assert_eq!(sha256_hex(b"abc"), "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad");
        assert_eq!(sha256_hex(b""), "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855");
    }

    const ABC: &str = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";

    #[test]
    fn checksum_file_formats() {
        let asset = "ainum-v0.1.0-linux-x86_64.tar.gz";
        assert_eq!(parse_checksum(&format!("{ABC}  {asset}\n"), asset).unwrap(), ABC);
        assert_eq!(parse_checksum(&format!("{ABC} *{asset}"), asset).unwrap(), ABC);
        assert_eq!(parse_checksum(&format!("{}\n", ABC.to_uppercase()), asset).unwrap(), ABC);
        assert_eq!(parse_checksum(&format!("{ABC}\r\n"), asset).unwrap(), ABC);
        // several lines: the one for this asset
        let two = format!("{}  other.tar.gz\n{ABC}  {asset}\n", "0".repeat(64));
        assert_eq!(parse_checksum(&two, asset).unwrap(), ABC);
    }

    #[test]
    fn checksum_of_another_file_or_garbage_is_refused() {
        let asset = "ainum-v0.1.0-linux-x86_64.tar.gz";
        assert!(parse_checksum(&format!("{ABC}  other.tar.gz"), asset).is_err());
        assert!(parse_checksum("", asset).is_err());
        assert!(parse_checksum("not a hash  x", asset).is_err());
        assert!(parse_checksum(&format!("{}  {asset}", &ABC[..63]), asset).is_err());
        assert!(parse_checksum(&format!("{}z  {asset}", &ABC[..63]), asset).is_err());
        assert!(parse_checksum("<html>404</html>", asset).is_err());
    }

    #[test]
    fn verify_accepts_only_the_exact_hash() {
        assert!(verify(b"abc", ABC).is_ok());
        assert!(verify(b"abc", &ABC.to_uppercase()).is_ok());
        assert!(verify(b"abd", ABC).is_err());
        assert!(verify(b"", ABC).is_err());
    }

    fn tar_gz(files: &[(&str, &[u8])]) -> Vec<u8> {
        let gz = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
        let mut b = tar::Builder::new(gz);
        for (name, data) in files {
            let mut h = tar::Header::new_gnu();
            h.set_size(data.len() as u64);
            h.set_mode(0o755);
            h.set_cksum();
            b.append_data(&mut h, name, *data).unwrap();
        }
        b.into_inner().unwrap().finish().unwrap()
    }

    fn zip_of(files: &[(&str, &[u8])]) -> Vec<u8> {
        let mut w = zip::ZipWriter::new(Cursor::new(Vec::new()));
        for (name, data) in files {
            w.start_file(*name, zip::write::SimpleFileOptions::default()).unwrap();
            w.write_all(data).unwrap();
        }
        w.finish().unwrap().into_inner()
    }

    #[test]
    fn binary_is_taken_from_a_tar_gz_with_a_top_folder() {
        let a = tar_gz(&[
            ("ainum-v0.1.0-linux-x86_64/LICENSE", b"mit"),
            ("ainum-v0.1.0-linux-x86_64/ainum", b"BIN"),
            ("ainum-v0.1.0-linux-x86_64/arce", b"BIN"),
        ]);
        assert_eq!(extract_binary(&a, "x.tar.gz", "ainum").unwrap(), b"BIN");
    }

    #[test]
    fn binary_is_taken_from_a_zip() {
        let a = zip_of(&[("ainum-v0.1.0-windows-x86_64/README.md", b"r"), ("ainum-v0.1.0-windows-x86_64/ainum.exe", b"EXE")]);
        assert_eq!(extract_binary(&a, "x.zip", "ainum.exe").unwrap(), b"EXE");
    }

    #[test]
    fn an_archive_without_the_binary_or_of_unknown_type_is_refused() {
        let a = tar_gz(&[("LICENSE", b"mit"), ("not-ainum", b"x")]);
        assert!(extract_binary(&a, "x.tar.gz", "ainum").is_err());
        assert!(extract_binary(b"this is not gzip", "x.tar.gz", "ainum").is_err());
        assert!(extract_binary(b"this is not zip", "x.zip", "ainum.exe").is_err());
        assert!(extract_binary(&a, "x.rar", "ainum").is_err());
        // a directory named like the binary is not the binary
        let d = zip_of(&[("ainum/", b"")]);
        assert!(extract_binary(&d, "x.zip", "ainum").is_err());
    }

    #[test]
    fn dev_builds_are_recognized() {
        assert!(is_dev_build(Path::new("/home/u/AInum/target/debug/ainum")));
        assert!(is_dev_build(Path::new("/home/u/AInum/target/release/ainum")));
        assert!(is_dev_build(Path::new("/home/u/AInum/target/x86_64-unknown-linux-gnu/release/ainum")));
        assert!(!is_dev_build(Path::new("/home/u/.local/bin/ainum")));
        assert!(!is_dev_build(Path::new("/home/u/target/bin/ainum")));
    }

    #[test]
    fn replacing_a_binary_swaps_the_content_and_leaves_no_temp_file() {
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join(binary_name(std::env::consts::OS));
        std::fs::write(&target, b"old").unwrap();
        replace_binary(&target, b"new content").unwrap();
        assert_eq!(std::fs::read(&target).unwrap(), b"new content");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(std::fs::metadata(&target).unwrap().permissions().mode() & 0o777, 0o755);
        }
        let names: Vec<_> = std::fs::read_dir(dir.path()).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().into_owned()).collect();
        assert!(names.iter().all(|n| !n.contains(".new-")), "{names:?}");
    }

    #[test]
    fn replacing_works_when_the_target_does_not_exist_yet() {
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("arce");
        replace_binary(&target, b"x").unwrap();
        assert_eq!(std::fs::read(&target).unwrap(), b"x");
    }

    #[test]
    fn replacing_into_a_missing_folder_fails_cleanly() {
        let dir = tempfile::tempdir().unwrap();
        assert!(replace_binary(&dir.path().join("nope").join("ainum"), b"x").is_err());
    }

    fn args(items: &[&str]) -> Vec<OsString> {
        items.iter().map(OsString::from).collect()
    }

    #[test]
    fn options() {
        assert_eq!(parse_args(&args(&[])).unwrap(), Options::default());
        assert!(parse_args(&args(&["--check"])).unwrap().check);
        assert!(parse_args(&args(&["--force", "--check"])).unwrap().force);
        assert_eq!(parse_args(&args(&["--version", "0.2.0"])).unwrap().version, Some(v("0.2.0")));
        assert_eq!(parse_args(&args(&["--version=0.2.0"])).unwrap().version, Some(v("0.2.0")));
        assert!(parse_args(&args(&["--version"])).is_err());
        assert!(parse_args(&args(&["--version", "latest"])).is_err());
        assert!(parse_args(&args(&["--nope"])).is_err());
        assert!(parse_args(&args(&["-h"])).unwrap().help);
    }

    #[test]
    fn only_a_loopback_test_server_takes_githubs_place() {
        assert_eq!(loopback_base("http://127.0.0.1:8080/").as_deref(), Some("http://127.0.0.1:8080"));
        assert_eq!(loopback_base("http://localhost:1").as_deref(), Some("http://localhost:1"));
        assert_eq!(loopback_base("https://127.0.0.1:1"), None);
        assert_eq!(loopback_base("http://example.com"), None);
        assert_eq!(loopback_base("http://127.0.0.1.example.com"), None);
    }

    #[test]
    fn download_urls_point_at_the_release_assets() {
        assert_eq!(
            download_url("keusidan/AInum", "ainum-v0.1.0", "a.tar.gz"),
            "https://github.com/keusidan/AInum/releases/download/ainum-v0.1.0/a.tar.gz"
        );
    }

    #[test]
    fn inside_an_app_release_the_app_updates_the_cli() {
        use crate::gui::{Bundle, Found, Kind, Os};
        let b = Bundle::Desktop(Found { path: PathBuf::from("/opt/AInum/arce_ai"), kind: Kind::Exe });
        let m = bundled_message(&b, Os::Linux);
        assert!(m.contains("updated together with it"));
        assert!(m.contains("/opt/AInum/arce_ai"));
        assert!(m.contains("linux-v"));
        assert!(m.contains(crate::gui::RELEASES_URL));
        let m = bundled_message(&Bundle::Android, Os::Linux);
        assert!(m.contains("Android app"));
        assert!(!m.contains("linux-v"));
        // the detection itself: a `bin` folder next to the app
        let tmp = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(tmp.path().join("bin")).unwrap();
        std::fs::write(tmp.path().join("arce_ai.exe"), b"x").unwrap();
        let exe = tmp.path().join("bin").join("ainum.exe");
        assert!(matches!(crate::gui::bundle(Os::Windows, &exe, |p| p.exists()), Some(Bundle::Desktop(_))));
        assert_eq!(crate::gui::bundle(Os::Linux, &exe, |p| p.exists()), None);
    }
}
