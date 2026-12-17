//! The full-screen display in a real pseudo terminal: the binary is started on a pty (Python's `pty`
//! module drives it) against the fake OpenAI-compatible server; a message is typed, the answer must
//! appear, and the terminal must be given back (alternate screen left, cursor shown, paste mode off)
//! on Ctrl+C and on SIGTERM. Unix only; skipped when `python3` is not installed.

#![cfg(unix)]
#![allow(dead_code)]

use std::sync::{Arc, Mutex};

use serde_json::{Value, json};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;

/// One scripted answer: an HTTP status and the SSE chunks (`data:` payloads).
#[derive(Clone)]
struct Reply {
    status: u16,
    chunks: Vec<Value>,
}

fn sse(chunks: Vec<Value>) -> Reply {
    Reply { status: 200, chunks }
}

fn text_reply(t: &str) -> Reply {
    sse(vec![
        json!({"choices":[{"delta":{"content": t}}]}),
        json!({"choices":[{"delta":{},"finish_reason":"stop"}],"usage":{"prompt_tokens":10,"completion_tokens":3}}),
    ])
}

fn tool_reply(name: &str, args: Value) -> Reply {
    sse(vec![
        json!({"choices":[{"delta":{"tool_calls":[{"index":0,"id":"call_1","function":{"name":name,"arguments":""}}]}}]}),
        json!({"choices":[{"delta":{"tool_calls":[{"index":0,"function":{"arguments":args.to_string()}}]}}]}),
        json!({"choices":[{"delta":{},"finish_reason":"tool_calls"}]}),
    ])
}

struct Server {
    url: String,
    bodies: Arc<Mutex<Vec<Value>>>,
}

/// Serves [replies] in order (the last one again when they run out).
async fn serve(replies: Vec<Reply>) -> Server {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}/v1", listener.local_addr().unwrap());
    let bodies = Arc::new(Mutex::new(vec![]));
    let seen = bodies.clone();
    tokio::spawn(async move {
        let mut n = 0usize;
        loop {
            let Ok((mut sock, _)) = listener.accept().await else { break };
            let reply = replies[n.min(replies.len() - 1)].clone();
            n += 1;
            let seen = seen.clone();
            tokio::spawn(async move {
                let mut buf = vec![];
                let mut tmp = [0u8; 8192];
                let body_start;
                loop {
                    let k = sock.read(&mut tmp).await.unwrap();
                    buf.extend_from_slice(&tmp[..k]);
                    if let Some(p) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                        body_start = p + 4;
                        break;
                    }
                }
                let head = String::from_utf8_lossy(&buf[..body_start]).to_lowercase();
                let len: usize =
                    head.lines().find_map(|l| l.strip_prefix("content-length:")).map(|v| v.trim().parse().unwrap()).unwrap_or(0);
                while buf.len() < body_start + len {
                    let k = sock.read(&mut tmp).await.unwrap();
                    buf.extend_from_slice(&tmp[..k]);
                }
                let body: Value = serde_json::from_slice(&buf[body_start..body_start + len]).unwrap_or(Value::Null);
                seen.lock().unwrap().push(body);
                let mut out = if reply.status == 200 {
                    "HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\nconnection: close\r\n\r\n".to_string()
                } else {
                    format!(
                        "HTTP/1.1 {} Error\r\ncontent-type: application/json\r\nconnection: close\r\n\r\n{{\"error\":{{\"message\":\"rate limited\"}}}}",
                        reply.status
                    )
                };
                if reply.status == 200 {
                    for c in &reply.chunks {
                        out.push_str(&format!("data: {c}\n\n"));
                    }
                    out.push_str("data: [DONE]\n\n");
                }
                let _ = sock.write_all(out.as_bytes()).await;
                let _ = sock.shutdown().await;
            });
        }
    });
    Server { url, bodies }
}

struct Home {
    dir: tempfile::TempDir,
}

impl Home {
    fn new(settings: &str) -> Home {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join("home/config")).unwrap();
        std::fs::create_dir_all(dir.path().join("work")).unwrap();
        // A model-written title and the agent router each make a request of their
        // own; these tests count the requests, so both stay off.
        let settings = format!("{settings}\n[gui]\nautoTitle = false\naiAgentSelection = false\n");
        std::fs::write(dir.path().join("home/config/settings.toml"), settings).unwrap();
        Home { dir }
    }
    fn work(&self) -> std::path::PathBuf {
        self.dir.path().join("work")
    }
    async fn run(&self, args: &[&str]) -> (i32, String, String) {
        let out = tokio::process::Command::new(env!("CARGO_BIN_EXE_arce"))
            .args(args)
            .current_dir(self.work())
            .env("ARCE_HOME", self.dir.path().join("home"))
            .env("NO_COLOR", "1")
            .stdin(std::process::Stdio::null())
            .output()
            .await
            .unwrap();
        (
            out.status.code().unwrap_or(-1),
            String::from_utf8_lossy(&out.stdout).into_owned(),
            String::from_utf8_lossy(&out.stderr).into_owned(),
        )
    }
}

fn settings_for(url: &str, extra: &str) -> String {
    format!(
        "model = \"fake|m1\"\n{extra}\n[[providers]]\nid = \"fake\"\nbase_url = \"{url}\"\n[[providers.models]]\nid = \"m1\"\ncontext_tokens = 100000\n"
    )
}

const DRIVER: &str = r#"
import fcntl, os, pty, re, select, signal, struct, sys, termios, time

scenario, binary, cwd = sys.argv[1], sys.argv[2], sys.argv[3]
extra = sys.argv[4:]
env = dict(os.environ)
env.update({"TERM": "xterm-256color", "NO_COLOR": "1", "LANG": "C.UTF-8"})
env.pop("COLORTERM", None)

pid, fd = pty.fork()
if pid == 0:
    fcntl.ioctl(0, termios.TIOCSWINSZ, struct.pack("HHHH", 24, 80, 0, 0))
    os.chdir(cwd)
    os.execve(binary, [binary] + extra, env)

buf = b""

def pump(seconds):
    global buf
    end = time.time() + seconds
    while time.time() < end:
        r, _, _ = select.select([fd], [], [], 0.1)
        if r:
            try:
                data = os.read(fd, 65536)
            except OSError:
                return False
            if not data:
                return False
            buf += data
    return True

CSI = re.compile(rb"\x1b\[[0-9;?<>=]*[ -/]*[@-~]|\x1b\][^\x07]*\x07|\x1b[()][A-Z0-9]")

def screen_text():
    return CSI.sub(b"", buf).decode("utf-8", "replace")

def squeezed():
    return re.sub(r"\s+", "", screen_text())

def wait_for(needle, seconds=20):
    end = time.time() + seconds
    while time.time() < end:
        if needle in squeezed():
            return True
        if not pump(0.2):
            break
    return needle in squeezed()

def fail(msg):
    try:
        os.kill(pid, signal.SIGKILL)
    except OSError:
        pass
    sys.stderr.write("FAIL: " + msg + "\n")
    sys.stderr.write(repr(buf[-3000:]) + "\n")
    sys.exit(1)

def finish(seconds=15):
    end = time.time() + seconds
    status = None
    while time.time() < end:
        pump(0.2)
        done, st = os.waitpid(pid, os.WNOHANG)
        if done:
            status = st
            break
    pump(0.5)
    if status is None:
        fail("the program did not exit")
    return os.waitstatus_to_exitcode(status)

def restored():
    t1 = buf.find(b"\x1b[?1049h")
    t2 = buf.rfind(b"\x1b[?1049l")
    if t1 < 0:
        return "the alternate screen was never entered"
    if t2 < t1:
        return "the alternate screen was not left"
    if buf.rfind(b"\x1b[?2004l") < buf.find(b"\x1b[?2004h"):
        return "bracketed paste was not turned off"
    if buf.rfind(b"\x1b[?25h") < t1:
        return "the cursor was not shown again"
    return None

if scenario in ("approve_yes", "approve_no"):
    if not wait_for("Typeamessage"):
        fail("the input box did not appear")
    os.write(fd, "b.txt を作って\r".encode())
    if not wait_for("Confirm:run_command"):
        fail("the approval dialog did not appear")
    if "touch b.txt" not in screen_text():
        fail("the exact command is not shown")
    if scenario == "approve_yes":
        os.write(fd, b"y")
        if not wait_for("終わりました"):
            fail("no answer after yes")
    else:
        os.write(fd, b"n")
        pump(0.5)
        os.write(fd, "先にテスト\r".encode())
        if not wait_for("やめました"):
            fail("no answer after no")
    pump(0.5)
    os.write(fd, b"\x03")
    pump(0.3)
    os.write(fd, b"\x03")
    code = finish()
    if code != 0:
        fail("exit code %r" % code)
    why = restored()
    if why:
        fail(why)
elif scenario == "ctrl_c":
    if not wait_for("Typeamessage"):
        fail("the input box did not appear")
    os.write(fd, "こんにちは、テストです\r".encode())
    if not wait_for("テスト応答です"):
        fail("the answer did not appear")
    if "こんにちは、テストです" not in squeezed():
        fail("the message did not appear")
    pump(0.5)
    os.write(fd, b"\x03")
    pump(0.3)
    os.write(fd, b"\x03")
    code = finish()
    if code != 0:
        fail("exit code %r" % code)
    why = restored()
    if why:
        fail(why)
    after = buf[buf.rfind(b"\x1b[?1049l"):].decode("utf-8", "replace")
    if "Session" not in after:
        fail("the session line was not printed after leaving the screen")
elif scenario == "sigterm":
    if not wait_for("Typeamessage"):
        fail("the input box did not appear")
    os.kill(pid, signal.SIGTERM)
    code = finish()
    why = restored()
    if why:
        fail(why)
elif scenario == "ctrl_d":
    if not wait_for("Typeamessage"):
        fail("the input box did not appear")
    os.write(fd, b"\x04")
    code = finish()
    if code != 0:
        fail("exit code %r" % code)
    why = restored()
    if why:
        fail(why)
elif scenario == "no_tui":
    pump(1.5)
    os.write(fd, b"/exit\r")
    code = finish()
    if code != 0:
        fail("exit code %r" % code)
    if b"\x1b[?1049h" in buf:
        fail("--no-tui must not use the alternate screen")
print("OK")
"#;

fn python() -> Option<std::path::PathBuf> {
    ["python3", "python"].iter().find_map(|name| {
        std::process::Command::new(name)
            .arg("--version")
            .output()
            .ok()
            .filter(|o| o.status.success())
            .map(|_| std::path::PathBuf::from(name))
    })
}

async fn drive(scenario: &str, extra: &[&str]) {
    drive_with(scenario, extra, vec![text_reply("テスト応答です")]).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn approving_a_command_runs_it() {
    let replies = vec![tool_reply("run_command", json!({"command": "touch b.txt"})), text_reply("終わりました。")];
    if let Some((_server, home)) = drive_with("approve_yes", &[], replies).await {
        assert!(home.work().join("b.txt").exists());
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn declining_a_command_tells_the_model_why_and_does_not_run_it() {
    let replies = vec![tool_reply("run_command", json!({"command": "touch b.txt"})), text_reply("やめました。")];
    if let Some((server, home)) = drive_with("approve_no", &[], replies).await {
        assert!(!home.work().join("b.txt").exists());
        let bodies = server.bodies.lock().unwrap().clone();
        let last = bodies[1]["messages"].as_array().unwrap().last().unwrap().clone();
        assert!(last["content"].as_str().unwrap().contains("Reason: 先にテスト"), "{last}");
    }
}

async fn drive_with(scenario: &str, extra: &[&str], replies: Vec<Reply>) -> Option<(Server, Home)> {
    let Some(python) = python() else {
        eprintln!("python3 is not installed: the pty test is skipped");
        return None;
    };
    let server = serve(replies).await;
    let home = Home::new(&settings_for(&server.url, ""));
    let script = home.dir.path().join("drive.py");
    std::fs::write(&script, DRIVER).unwrap();
    let out = tokio::process::Command::new(python)
        .arg("-I")
        .arg(&script)
        .arg(scenario)
        .arg(env!("CARGO_BIN_EXE_arce"))
        .arg(home.work())
        .args(extra)
        .env("ARCE_HOME", home.dir.path().join("home"))
        .stdin(std::process::Stdio::null())
        .output()
        .await
        .unwrap();
    let stdout = String::from_utf8_lossy(&out.stdout);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success() && stdout.contains("OK"), "{scenario}: {stdout}\n{stderr}");
    if scenario == "ctrl_c" {
        // the message really reached the model
        let bodies = server.bodies.lock().unwrap().clone();
        assert_eq!(bodies.len(), 1, "{bodies:?}");
        let last = bodies[0]["messages"].as_array().unwrap().last().unwrap().clone();
        assert!(last["content"].as_str().unwrap().contains("こんにちは、テストです"), "{last}");
    }
    Some((server, home))
}

#[tokio::test(flavor = "multi_thread")]
async fn a_message_is_answered_and_ctrl_c_twice_gives_the_terminal_back() {
    drive("ctrl_c", &[]).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn sigterm_gives_the_terminal_back() {
    drive("sigterm", &[]).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn ctrl_d_on_an_empty_input_leaves() {
    drive("ctrl_d", &[]).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn no_tui_keeps_the_line_display_on_a_terminal() {
    drive("no_tui", &["--no-tui"]).await;
}
