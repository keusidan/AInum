//! Tool details only when the model wants them.
//!
//! Long tool lists cost tokens on every request and slow the first word of a reply. So every MCP tool (but
//! those of a server with `always_load`) and the built-in tools most turns do not use
//! ([HELD_BACK_BUILTINS]) are given to the model by name only, in the instructions. The model loads one
//! with `tool_search`; from its next request on the tool is sent with its full definition, for the rest of
//! the conversation (a compaction forgets them, and the model searches again). `mcp_call` calls a
//! held-back tool by name without loading it, and a held-back tool the model calls directly by its name is
//! run (with the same checks) and loaded. `tools.on_demand` off sends every tool in full, as before.

use serde_json::{Value, json};

use crate::llm::ToolSpec;
use crate::prompt::HeldTool;
use crate::settings_spec::ToolsSettings;

/// The built-in tools whose details are held back: the ones most turns do not use. Every other built-in
/// tool (reading, searching and writing files, commands, the shell session, questions, the plan, the
/// settings, delegation) is always sent in full.
pub const HELD_BACK_BUILTINS: &[&str] =
    &["show", "phone", "http_request", "web_search", "get_weather", "get_time", "ci_status", "add_provider"];

/// The tool that loads held-back tools.
pub const SEARCH: &str = "tool_search";

/// The tool that calls a held-back tool without loading it.
pub const CALL: &str = "mcp_call";

/// Older names, still answered for conversations that used them: `mcp_find {query}` is
/// `tool_search {query}`, `mcp_describe {name}` is `tool_search {names: [name]}`.
pub const OLD_FIND: &str = "mcp_find";
pub const OLD_DESCRIBE: &str = "mcp_describe";

/// How many tools a search by words finds at most.
const SEARCH_HITS: usize = 5;

/// How long the parameter summary of one found tool may be, in characters.
const PARAMS_CHARS: usize = 300;

/// One tool the agent is offered: its full definition and where it comes from.
#[derive(Clone, Debug)]
pub struct Candidate {
    pub spec: ToolSpec,
    /// the MCP server it comes from; None for a built-in tool
    pub server: Option<String>,
    /// its server has `always_load`: never held back
    pub always: bool,
}

impl Candidate {
    /// A built-in tool.
    pub fn builtin(spec: ToolSpec) -> Candidate {
        Candidate { spec, server: None, always: false }
    }

    /// Whether its details may be held back.
    fn eligible(&self) -> bool {
        !self.always && (self.server.is_some() || HELD_BACK_BUILTINS.contains(&self.spec.name.as_str()))
    }
}

/// What the model gets for one request.
#[derive(Clone, Debug, Default)]
pub struct Offer {
    /// the tools sent with their full definitions, `tool_search` and `mcp_call` among them when anything is
    /// held back
    pub sent: Vec<ToolSpec>,
    /// the tools whose details are held back until loaded (those already loaded too), in the order they
    /// are offered; empty when every tool is sent in full
    pub listed: Vec<Candidate>,
}

impl Offer {
    /// Whether any tool is given by name only (and `tool_search` / `mcp_call` are offered).
    pub fn active(&self) -> bool {
        !self.listed.is_empty()
    }

    /// Whether [name] is one of the tools whose details may be held back.
    pub fn is_listed(&self, name: &str) -> bool {
        self.listed.iter().any(|c| c.spec.name == name)
    }

    /// Whether [name] is held back now: listed and not loaded.
    pub fn is_held(&self, name: &str) -> bool {
        self.is_listed(name) && !self.is_sent(name)
    }

    /// Whether [name] goes with the request in full.
    pub fn is_sent(&self, name: &str) -> bool {
        self.sent.iter().any(|t| t.name == name)
    }

    /// The listed tools as the instructions name them.
    pub fn held_tools(&self) -> Vec<HeldTool> {
        self.listed
            .iter()
            .map(|c| HeldTool { name: c.spec.name.clone(), description: plain_description(c), server: c.server.clone() })
            .collect()
    }
}

/// The description without the `[server] ` an MCP tool's definition starts with.
fn plain_description(c: &Candidate) -> String {
    let d = c.spec.description.as_str();
    match &c.server {
        Some(s) => d.strip_prefix(&format!("[{s}] ")).unwrap_or(d).to_string(),
        None => d.to_string(),
    }
}

/// Splits [tools] (in the order they are offered) into what is sent in full and what is held back, with
/// [loaded] (the tools the conversation has loaded, in the order it loaded them) sent in full after the
/// others. Nothing is held back when the setting is off, when no tool can be, or when the held-back
/// definitions would come to no more than `tools.on_demand_tokens` tokens (above 0).
pub fn plan(tools: Vec<Candidate>, loaded: &[String], cfg: &ToolsSettings) -> Offer {
    let all = |tools: Vec<Candidate>| Offer { sent: tools.into_iter().map(|c| c.spec).collect(), listed: vec![] };
    if !cfg.on_demand || !tools.iter().any(Candidate::eligible) {
        return all(tools);
    }
    let (listed, rest): (Vec<Candidate>, Vec<Candidate>) = tools.into_iter().partition(Candidate::eligible);
    if cfg.on_demand_tokens > 0 {
        let specs: Vec<&ToolSpec> = listed.iter().map(|c| &c.spec).collect();
        let tokens = crate::compaction::estimate_tokens(&serde_json::to_string(&specs).unwrap_or_default());
        if tokens <= cfg.on_demand_tokens as u64 {
            // under the threshold: everything in full, in the order offered
            let mut both = rest;
            both.extend(listed);
            return Offer { sent: both.into_iter().map(|c| c.spec).collect(), listed: vec![] };
        }
    }
    let mut sent: Vec<ToolSpec> = rest.into_iter().map(|c| c.spec).collect();
    // the tools loaded later come last, so the start of the list stays the same from one request to the next
    sent.push(search_spec());
    sent.push(call_spec());
    for name in loaded {
        if let Some(c) = listed.iter().find(|c| &c.spec.name == name) {
            sent.push(c.spec.clone());
        }
    }
    Offer { sent, listed }
}

/// The definition of `tool_search`.
pub fn search_spec() -> ToolSpec {
    ToolSpec {
        name: SEARCH.into(),
        description: "Load tools that the instructions list by name only. names loads those exact tools; query finds up to 5 by words (matched against names, descriptions and parameters). The answer describes each tool found, and from your next step on each can be called directly with its full parameters.".into(),
        parameters: json!({
            "type": "object",
            "properties": {
                "query": {"type": "string", "description": "words that describe what the tool does"},
                "names": {"type": "array", "items": {"type": "string"}, "description": "exact tool names to load"}
            }
        }),
    }
}

/// The definition of `mcp_call`.
pub fn call_spec() -> ToolSpec {
    ToolSpec {
        name: CALL.into(),
        description:
            "Call a tool that the instructions list by name only (an MCP tool or a built-in one) with its arguments, without loading it."
                .into(),
        parameters: json!({
            "type": "object",
            "properties": {"name": {"type": "string"}, "arguments": {"type": "object"}},
            "required": ["name"]
        }),
    }
}

/// What a search found.
#[derive(Clone, Debug, PartialEq)]
pub struct Found {
    /// what the model is told
    pub text: String,
    /// the tools found, to be loaded
    pub names: Vec<String>,
}

/// `tool_search` over [listed]: the tools named in [names] (exactly; else ignoring case), then up to
/// [SEARCH_HITS] more whose name, description or parameter names hold the words of [query], the best
/// matches first.
pub fn search(listed: &[Candidate], query: &str, names: &[String]) -> Found {
    let mut hits: Vec<&Candidate> = vec![];
    let mut missing: Vec<&str> = vec![];
    for n in names.iter().map(|n| n.trim()).filter(|n| !n.is_empty()) {
        let c = listed.iter().find(|c| c.spec.name == n).or_else(|| listed.iter().find(|c| c.spec.name.eq_ignore_ascii_case(n)));
        match c {
            Some(c) if !hits.iter().any(|h| h.spec.name == c.spec.name) => hits.push(c),
            Some(_) => {}
            None => missing.push(n),
        }
    }
    let words: Vec<String> = query.split_whitespace().map(str::to_lowercase).collect();
    if !words.is_empty() {
        let mut scored: Vec<(usize, usize, &Candidate)> = listed
            .iter()
            .enumerate()
            .filter(|(_, c)| !hits.iter().any(|h| h.spec.name == c.spec.name))
            .map(|(i, c)| (score(c, &words), i, c))
            .filter(|(s, _, _)| *s > 0)
            .collect();
        scored.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(&b.1)));
        hits.extend(scored.into_iter().take(SEARCH_HITS).map(|(_, _, c)| c));
    }
    let mut parts = vec![];
    if !hits.is_empty() {
        parts.push("Loaded: from your next step on, call these tools directly by their names.".to_string());
        for c in &hits {
            parts.push(describe(c));
        }
    }
    for n in &missing {
        parts.push(format!("There is no tool named {n} among the tools listed by name."));
    }
    if hits.is_empty() && missing.is_empty() {
        parts.push(if words.is_empty() {
            "Give query (words) or names (exact tool names).".to_string()
        } else {
            format!("Nothing matched \"{}\". Try other words, or the exact names listed in the instructions.", query.trim())
        });
    }
    Found { text: parts.join("\n"), names: hits.iter().map(|c| c.spec.name.clone()).collect() }
}

/// How well [c] matches [words]: 3 for each word in its name, 2 in a parameter name, 1 in its description.
fn score(c: &Candidate, words: &[String]) -> usize {
    let name = c.spec.name.to_lowercase();
    let desc = c.spec.description.to_lowercase();
    let params: Vec<String> =
        c.spec.parameters["properties"].as_object().map(|p| p.keys().map(|k| k.to_lowercase()).collect()).unwrap_or_default();
    words
        .iter()
        .map(|w| {
            if name.contains(w.as_str()) {
                3
            } else if params.iter().any(|p| p.contains(w.as_str())) {
                2
            } else if desc.contains(w.as_str()) {
                1
            } else {
                0
            }
        })
        .sum()
}

/// `name — first line of its description` and a short line of its parameters.
fn describe(c: &Candidate) -> String {
    let d = plain_description(c);
    let first = d.lines().map(str::trim).find(|l| !l.is_empty()).unwrap_or("");
    format!("- {} — {first}\n  parameters: {}", c.spec.name, params_summary(&c.spec.parameters))
}

/// `repo (string, required), state (one of open|closed)`, cut to about [PARAMS_CHARS] characters.
pub fn params_summary(schema: &Value) -> String {
    let Some(props) = schema["properties"].as_object().filter(|p| !p.is_empty()) else { return "none".into() };
    let required: Vec<&str> = schema["required"].as_array().map(|r| r.iter().filter_map(Value::as_str).collect()).unwrap_or_default();
    let items: Vec<String> = props
        .iter()
        .map(|(k, p)| {
            let kind = match (&p["enum"], &p["type"]) {
                (Value::Array(e), _) => {
                    format!(
                        "one of {}",
                        e.iter().map(|v| v.as_str().map(str::to_string).unwrap_or_else(|| v.to_string())).collect::<Vec<_>>().join("|")
                    )
                }
                (_, Value::String(t)) => t.clone(),
                (_, Value::Array(ts)) => ts.iter().filter_map(Value::as_str).collect::<Vec<_>>().join("|"),
                _ => "any".into(),
            };
            if required.contains(&k.as_str()) { format!("{k} ({kind}, required)") } else { format!("{k} ({kind})") }
        })
        .collect();
    let text = items.join(", ");
    if text.chars().count() <= PARAMS_CHARS {
        return text;
    }
    let cut: String = text.chars().take(PARAMS_CHARS - 1).collect();
    format!("{cut}…")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tool(name: &str, description: &str, parameters: Value) -> ToolSpec {
        ToolSpec { name: name.into(), description: description.into(), parameters }
    }

    fn mcp(server: &str, name: &str, description: &str, always: bool) -> Candidate {
        Candidate {
            spec: tool(&format!("mcp_{server}__{name}"), &format!("[{server}] {description}"), json!({"type": "object"})),
            server: Some(server.into()),
            always,
        }
    }

    /// The built-in tools of a general chat, and two MCP servers (the second with `always_load`).
    fn offered() -> Vec<Candidate> {
        let mut out: Vec<Candidate> = ["read_file", "run_command", "web_search", "get_time", "show", "ask_user", "update_plan"]
            .iter()
            .map(|n| Candidate::builtin(tool(n, &format!("The {n} tool."), json!({"type": "object"}))))
            .collect();
        out.push(Candidate {
            spec: tool(
                "mcp_gh__list_issues",
                "[gh] List the issues of a repository.\nPaged.",
                json!({"type":"object","properties":{"repo":{"type":"string"},"state":{"enum":["open","closed"]}},"required":["repo"]}),
            ),
            server: Some("gh".into()),
            always: false,
        });
        out.push(mcp("gh", "create_pr", "Open a pull request.", false));
        out.push(mcp("cal", "today", "Today's events.", true));
        out
    }

    fn on() -> ToolsSettings {
        ToolsSettings::default()
    }

    fn names(specs: &[ToolSpec]) -> Vec<&str> {
        specs.iter().map(|t| t.name.as_str()).collect()
    }

    #[test]
    fn the_rarely_used_built_ins_and_the_mcp_tools_are_held_back() {
        let o = plan(offered(), &[], &on());
        assert!(o.active());
        assert_eq!(
            names(&o.sent),
            ["read_file", "run_command", "ask_user", "update_plan", "mcp_cal__today", SEARCH, CALL],
            "always sent: the file and command tools, questions, the plan, and the server with always_load"
        );
        let listed: Vec<&str> = o.listed.iter().map(|c| c.spec.name.as_str()).collect();
        assert_eq!(listed, ["web_search", "get_time", "show", "mcp_gh__list_issues", "mcp_gh__create_pr"]);
        assert!(o.is_held("show") && !o.is_held("read_file") && !o.is_listed("mcp_cal__today"));
        // the instructions name them without the server's prefix
        let held = o.held_tools();
        assert_eq!(held[3].description, "List the issues of a repository.\nPaged.");
        assert_eq!(held[3].server.as_deref(), Some("gh"));
        // every built-in name of the list is a tool of the command line
        let all: Vec<String> = crate::tools::specs().into_iter().map(|t| t.name).collect();
        for n in HELD_BACK_BUILTINS {
            assert!(all.iter().any(|a| a == n), "{n} is not a built-in tool");
        }
    }

    #[test]
    fn loaded_tools_are_sent_in_full_after_the_others() {
        let loaded = vec!["mcp_gh__create_pr".to_string(), "show".to_string(), "gone".to_string()];
        let o = plan(offered(), &loaded, &on());
        assert_eq!(&names(&o.sent)[5..], [SEARCH, CALL, "mcp_gh__create_pr", "show"]);
        assert!(o.is_listed("show") && !o.is_held("show") && o.is_held("web_search"));
        assert_eq!(o.listed.len(), 5, "the instructions still list them, so they do not change");
    }

    #[test]
    fn the_setting_off_sends_everything_in_full() {
        let o = plan(offered(), &[], &ToolsSettings { on_demand: false, on_demand_tokens: 0 });
        assert!(!o.active());
        assert_eq!(o.sent.len(), 10);
        assert!(!o.is_sent(SEARCH) && !o.is_sent(CALL));
        // nothing that can be held back: nothing to search either
        let few: Vec<Candidate> = offered().into_iter().filter(|c| c.spec.name == "read_file").collect();
        assert_eq!(names(&plan(few, &[], &on()).sent), ["read_file"]);
    }

    #[test]
    fn a_token_threshold_holds_back_only_above_it() {
        let o = plan(offered(), &[], &ToolsSettings { on_demand: true, on_demand_tokens: 1_000_000 });
        assert!(!o.active());
        assert_eq!(o.sent.len(), 10);
        let o = plan(offered(), &[], &ToolsSettings { on_demand: true, on_demand_tokens: 10 });
        assert!(o.active());
        assert!(o.is_held("mcp_gh__create_pr"));
    }

    #[test]
    fn a_search_by_words_finds_the_best_five_and_by_names_exactly() {
        let mut listed: Vec<Candidate> = (0..8).map(|i| mcp("x", &format!("issue_tool_{i}"), "Something.", false)).collect();
        listed.insert(0, offered().remove(7)); // mcp_gh__list_issues: "issues" in its name and its description
        listed.push(Candidate::builtin(tool(
            "get_weather",
            "Get the current weather for a place.",
            json!({"type":"object","properties":{"location":{"type":"string"}}}),
        )));
        let f = search(&listed, "ISSUE repository", &[]);
        assert_eq!(f.names.len(), 5, "{}", f.text);
        assert_eq!(f.names[0], "mcp_gh__list_issues", "the best match first");
        assert!(f.text.contains("- mcp_gh__list_issues — List the issues of a repository.\n  parameters: repo (string, required), state (one of open|closed)"), "{}", f.text);
        assert!(!f.text.contains("Paged"), "one line of the description");
        // parameter names are searched too
        assert_eq!(search(&listed, "location", &[]).names, ["get_weather"]);
        // names: exact, then ignoring case; unknown ones are said
        let f = search(&listed, "", &["GET_WEATHER".into(), "mcp_x__issue_tool_3".into(), "nope".into()]);
        assert_eq!(f.names, ["get_weather", "mcp_x__issue_tool_3"]);
        assert!(f.text.contains("There is no tool named nope"), "{}", f.text);
        // both at once: the names first, then what the words find besides
        let f = search(&listed, "weather", &["mcp_x__issue_tool_1".into()]);
        assert_eq!(f.names, ["mcp_x__issue_tool_1", "get_weather"]);
        assert!(search(&listed, "zebra", &[]).text.starts_with("Nothing matched \"zebra\""));
        assert!(search(&listed, " ", &[]).names.is_empty());
    }

    #[test]
    fn the_parameter_summary_is_short() {
        assert_eq!(params_summary(&json!({"type":"object"})), "none");
        assert_eq!(params_summary(&json!({"properties":{"a":{"type":["string","null"]},"b":{}}})), "a (string|null), b (any)");
        let many: serde_json::Map<String, Value> = (0..60).map(|i| (format!("param_{i}"), json!({"type":"string"}))).collect();
        let s = params_summary(&json!({ "properties": many }));
        assert_eq!(s.chars().count(), PARAMS_CHARS);
        assert!(s.ends_with('…'));
    }
}
