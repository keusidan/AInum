//! `arce secrets backend | get --json | set | rm | list` as the app calls them, on a temporary
//! ARCE_HOME with the file backend forced (`ARCE_SECRET_BACKEND=file`), so it passes on machines
//! without an OS key store and never touches the user's.

use std::io::Write;
use std::process::{Command, Stdio};

struct Home {
    dir: tempfile::TempDir,
}

struct Out {
    code: i32,
    stdout: String,
    stderr: String,
}

impl Home {
    fn new() -> Home {
        Home { dir: tempfile::tempdir().unwrap() }
    }

    fn secrets_file(&self) -> std::path::PathBuf {
        self.dir.path().join("home/data/secrets.json")
    }

    fn run(&self, args: &[&str], stdin: Option<&str>) -> Out {
        self.run_env(args, stdin, &[])
    }

    fn run_env(&self, args: &[&str], stdin: Option<&str>, env: &[(&str, &str)]) -> Out {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_arce"));
        cmd.args(args)
            .current_dir(self.dir.path())
            .env("ARCE_HOME", self.dir.path().join("home"))
            .env("ARCE_SECRET_BACKEND", "file")
            .env("NO_COLOR", "1")
            .stdin(if stdin.is_some() { Stdio::piped() } else { Stdio::null() })
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        for (k, v) in env {
            cmd.env(k, v);
        }
        let mut child = cmd.spawn().unwrap();
        if let Some(text) = stdin {
            child.stdin.take().unwrap().write_all(text.as_bytes()).unwrap();
        }
        let out = child.wait_with_output().unwrap();
        Out {
            code: out.status.code().unwrap_or(-1),
            stdout: String::from_utf8_lossy(&out.stdout).into_owned(),
            stderr: String::from_utf8_lossy(&out.stderr).into_owned(),
        }
    }

    fn get(&self, ids: &[&str]) -> serde_json::Value {
        let mut args = vec!["secrets", "get", "--json"];
        args.extend_from_slice(ids);
        let out = self.run(&args, None);
        assert_eq!(out.code, 0, "{}", out.stderr);
        assert_eq!(out.stdout.lines().count(), 1, "one line of JSON: {}", out.stdout);
        serde_json::from_str(out.stdout.trim()).unwrap()
    }
}

#[test]
fn backend_is_file_when_forced() {
    let home = Home::new();
    let out = home.run(&["secrets", "backend"], None);
    assert_eq!(out.code, 0, "{}", out.stderr);
    assert_eq!(out.stdout, "file\n");
}

#[test]
fn set_get_rm_round_trip() {
    let home = Home::new();
    assert_eq!(home.get(&["openai"]), serde_json::json!({}));

    let out = home.run(&["secrets", "set", "openai", "--host", "api.example.com"], Some("sk-test-123\n"));
    assert_eq!(out.code, 0, "{}", out.stderr);
    assert!(!out.stdout.contains("sk-test-123") && !out.stderr.contains("sk-test-123"), "a value is never printed by set");
    let out = home.run(&["secrets", "set", "other"], Some("sk-test-456"));
    assert_eq!(out.code, 0, "{}", out.stderr);

    assert_eq!(home.get(&["openai", "missing", "other"]), serde_json::json!({"openai": "sk-test-123", "other": "sk-test-456"}));

    // with the file backend the value and its hosts are in secrets.json, owner-only
    let file: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(home.secrets_file()).unwrap()).unwrap();
    assert_eq!(file["openai"]["value"], "sk-test-123");
    assert_eq!(file["openai"]["hosts"][0], "api.example.com");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(std::fs::metadata(home.secrets_file()).unwrap().permissions().mode() & 0o777, 0o600);
    }

    let list = home.run(&["secrets", "list"], None);
    assert_eq!(list.code, 0, "{}", list.stderr);
    assert!(list.stdout.contains("value set (file)"), "{}", list.stdout);
    assert!(!list.stdout.contains("sk-test-"), "list never shows values: {}", list.stdout);

    let out = home.run(&["secrets", "rm", "openai"], None);
    assert_eq!(out.code, 0, "{}", out.stderr);
    assert_eq!(home.get(&["openai", "other"]), serde_json::json!({"other": "sk-test-456"}));

    let out = home.run(&["secrets", "rm", "openai"], None);
    assert_ne!(out.code, 0);
    assert!(out.stderr.contains("no secret openai"), "{}", out.stderr);
}

#[test]
fn get_ignores_the_environment_and_needs_json() {
    let home = Home::new();
    let out = home.run_env(&["secrets", "get", "--json", "envonly"], None, &[("ARCE_SECRET_ENVONLY", "sk-test-env")]);
    assert_eq!(out.code, 0, "{}", out.stderr);
    assert_eq!(out.stdout.trim(), "{}");

    let out = home.run(&["secrets", "get", "envonly"], None);
    assert_ne!(out.code, 0);
    assert!(out.stdout.is_empty());
}

#[test]
fn values_already_in_the_file_keep_working() {
    let home = Home::new();
    std::fs::create_dir_all(home.secrets_file().parent().unwrap()).unwrap();
    std::fs::write(home.secrets_file(), r#"{"legacy":{"value":"sk-test-legacy","hosts":["api.example.com"]}}"#).unwrap();
    assert_eq!(home.get(&["legacy"]), serde_json::json!({"legacy": "sk-test-legacy"}));
}

#[test]
fn backend_is_file_under_arce_home_without_the_override() {
    // a separate ARCE_HOME never shares the per-user OS key store
    let home = Home::new();
    let out = home.run_env(&["secrets", "backend"], None, &[("ARCE_SECRET_BACKEND", "")]);
    assert_eq!(out.code, 0, "{}", out.stderr);
    assert_eq!(out.stdout, "file\n");
}
