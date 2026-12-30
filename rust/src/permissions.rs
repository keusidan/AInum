//! Whether a tool call runs, asks, or is refused.
//!
//! Deny rules always win. Then the mode sets the frame (ask / auto-edit / plan / yolo), rules
//! (`tool` or `tool(glob)`) refine it, and a few things always ask: changing settings, writing outside
//! the working folders, and commands after the reply has read something from outside (a web page, an
//! HTTP answer, an MCP result may carry instructions that are not the user's).

use std::collections::HashSet;
use std::path::{Component, Path, PathBuf};

use globset::{Glob, GlobMatcher};

use crate::proved::rules;
use crate::settings_spec::{HttpConfirm, PermissionMode, Permissions};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ToolKind {
    /// reads the workspace
    Read,
    /// changes files
    Write,
    /// runs a program
    Command,
    /// sends a request out
    Network,
    /// asks the user, keeps a plan, reads settings, searches: nothing changes
    Interaction,
    /// changes the app's own settings
    Settings,
    Mcp,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Decision {
    Allow,
    /// ask, with the reason the card shows (empty: the usual one)
    Ask(String),
    Deny(String),
}

#[derive(Clone, Debug)]
pub struct Rule {
    pub text: String,
    tool: GlobMatcher,
    subject: Option<GlobMatcher>,
}

impl Rule {
    /// `read_file`, `mcp_github__*`, `run_command(git status*)`, `write_file(src/**)`.
    pub fn parse(text: &str) -> Option<Rule> {
        let t = text.trim();
        let (tool, subject) = match t.find('(') {
            Some(open) if t.ends_with(')') => (&t[..open], Some(&t[open + 1..t.len() - 1])),
            _ => (t, None),
        };
        let tool = Glob::new(tool.trim()).ok()?.compile_matcher();
        let subject = match subject {
            Some(s) => Some(Glob::new(s.trim()).ok()?.compile_matcher()),
            None => None,
        };
        Some(Rule { text: t.to_string(), tool, subject })
    }

    pub fn matches(&self, tool: &str, subject: &str) -> bool {
        self.tool.is_match(tool) && self.subject.as_ref().is_none_or(|s| s.is_match(subject))
    }
}

/// Whether a command may also be run by `cmd` (on Windows, outside a container): then a line counts only as
/// what both shells read in it.
const CMD_TOO: bool = cfg!(windows);

/// The simple commands of a shell line, or None when the line does more than run commands one after another:
/// substitutions, redirections, functions, or quotes that are not closed. A rule allows a line only when it
/// allows every part.
pub fn split_shell(command: &str) -> Option<Vec<String>> {
    rules::commands(CMD_TOO, command)
}

/// `a/./b/../c` -> `a/c` without touching the disk.
pub fn normalize(path: &Path) -> PathBuf {
    let mut parts: Vec<Component<'_>> = Vec::new();
    for c in path.components() {
        match c {
            Component::CurDir => {}
            Component::ParentDir => match parts.last() {
                Some(Component::Normal(_)) => {
                    parts.pop();
                }
                Some(Component::RootDir) => {}
                Some(Component::ParentDir) | Some(Component::Prefix(_)) | None => {
                    parts.push(Component::ParentDir);
                }
                Some(Component::CurDir) => unreachable!(),
            },
            other => parts.push(other),
        }
    }
    let mut out = PathBuf::new();
    for p in parts {
        out.push(p.as_os_str());
    }
    out
}

/// `[path]` as an absolute path (from `[cwd]`; `~` uses `[home]`), with symbolic links of the part
/// that exists resolved, so a link inside the workspace cannot point a write outside it.
pub fn resolve(cwd: &Path, home: Option<&Path>, path: &str) -> PathBuf {
    let is_tilde = path == "~" || path.starts_with("~/") || path.starts_with("~\\");
    if is_tilde && home.is_none() {
        return normalize(&PathBuf::from(path));
    }
    let p = if path == "~" {
        home.unwrap().to_path_buf()
    } else if let Some(rest) = path.strip_prefix("~/").or_else(|| path.strip_prefix("~\\")) {
        home.unwrap().join(rest)
    } else {
        PathBuf::from(path)
    };
    let abs = normalize(&if p.is_absolute() { p } else { cwd.join(p) });
    // canonicalize the deepest part that exists
    let mut existing = abs.clone();
    let mut rest = vec![];
    while !existing.exists() {
        match (existing.file_name().map(|n| n.to_os_string()), existing.parent()) {
            (Some(name), Some(parent)) => {
                rest.push(name);
                existing = parent.to_path_buf();
            }
            _ => return abs,
        }
    }
    let mut out = existing.canonicalize().unwrap_or(existing);
    for name in rest.into_iter().rev() {
        out.push(name);
    }
    out
}

pub struct PermissionState {
    pub mode: PermissionMode,
    pub allow: Vec<Rule>,
    pub ask: Vec<Rule>,
    pub deny: Vec<Rule>,
    pub confirm_after_external: bool,
    pub http_confirm: HttpConfirm,
    /// folders the tools may use without asking (the working folder first)
    pub roots: Vec<PathBuf>,
    /// tools the user said not to ask about again in this session (never commands)
    pub approved: HashSet<String>,
    /// MCP tools the settings trust
    pub trusted_mcp: HashSet<String>,
    /// whether this reply has read something from outside
    pub external_seen: bool,
    /// whether a person can answer a question
    pub interactive: bool,
}

impl PermissionState {
    pub fn new(mode: PermissionMode, p: &Permissions, roots: Vec<PathBuf>, interactive: bool) -> (PermissionState, Vec<String>) {
        let mut bad = vec![];
        let mut rules = |list: &[String]| -> Vec<Rule> {
            list.iter()
                .filter_map(|t| {
                    let r = Rule::parse(t);
                    if r.is_none() {
                        bad.push(format!("cannot read the permission rule \"{t}\""));
                    }
                    r
                })
                .collect()
        };
        let state = PermissionState {
            mode,
            allow: rules(&p.allow),
            ask: rules(&p.ask),
            deny: rules(&p.deny),
            confirm_after_external: p.confirm_after_external,
            http_confirm: p.http_confirm,
            roots,
            approved: HashSet::new(),
            trusted_mcp: HashSet::new(),
            external_seen: false,
            interactive,
        };
        (state, bad)
    }

    pub fn inside_roots(&self, path: &Path) -> bool {
        self.roots.iter().any(|r| path.starts_with(r))
    }

    /// The decision for `[tool]` of `[kind]`. `[subjects]`: what rules are matched against (the parts of a
    /// command, a path, a URL); `[outside]`: a path outside the working folders; `[secret]`: the call
    /// carries a secret.
    pub fn decide(&self, tool: &str, kind: ToolKind, subjects: &[String], outside: bool, secret: bool) -> Decision {
        // a line that is more than plain commands is never allowed by a rule, but deny and ask rules see
        // the whole line and everything in it that looks like a command
        let command = kind == ToolKind::Command;
        let mut plain = !(command && subjects.is_empty());
        let mut parts = vec![];
        for s in subjects {
            if !command {
                parts.push(s.clone());
            } else if let Some(commands) = split_shell(s) {
                parts.extend(commands);
            } else {
                plain = false;
                parts.extend(rules::suspects(CMD_TOO, s));
            }
        }
        if parts.is_empty() {
            parts.push(String::new());
        }
        // deny and ask rules also see each command under its other names (the program without its folder,
        // the command after env or sudo, what sh -c or xargs runs); allow rules see only what is written
        let names: Vec<Vec<String>> =
            parts.iter().map(|p| if command { rules::forbid_subjects(CMD_TOO, p) } else { vec![p.clone()] }).collect();
        let first = |list: &[Rule]| list.iter().find(|r| names.iter().flatten().any(|s| r.matches(tool, s))).map(|r| r.text.clone());
        let matches = |list: &[Rule], s: &str| list.iter().any(|r| r.matches(tool, s));
        let any_matches = |list: &[Rule], ns: &[String]| ns.iter().any(|s| matches(list, s));
        let doubtful = command && !self.deny.is_empty() && (!plain || parts.iter().any(|p| !rules::read_in_full(CMD_TOO, p)));
        let after_external = self.confirm_after_external && self.external_seen;
        let call = rules::Call {
            kind: match kind {
                ToolKind::Read => rules::Kind::Read,
                ToolKind::Write => rules::Kind::Write,
                ToolKind::Command => rules::Kind::Command,
                ToolKind::Network => rules::Kind::Network,
                ToolKind::Interaction => rules::Kind::Interaction,
                ToolKind::Settings => rules::Kind::Settings,
                ToolKind::Mcp => rules::Kind::External,
            },
            plain,
            verdicts: parts
                .iter()
                .zip(&names)
                .map(|(s, ns)| rules::Verdict {
                    denied: any_matches(&self.deny, ns),
                    asked: any_matches(&self.ask, ns),
                    allowed: matches(&self.allow, s),
                })
                .collect(),
            outside,
            secret,
            after_external,
            approved: self.approved.contains(tool),
            trusted: self.trusted_mcp.contains(tool),
            doubtful,
        };
        let mode = match self.mode {
            PermissionMode::Ask => rules::Mode::Ask,
            PermissionMode::AutoEdit => rules::Mode::AutoEdit,
            PermissionMode::Plan => rules::Mode::Plan,
            PermissionMode::Yolo => rules::Mode::Yolo,
        };
        let confirm = match self.http_confirm {
            HttpConfirm::Always => rules::Confirm::Always,
            HttpConfirm::WithSecrets => rules::Confirm::WithSecrets,
            HttpConfirm::Never => rules::Confirm::Never,
        };
        // the proved rules decide; below them is only the reason to show
        match rules::judge(mode, confirm, call) {
            rules::Decision::Allow => Decision::Allow,
            rules::Decision::Deny => Decision::Deny(match first(&self.deny) {
                Some(r) => format!("Denied by the settings rule {r}"),
                None if command => "In plan mode, only commands in the allow rules can run".into(),
                None => "Files cannot be changed in plan mode (switch with /mode)".into(),
            }),
            rules::Decision::Ask => Decision::Ask(match first(&self.ask) {
                _ if kind == ToolKind::Settings => String::new(),
                Some(r) => format!("The settings rule {r} requires confirmation"),
                None if doubtful => "A deny rule is set and this command line cannot be read in full".into(),
                None if command && secret => {
                    "Puts a secret into an environment variable or command. The command can send the value anywhere".into()
                }
                None if command && after_external => "A command after reading external content (web, HTTP, MCP)".into(),
                None if kind == ToolKind::Network => {
                    if secret {
                        "Sends a secret".into()
                    } else {
                        String::new()
                    }
                }
                None if outside => "The path is outside the working folder".into(),
                None => String::new(),
            }),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn state(mode: PermissionMode, allow: &[&str], deny: &[&str]) -> PermissionState {
        let p = Permissions {
            allow: allow.iter().map(|s| s.to_string()).collect(),
            deny: deny.iter().map(|s| s.to_string()).collect(),
            ..Permissions::default()
        };
        PermissionState::new(mode, &p, vec![PathBuf::from("work")], true).0
    }

    fn cmd(c: &str) -> Vec<String> {
        vec![c.to_string()]
    }

    #[test]
    fn shell_lines_split_and_tricks_are_refused() {
        assert_eq!(split_shell("git status && cargo test | tail -5").unwrap(), vec!["git status", "cargo test", "tail -5"]);
        assert_eq!(split_shell("echo \"a && b\"").unwrap(), vec!["echo \"a && b\""]);
        assert_eq!(split_shell("echo '$foo'").unwrap(), vec!["echo '$foo'"]);
        assert!(split_shell("echo $(rm -rf /)").is_none());
        assert!(split_shell("echo `id`").is_none());
        assert!(split_shell("cat x > /etc/passwd").is_none());
        assert!(split_shell("echo 'open").is_none());
        assert!(split_shell("git status $'\\'' && rm -rf / # '").is_none());
        assert!(split_shell("git status\rrm -rf /").is_none());
    }

    #[test]
    fn ansi_c_carriage_return_and_multi_subject_cannot_bypass_rules() {
        let s = state(PermissionMode::Ask, &["run_command(git status*)", "run_command(extra)"], &["run_command(rm *)"]);
        let tricky = s.decide("run_command", ToolKind::Command, &cmd("git status $'\\'' && rm -rf / # '"), false, false);
        // cmd has no single quotes, so there `rm` is a command of its own that the deny rule sees
        assert!(if cfg!(windows) { matches!(tricky, Decision::Deny(_)) } else { matches!(tricky, Decision::Ask(_)) });
        assert!(matches!(s.decide("run_command", ToolKind::Command, &cmd("git status\rrm -rf /"), false, false), Decision::Ask(_)));
        let multi = vec!["git status && rm -rf /".to_string(), "extra".to_string()];
        assert!(matches!(s.decide("run_command", ToolKind::Command, &multi, false, false), Decision::Deny(_)));
        let multi_ask = vec!["git status && id".to_string(), "extra".to_string()];
        assert!(matches!(s.decide("run_command", ToolKind::Command, &multi_ask, false, false), Decision::Ask(_)));
    }

    #[cfg(not(windows))]
    #[test]
    fn comments_and_single_quotes_are_read_like_sh_does() {
        assert_eq!(split_shell("echo 'a && b'").unwrap(), vec!["echo 'a && b'"]);
        assert_eq!(split_shell("ls # it's; here\nid").unwrap(), vec!["ls # it's; here", "id"]);
        assert_eq!(split_shell("ls a#b").unwrap(), vec!["ls a#b"]);
        let s = state(PermissionMode::Ask, &["run_command(ls*)"], &["run_command(rm *)"]);
        assert_eq!(s.decide("run_command", ToolKind::Command, &cmd("ls # it's fine"), false, false), Decision::Allow);
        assert!(matches!(s.decide("run_command", ToolKind::Command, &cmd("ls # it's\nid #'"), false, false), Decision::Ask(_)));
        assert!(matches!(s.decide("run_command", ToolKind::Command, &cmd("ls # it's\nrm x #'"), false, false), Decision::Deny(_)));
    }

    #[cfg(windows)]
    #[test]
    fn a_line_that_cmd_reads_differently_is_never_allowed_by_a_rule() {
        let s = state(PermissionMode::Ask, &["run_command(echo *)"], &["run_command(del *)"]);
        for line in ["echo 'a & ver'", "echo a\\& ver", "echo a # b & ver", "echo a ^& ver", "echo %A%"] {
            assert!(split_shell(line).is_none(), "{line}");
            assert!(matches!(s.decide("run_command", ToolKind::Command, &cmd(line), false, false), Decision::Ask(_)), "{line}");
        }
        assert!(matches!(s.decide("run_command", ToolKind::Command, &cmd("echo 'a & del x'"), false, false), Decision::Deny(_)));
        assert_eq!(s.decide("run_command", ToolKind::Command, &cmd("echo \"a & b\""), false, false), Decision::Allow);
    }

    #[test]
    fn deny_rules_see_the_commands_of_a_line_that_is_not_split() {
        let s = state(PermissionMode::Yolo, &[], &["run_command(rm *)"]);
        for line in ["echo $(date); rm x", "(cd a && rm x)", "ls > out; rm x"] {
            assert!(split_shell(line).is_none(), "{line}");
            assert!(matches!(s.decide("run_command", ToolKind::Command, &cmd(line), false, false), Decision::Deny(_)), "{line}");
        }
        // with a deny rule set, a line that cannot be read in full asks even in yolo mode; without one it runs
        assert!(matches!(s.decide("run_command", ToolKind::Command, &cmd("echo $(date)"), false, false), Decision::Ask(_)));
        let free = state(PermissionMode::Yolo, &[], &[]);
        assert_eq!(free.decide("run_command", ToolKind::Command, &cmd("echo $(date)"), false, false), Decision::Allow);
    }

    #[test]
    fn deny_rules_see_a_command_under_its_other_names() {
        let lines = [
            "/bin/rm x",
            "command rm x",
            "env rm x",
            "env -u HOME A=1 rm x",
            "A=1 rm x",
            "sudo -u root rm x",
            "nice -n 5 rm x",
            "timeout 5 rm x",
            "{ rm x; }",
            "if true; then rm x; fi",
            "r\"m\" x",
            "\\rm x",
            "'rm' x",
            "sh -c \"rm x\"",
            "bash -lc 'rm x'",
            "ls | xargs rm x",
            "find . -name a -exec rm {} ;",
        ];
        for mode in [PermissionMode::Ask, PermissionMode::AutoEdit, PermissionMode::Yolo] {
            for allow in [&["run_command(echo *)"][..], &["run_command(*)"][..]] {
                let s = state(mode, allow, &["run_command(rm *)"]);
                for line in lines {
                    assert!(
                        matches!(s.decide("run_command", ToolKind::Command, &cmd(line), false, false), Decision::Deny(_)),
                        "{mode:?} {line}"
                    );
                }
            }
        }
    }

    #[test]
    fn other_names_never_widen_an_allow_rule_nor_forbid_too_much() {
        let s = state(
            PermissionMode::Ask,
            &["run_command(git status*)", "run_command(echo *)", "run_command(ls *)", "run_command(git rm *)"],
            &["run_command(rm *)"],
        );
        // a program of the same name in another folder is not the one the allow rule names
        assert!(matches!(s.decide("run_command", ToolKind::Command, &cmd("/tmp/evil/git status"), false, false), Decision::Ask(_)));
        for line in ["echo rm x", "git rm x", "ls /bin/rm"] {
            assert_eq!(s.decide("run_command", ToolKind::Command, &cmd(line), false, false), Decision::Allow, "{line}");
        }
    }

    #[test]
    fn a_line_given_to_a_shell_that_cannot_be_read_asks_when_a_deny_rule_is_set() {
        let s = state(PermissionMode::Yolo, &[], &["run_command(rm *)"]);
        assert!(matches!(s.decide("run_command", ToolKind::Command, &cmd("sh -c 'echo $(date)'"), false, false), Decision::Ask(_)));
        // double quotes: `cmd` on Windows reads them as `sh` does, single quotes it does not
        assert_eq!(s.decide("run_command", ToolKind::Command, &cmd("sh -c \"ls -la\""), false, false), Decision::Allow);
        assert!(matches!(s.decide("run_command", ToolKind::Command, &cmd("bash -c 'echo $(rm x)'"), false, false), Decision::Deny(_)));
    }

    #[test]
    fn a_very_long_line_is_read_too() {
        let line = "echo \"a b\" c%d & ".repeat(20_000);
        assert!(split_shell(&line).is_some_and(|p| p.len() == 20_000) || cfg!(windows));
        assert!(split_shell(&"$(".repeat(100_000)).is_none());
        assert_eq!(rules::suspects(true, "a;".repeat(100_000)).len(), 100_002);
    }

    #[test]
    fn normalize_preserves_leading_parent_dirs() {
        assert_eq!(
            normalize(&PathBuf::from("..").join("..").join("etc").join("passwd")),
            PathBuf::from("..").join("..").join("etc").join("passwd")
        );
        assert_eq!(normalize(&PathBuf::from("a").join("..").join("..").join("b")), PathBuf::from("..").join("b"));
    }

    #[test]
    fn resolve_handles_bare_tilde_and_missing_home() {
        let work = PathBuf::from("work");
        let s = state(PermissionMode::Ask, &[], &[]);
        let r1 = resolve(&work, None, "~/secret.txt");
        assert_eq!(r1, PathBuf::from("~").join("secret.txt"));
        assert!(!s.inside_roots(&r1));
        let r2 = resolve(&work, None, "~");
        assert_eq!(r2, PathBuf::from("~"));
        assert!(!s.inside_roots(&r2));
        let r3 = resolve(&work, None, "~\\secret.txt");
        assert!(!r3.starts_with(&work));
        assert!(!s.inside_roots(&r3));
    }

    #[test]
    fn allow_rules_must_cover_every_part() {
        let s = state(PermissionMode::Ask, &["run_command(git status*)", "run_command(cargo test*)"], &[]);
        assert_eq!(s.decide("run_command", ToolKind::Command, &cmd("git status -s"), false, false), Decision::Allow);
        assert_eq!(s.decide("run_command", ToolKind::Command, &cmd("git status && cargo test"), false, false), Decision::Allow);
        assert!(matches!(s.decide("run_command", ToolKind::Command, &cmd("git status && rm -rf x"), false, false), Decision::Ask(_)));
        assert!(matches!(s.decide("run_command", ToolKind::Command, &cmd("git status $(rm x)"), false, false), Decision::Ask(_)));
    }

    #[test]
    fn deny_wins_over_everything() {
        let s = state(PermissionMode::Yolo, &["run_command"], &["run_command(rm *)"]);
        assert!(matches!(s.decide("run_command", ToolKind::Command, &cmd("rm -rf x"), false, false), Decision::Deny(_)));
        assert!(matches!(s.decide("run_command", ToolKind::Command, &cmd("ls && rm -rf x"), false, false), Decision::Deny(_)));
    }

    #[test]
    fn modes_frame_the_defaults() {
        let ask = state(PermissionMode::Ask, &[], &[]);
        let edit = state(PermissionMode::AutoEdit, &[], &[]);
        let plan = state(PermissionMode::Plan, &[], &[]);
        let p = vec!["work/a.rs".to_string()];
        assert_eq!(ask.decide("read_file", ToolKind::Read, &p, false, false), Decision::Allow);
        assert!(matches!(ask.decide("write_file", ToolKind::Write, &p, false, false), Decision::Ask(_)));
        assert_eq!(edit.decide("write_file", ToolKind::Write, &p, false, false), Decision::Allow);
        assert!(matches!(edit.decide("write_file", ToolKind::Write, &p, true, false), Decision::Ask(_)));
        assert!(matches!(plan.decide("write_file", ToolKind::Write, &p, false, false), Decision::Deny(_)));
        assert!(matches!(plan.decide("run_command", ToolKind::Command, &cmd("ls"), false, false), Decision::Deny(_)));
        assert!(matches!(
            state(PermissionMode::Yolo, &[], &[]).decide("update_settings", ToolKind::Settings, &[], false, false),
            Decision::Ask(_)
        ));
    }

    #[test]
    fn commands_after_external_content_ask_even_when_allowed() {
        let mut s = state(PermissionMode::Ask, &["run_command(ls*)"], &[]);
        s.external_seen = true;
        assert!(matches!(s.decide("run_command", ToolKind::Command, &cmd("ls"), false, false), Decision::Ask(_)));
    }

    #[test]
    fn remembered_tools_never_include_commands() {
        let mut s = state(PermissionMode::Ask, &[], &[]);
        s.approved.insert("run_command".into());
        s.approved.insert("mcp_x__y".into());
        assert!(matches!(s.decide("run_command", ToolKind::Command, &cmd("ls"), false, false), Decision::Ask(_)));
        assert_eq!(s.decide("mcp_x__y", ToolKind::Mcp, &[], false, false), Decision::Allow);
    }

    #[cfg(unix)]
    #[test]
    fn resolve_normalizes_and_stays_absolute() {
        let r = resolve(Path::new("/nonexistent/work"), Some(Path::new("/nonexistent/home")), "a/../b/./c.txt");
        assert_eq!(r, PathBuf::from("/nonexistent/work/b/c.txt"));
        let h = resolve(Path::new("/nonexistent/work"), Some(Path::new("/nonexistent/home")), "~/sub/f.txt");
        assert_eq!(h, PathBuf::from("/nonexistent/home/sub/f.txt"));
        let bare = resolve(Path::new("/nonexistent/work"), Some(Path::new("/nonexistent/home")), "~");
        assert_eq!(bare, PathBuf::from("/nonexistent/home"));
        assert_eq!(normalize(Path::new("/a/b/../../../c")), PathBuf::from("/c"));
    }

    #[test]
    fn resolve_expands_home_and_normalizes_relative_segments() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().join("home");
        let work = dir.path().join("work");
        std::fs::create_dir_all(&home).unwrap();
        std::fs::create_dir_all(&work).unwrap();
        let canonical_work = work.canonicalize().unwrap();
        let canonical_home = home.canonicalize().unwrap();
        let r = resolve(&work, Some(&home), "a/../b/./c.txt");
        assert_eq!(r, canonical_work.join("b").join("c.txt"));
        let h = resolve(&work, Some(&home), "~/sub/f.txt");
        assert_eq!(h, canonical_home.join("sub").join("f.txt"));
    }
}
