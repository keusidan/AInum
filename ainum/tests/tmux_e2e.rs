//! The real program in a real terminal: `ainum` runs inside tmux (its own server socket, a throw-away
//! HOME), keys are sent and the screen is read back. `/update` is taken through to the end against a
//! server on this computer that answers in GitHub's place (`AINUM_RELEASES_URL`): it installs a newer
//! "release" and the session must start again on it. Skipped when tmux is not installed. With
//! `AINUM_SCREENS_DIR` set, every screen read is kept there (`tmux-*.txt`, and `tmux-*.svg` with its
//! colours, which scripts/check.sh turns into PNG).

#![cfg(unix)]

use std::collections::HashMap;
use std::io::{Read, Write};
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};

#[allow(dead_code)]
#[path = "../examples/ansi2svg.rs"]
mod ansi2svg;

fn have_tmux() -> bool {
    Command::new("tmux").arg("-V").output().is_ok_and(|o| o.status.success())
}

/// A tmux server of this test alone, with one session running [program] in [dir].
struct Tmux {
    socket: PathBuf,
}

impl Tmux {
    fn start(home: &Path, dir: &Path, program: &Path, env: &[(&str, String)], args: &[&str]) -> Tmux {
        let socket = home.join("tmux.sock");
        let mut cmd = Command::new("tmux");
        cmd.arg("-S").arg(&socket).args(["-f", "/dev/null", "new-session", "-d", "-s", "t", "-x", "100", "-y", "30", "-c"]).arg(dir);
        for (k, v) in env {
            cmd.args(["-e", &format!("{k}={v}")]);
        }
        cmd.arg(program).args(args);
        let st = cmd.status().expect("tmux");
        assert!(st.success(), "tmux new-session failed");
        Tmux { socket }
    }

    fn tmux(&self, args: &[&str]) -> String {
        let out = Command::new("tmux").arg("-S").arg(&self.socket).args(args).output().expect("tmux");
        String::from_utf8_lossy(&out.stdout).into_owned()
    }

    fn screen(&self) -> String {
        self.tmux(&["capture-pane", "-p", "-t", "t"])
    }

    /// Keeps the screen as `tmux-<name>.txt` and, with its colours, `tmux-<name>.svg` in
    /// `AINUM_SCREENS_DIR`, when it is set.
    fn keep(&self, name: &str) {
        let Some(dir) = std::env::var_os("AINUM_SCREENS_DIR") else { return };
        let dir = PathBuf::from(dir);
        let _ = std::fs::create_dir_all(&dir);
        let _ = std::fs::write(dir.join(format!("tmux-{name}.txt")), self.screen());
        let ansi = self.tmux(&["capture-pane", "-e", "-p", "-t", "t"]);
        let _ = std::fs::write(dir.join(format!("tmux-{name}.svg")), ansi2svg::svg(&ansi2svg::parse(&ansi, 100, 30)));
    }

    fn keys(&self, keys: &[&str]) {
        let mut a = vec!["send-keys", "-t", "t"];
        a.extend_from_slice(keys);
        self.tmux(&a);
    }

    /// Waits until the screen holds [text]; panics with the screen after [secs].
    fn wait_for(&self, text: &str, secs: u64) -> String {
        let end = Instant::now() + Duration::from_secs(secs);
        loop {
            let s = self.screen();
            if s.contains(text) {
                return s;
            }
            if Instant::now() > end {
                panic!("waited {secs}s for {text:?}; the screen:\n{s}");
            }
            std::thread::sleep(Duration::from_millis(150));
        }
    }
}

impl Drop for Tmux {
    fn drop(&mut self) {
        let _ = Command::new("tmux").arg("-S").arg(&self.socket).arg("kill-server").output();
    }
}

/// A copy of the built program in a folder of its own (an update replaces it there, not in target/).
fn setup() -> (tempfile::TempDir, PathBuf, Vec<(&'static str, String)>) {
    let tmp = tempfile::tempdir().unwrap();
    let bin = tmp.path().join("bin");
    std::fs::create_dir_all(&bin).unwrap();
    let program = bin.join("ainum");
    std::fs::copy(env!("CARGO_BIN_EXE_ainum"), &program).unwrap();
    std::fs::create_dir_all(tmp.path().join("work")).unwrap();
    let home = tmp.path().to_string_lossy().into_owned();
    let env = vec![
        ("HOME", home.clone()),
        ("AINUM_HOME", format!("{home}/ainum-home")),
        ("TERM", "xterm-256color".to_string()),
        ("COLORTERM", "truecolor".to_string()),
        ("AINUM_SECRET_BACKEND", "file".to_string()),
        ("PATH", format!("{}:/usr/bin:/bin", bin.display())),
    ];
    (tmp, program, env)
}

#[test]
fn the_full_screen_shows_the_effort_and_ctrl_t_steps_it() {
    if !have_tmux() {
        eprintln!("skipped: tmux is not installed");
        return;
    }
    let (tmp, program, env) = setup();
    let t = Tmux::start(tmp.path(), &tmp.path().join("work"), &program, &env, &[]);
    let s = t.wait_for("Type a message", 20);
    t.keep("start");
    assert!(s.contains("effort high"), "{s}");
    t.keys(&["C-t"]);
    t.wait_for("effort max", 10);
    t.keep("ctrl-t");
    t.keys(&["/effort low", "Enter"]);
    let s = t.wait_for("effort low", 10);
    t.keep("effort-low");
    // the key list of the status line ends on a whole key
    let status = s.lines().rev().find(|l| l.contains("effort low")).unwrap_or_default();
    assert!(!status.trim_end().ends_with('…'), "{status}");
    t.keys(&["C-l"]);
    t.wait_for("Ctrl+S save as default", 10);
    t.keep("model");
    t.keys(&["Escape"]);
}

/// A server that answers in GitHub's place: the release list and the files of one release.
fn serve(files: HashMap<String, Vec<u8>>) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    std::thread::spawn(move || {
        for sock in listener.incoming() {
            let Ok(mut sock) = sock else { continue };
            let mut buf = [0u8; 4096];
            let n = sock.read(&mut buf).unwrap_or(0);
            let req = String::from_utf8_lossy(&buf[..n]);
            let path = req.split_whitespace().nth(1).unwrap_or("/").split('?').next().unwrap_or("/").to_string();
            let (status, body) = match files.get(&path) {
                Some(b) => ("200 OK", b.clone()),
                None => ("404 Not Found", b"not found".to_vec()),
            };
            let head = format!("HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", body.len());
            let _ = sock.write_all(head.as_bytes());
            let _ = sock.write_all(&body);
        }
    });
    base
}

fn tar_gz(name: &str, data: &[u8]) -> Vec<u8> {
    let mut out = vec![];
    {
        let gz = flate2::write::GzEncoder::new(&mut out, flate2::Compression::fast());
        let mut tar = tar::Builder::new(gz);
        let mut h = tar::Header::new_gnu();
        h.set_size(data.len() as u64);
        h.set_mode(0o755);
        h.set_cksum();
        tar.append_data(&mut h, name, data).unwrap();
        tar.into_inner().unwrap().finish().unwrap();
    }
    out
}

fn sha256_hex(data: &[u8]) -> String {
    use sha2::Digest;
    sha2::Sha256::digest(data).iter().map(|b| format!("{b:02x}")).collect()
}

#[test]
fn update_installs_the_new_version_and_the_session_starts_again_on_it() {
    if !have_tmux() {
        eprintln!("skipped: tmux is not installed");
        return;
    }
    let arch = match std::env::consts::ARCH {
        "x86_64" => "x86_64",
        "aarch64" => "aarch64",
        _ => return,
    };
    let os = match std::env::consts::OS {
        "linux" => "linux",
        "macos" => "macos",
        _ => return,
    };
    // the "new version": says its version, and shows how it was started
    let new_program =
        b"#!/bin/sh\nif [ \"$1\" = --version ]; then echo 'ainum 99.0.0'; exit 0; fi\necho \"NEW VERSION STARTED: $*\"\nsleep 60\n";
    let asset = format!("ainum-v99.0.0-{os}-{arch}.tar.gz");
    let archive = tar_gz("ainum", new_program);
    let repo = "keusidan/AInum";
    let releases = serde_json::json!([{
        "tag_name": "ainum-v99.0.0",
        "assets": [{"name": asset}, {"name": format!("{asset}.sha256")}]
    }]);
    let mut files = HashMap::new();
    files.insert(format!("/repos/{repo}/releases"), releases.to_string().into_bytes());
    files.insert(
        format!("/{repo}/releases/download/ainum-v99.0.0/{asset}.sha256"),
        format!("{}  {asset}\n", sha256_hex(&archive)).into_bytes(),
    );
    files.insert(format!("/{repo}/releases/download/ainum-v99.0.0/{asset}"), archive);
    let base = serve(files);

    let (tmp, program, mut env) = setup();
    env.push(("AINUM_RELEASES_URL", base));
    env.push(("AINUM_REPO", repo.to_string()));
    let t = Tmux::start(tmp.path(), &tmp.path().join("work"), &program, &env, &[]);
    t.wait_for("Type a message", 20);
    t.keys(&["/update", "Enter"]);
    t.wait_for("NEW VERSION STARTED", 60);
    t.keep("update-restart");
    // the program file is now the new version
    let v = Command::new(&program).arg("--version").output().unwrap();
    assert_eq!(String::from_utf8_lossy(&v.stdout).trim(), "ainum 99.0.0");
}

#[test]
fn a_mistyped_command_is_refused_and_not_sent() {
    let (tmp, program, env) = setup();
    let out =
        Command::new(&program).arg("updtae").envs(env.iter().map(|(k, v)| (*k, v.as_str()))).current_dir(tmp.path()).output().unwrap();
    assert_eq!(out.status.code(), Some(1));
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(err.contains("Did you mean ainum update?"), "{err}");
}
