//! "Always": an approval that is saved, so the same call never asks again, in this session or a later one.
//!
//! What is saved is as narrow as the call: a command's own words (each plain command of the line) or a
//! file tool's exact paths become allow rules in `permissions.allow` of the user's settings file, and an
//! MCP tool becomes one of its server's `trusted_tools` when the server is in that file (else an allow
//! rule names the tool). The permissions screen lists what was saved this way and takes it away again.

use std::path::Path;

use anyhow::{Result, bail};
use serde_json::{Value, json};

use crate::permissions::{PermissionState, Rule, ToolKind, split_shell};
use crate::settings;

/// What "always" saves for one call.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Always {
    /// allow rules (`run_command(cargo test)`, `write_file(src/a.rs)`)
    Rules(Vec<String>),
    /// a tool of an MCP server (the name without the `mcp_<id>__` prefix)
    McpTool { server: String, tool: String },
}

impl Always {
    /// The entries as the permissions screen lists them (an MCP tool as its full name).
    pub fn entries(&self) -> Vec<String> {
        match self {
            Always::Rules(r) => r.clone(),
            Always::McpTool { server, tool } => vec![format!("mcp_{server}__{tool}")],
        }
    }
}

/// [text] as a glob that matches only itself.
pub fn escape_glob(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '*' | '?' | '[' | ']' | '{' | '}' | '\\' => {
                out.push('[');
                out.push(c);
                out.push(']');
            }
            _ => out.push(c),
        }
    }
    out
}

/// What "always" would save for a call of [tool], or None when it is not offered: never for a settings
/// change, a call that reaches outside the work folders or carries a secret (those keep asking), nor for a
/// command line that does more than run commands one after another (a rule never allows one).
pub fn for_call(tool: &str, kind: ToolKind, subjects: &[String], outside: bool, secret: bool) -> Option<Always> {
    if outside || secret || matches!(kind, ToolKind::Settings | ToolKind::Interaction) || tool == "delegate" {
        return None;
    }
    if kind == ToolKind::Mcp {
        let (server, name) = tool.strip_prefix("mcp_")?.split_once("__")?;
        return Some(Always::McpTool { server: server.to_string(), tool: name.to_string() });
    }
    let mut rules: Vec<String> = vec![];
    let mut add = |subject: &str| {
        let r = format!("{tool}({})", escape_glob(subject));
        if !rules.contains(&r) {
            rules.push(r);
        }
    };
    if subjects.is_empty() {
        return Some(Always::Rules(vec![tool.to_string()]));
    }
    for s in subjects {
        if kind == ToolKind::Command {
            for part in split_shell(s)? {
                add(&part);
            }
        } else {
            add(s);
        }
    }
    Some(Always::Rules(rules))
}

fn strings(v: Option<&Value>) -> Vec<String> {
    v.and_then(Value::as_array).map(|a| a.iter().filter_map(Value::as_str).map(str::to_string).collect()).unwrap_or_default()
}

/// What the user's settings file ([file]) has saved: its allow rules, and the trusted tools of its MCP
/// servers by their full names.
pub fn listed(file: &Path) -> Vec<String> {
    let Ok(Some(doc)) = settings::read_toml(file) else { return vec![] };
    let mut out = strings(doc.pointer("/permissions/allow"));
    for server in doc.pointer("/mcp/servers").and_then(Value::as_array).into_iter().flatten() {
        let id = server.get("id").and_then(Value::as_str).unwrap_or("");
        for t in strings(server.get("trusted_tools")) {
            out.push(format!("mcp_{id}__{t}"));
        }
    }
    out
}

/// Writes [always] into the user's settings file and the running [perms]; returns what to tell the user.
pub fn save(file: &Path, always: &Always, perms: &mut PermissionState) -> Result<String> {
    let doc = settings::read_toml(file)?.unwrap_or(json!({}));
    match always {
        Always::McpTool { server, tool } => {
            let mut servers = doc.pointer("/mcp/servers").and_then(Value::as_array).cloned().unwrap_or_default();
            perms.trusted_mcp.insert(format!("mcp_{server}__{tool}"));
            if let Some(s) = servers.iter_mut().find(|s| s.get("id").and_then(Value::as_str) == Some(server.as_str())) {
                let mut trusted = strings(s.get("trusted_tools"));
                if !trusted.contains(tool) {
                    trusted.push(tool.clone());
                }
                s["trusted_tools"] = json!(trusted);
                settings::persist(file, "mcp.servers", Value::Array(servers))?;
                return Ok(format!("{tool} of {server} will not ask again (saved in trusted_tools)"));
            }
            // the server is not in the user's own file: an allow rule names the tool
            save_rules(file, &doc, &[format!("mcp_{server}__{tool}")], perms)
        }
        Always::Rules(rules) => save_rules(file, &doc, rules, perms),
    }
}

fn save_rules(file: &Path, doc: &Value, rules: &[String], perms: &mut PermissionState) -> Result<String> {
    let mut allow = strings(doc.pointer("/permissions/allow"));
    for r in rules {
        let Some(rule) = Rule::parse(r) else { bail!("{r} is not a rule") };
        if !allow.contains(r) {
            allow.push(r.clone());
        }
        if !perms.allow.iter().any(|x| x.text == rule.text) {
            perms.allow.push(rule);
        }
    }
    settings::persist(file, "permissions.allow", json!(allow))?;
    Ok(format!("Saved to permissions.allow: {}", rules.join(", ")))
}

/// Takes the saved [entry] (an allow rule, or an MCP tool by its full name) out of the user's settings file
/// and the running [perms]; returns what to tell the user.
pub fn remove(file: &Path, entry: &str, perms: &mut PermissionState) -> Result<String> {
    let doc = settings::read_toml(file)?.unwrap_or(json!({}));
    let mut allow = strings(doc.pointer("/permissions/allow"));
    if allow.iter().any(|r| r == entry) {
        allow.retain(|r| r != entry);
        settings::persist(file, "permissions.allow", json!(allow))?;
        perms.allow.retain(|r| r.text != entry);
        return Ok(format!("Removed {entry} from permissions.allow: it asks again"));
    }
    if let Some((server, tool)) = entry.strip_prefix("mcp_").and_then(|t| t.split_once("__")) {
        let mut servers = doc.pointer("/mcp/servers").and_then(Value::as_array).cloned().unwrap_or_default();
        if let Some(s) = servers.iter_mut().find(|s| s.get("id").and_then(Value::as_str) == Some(server)) {
            let mut trusted = strings(s.get("trusted_tools"));
            if trusted.iter().any(|t| t == tool) {
                trusted.retain(|t| t != tool);
                s["trusted_tools"] = json!(trusted);
                settings::persist(file, "mcp.servers", Value::Array(servers))?;
                perms.trusted_mcp.remove(entry);
                return Ok(format!("{tool} of {server} asks again (removed from trusted_tools)"));
            }
        }
    }
    bail!("{entry} is not saved in the user settings file")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::settings::PermissionMode;
    use crate::settings_spec::Permissions;

    fn perms() -> PermissionState {
        PermissionState::new(PermissionMode::Ask, &Permissions::default(), vec![std::env::temp_dir()], true).0
    }

    #[test]
    fn always_is_as_narrow_as_the_call_and_not_offered_where_it_would_be_unsafe() {
        let cmd = for_call("run_command", ToolKind::Command, &["cargo test && git status".into()], false, false);
        assert_eq!(cmd, Some(Always::Rules(vec!["run_command(cargo test)".into(), "run_command(git status)".into()])));
        assert_eq!(for_call("run_command", ToolKind::Command, &["echo $(whoami)".into()], false, false), None);
        let w = for_call("write_file", ToolKind::Write, &["src/[a].rs".into(), "/p/src/[a].rs".into()], false, false);
        assert_eq!(w, Some(Always::Rules(vec!["write_file(src/[[]a[]].rs)".into(), "write_file(/p/src/[[]a[]].rs)".into()])));
        assert_eq!(
            for_call("mcp_github__create_issue", ToolKind::Mcp, &[], false, false),
            Some(Always::McpTool { server: "github".into(), tool: "create_issue".into() })
        );
        assert_eq!(for_call("write_file", ToolKind::Write, &["/etc/x".into()], true, false), None, "outside");
        assert_eq!(for_call("http_request", ToolKind::Network, &["a.test".into()], false, true), None, "a secret");
        assert_eq!(for_call("update_settings", ToolKind::Settings, &[], false, false), None);
    }

    #[test]
    fn a_saved_rule_allows_exactly_that_call_and_can_be_removed() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("settings.toml");
        std::fs::write(&file, "tone = \"short\"\n[permissions]\nallow = [\"read_file\"]\n").unwrap();
        let mut p = perms();
        let always = for_call("write_file", ToolKind::Write, &["a*.txt".into()], false, false).unwrap();
        let said = save(&file, &always, &mut p).unwrap();
        assert!(said.contains("write_file(a[*].txt)"), "{said}");
        assert_eq!(listed(&file), vec!["read_file", "write_file(a[*].txt)"]);
        assert_eq!(p.decide("write_file", ToolKind::Write, &["a*.txt".into()], false, false), crate::permissions::Decision::Allow);
        assert!(matches!(p.decide("write_file", ToolKind::Write, &["ab.txt".into()], false, false), crate::permissions::Decision::Ask(_)));
        assert!(std::fs::read_to_string(&file).unwrap().contains("tone = \"short\""), "the rest of the file stays");
        remove(&file, "write_file(a[*].txt)", &mut p).unwrap();
        assert_eq!(listed(&file), vec!["read_file"]);
        assert!(matches!(p.decide("write_file", ToolKind::Write, &["a*.txt".into()], false, false), crate::permissions::Decision::Ask(_)));
        assert!(remove(&file, "nothing", &mut p).is_err());
    }

    #[test]
    fn an_mcp_tool_is_trusted_on_its_server_or_named_by_a_rule() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("settings.toml");
        std::fs::write(&file, "[[mcp.servers]]\nid = \"gh\"\ncommand = \"gh-mcp\"\n").unwrap();
        let mut p = perms();
        save(&file, &Always::McpTool { server: "gh".into(), tool: "list".into() }, &mut p).unwrap();
        assert!(p.trusted_mcp.contains("mcp_gh__list"));
        assert_eq!(listed(&file), vec!["mcp_gh__list"]);
        assert!(std::fs::read_to_string(&file).unwrap().contains("gh-mcp"), "the server keeps its command");
        // a server of the project's file: an allow rule in the user's
        save(&file, &Always::McpTool { server: "other".into(), tool: "x".into() }, &mut p).unwrap();
        assert_eq!(listed(&file), vec!["mcp_other__x", "mcp_gh__list"]);
        remove(&file, "mcp_gh__list", &mut p).unwrap();
        assert!(!p.trusted_mcp.contains("mcp_gh__list"));
        assert_eq!(listed(&file), vec!["mcp_other__x"]);
    }
}
