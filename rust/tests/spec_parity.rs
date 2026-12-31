use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;

use serde::Deserialize;
use serde_json::Value;

use arce_base::agents;
use arce_base::compaction;
use arce_base::llm::{self, Message, ToolCall};
use arce_base::plan_graph::PlanGraph;
use arce_base::provider::{self, ProviderConfig};
use arce_base::safe_url::safe_web_url;
use arce_base::secrets::{hosts, redaction};
use arce_base::segmenter::{Piece, Segmenter, coalesce_piece};
use arce_base::settings_spec::{self, Settings};
use arce_base::tokens::{Palette, Rgb};

fn spec_path(rel: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("..").join("spec").join(rel)
}

fn read_spec(rel: &str) -> Value {
    let path = spec_path(rel);
    let raw = std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("failed to read {}: {e}", path.display()));
    serde_json::from_str(&raw).unwrap_or_else(|e| panic!("failed to parse {}: {e}", path.display()))
}

#[test]
fn tokens_parity() {
    let v = read_spec("tokens.json");
    let check = |palette: &Palette, map: &serde_json::Map<String, Value>, label: &str| {
        let pairs: [(&str, Rgb); 17] = [
            ("bg", palette.bg),
            ("surface", palette.surface),
            ("surface2", palette.surface2),
            ("surface3", palette.surface3),
            ("ink", palette.ink),
            ("muted", palette.muted),
            ("faint", palette.faint),
            ("line", palette.line),
            ("accent", palette.accent),
            ("accent2", palette.accent2),
            ("accent_soft", palette.accent_soft),
            ("green", palette.green),
            ("green_soft", palette.green_soft),
            ("amber", palette.amber),
            ("amber_soft", palette.amber_soft),
            ("red", palette.red),
            ("user_bubble", palette.user_bubble),
        ];
        assert_eq!(map.len(), pairs.len(), "{label} token count mismatch");
        for (k, rgb) in pairs {
            let expected = map[k].as_str().unwrap_or_else(|| panic!("missing {label}.{k}"));
            assert_eq!(rgb.to_hex(), expected, "{label}.{k}");
            assert_eq!(Rgb::from_hex(expected), Some(rgb), "from_hex {label}.{k}");
        }
    };
    check(&Palette::LIGHT, v["light"].as_object().unwrap(), "light");
    check(&Palette::DARK, v["dark"].as_object().unwrap(), "dark");
    // the other themes, with the same names; a theme without light is dark only
    let themes = v["themes"].as_object().unwrap();
    let mut ids: Vec<&str> = arce_base::tokens::THEMES.iter().skip(1).map(|t| t.id).collect();
    ids.sort_unstable();
    assert_eq!(ids, themes.keys().map(String::as_str).collect::<Vec<_>>(), "theme ids");
    for t in arce_base::tokens::THEMES.iter().skip(1) {
        let spec = &themes[t.id];
        assert_eq!(spec["label"].as_str(), Some(t.label), "{}.label", t.id);
        check(&t.dark, spec["dark"].as_object().unwrap(), &format!("{}.dark", t.id));
        match (&t.light, spec.get("light")) {
            (Some(p), Some(m)) => check(p, m.as_object().unwrap(), &format!("{}.light", t.id)),
            (None, None) => {}
            _ => panic!("{}: light differs", t.id),
        }
    }
}

#[test]
fn agents_parity() {
    let v = read_spec("agents.json");
    let bonus = &v["attachment_bonus"];
    assert_eq!(bonus["agent_id"].as_str(), Some("file-analysis"));
    assert_eq!(bonus["points"].as_u64(), Some(2));
    let ranked = agents::rank("hello", true);
    assert_eq!(ranked.first().map(|(a, pts)| (a.id, *pts)), Some(("file-analysis", 2)));

    let fallback = v["empty_fallback"]["cli"].as_str().unwrap();
    assert_eq!(agents::select("hello", false, "auto", None).id, fallback);

    let roles = v["roles"].as_array().unwrap();
    let all = agents::all();
    assert_eq!(roles.len(), all.len());
    for (spec_role, code_role) in roles.iter().zip(all.iter()) {
        assert_eq!(spec_role["id"].as_str(), Some(code_role.id));
        assert_eq!(spec_role["display_name"].as_str(), Some(code_role.name));
        let cli = &spec_role["surfaces"]["cli"];
        assert_eq!(cli["instructions"].as_str(), Some(code_role.instructions));
        let spec_tools: Vec<&str> = cli["tools"].as_array().unwrap().iter().map(|t| t.as_str().unwrap()).collect();
        assert_eq!(spec_tools, code_role.tools, "tools mismatch for {}", code_role.id);

        let mut expected_kw: BTreeSet<&str> = spec_role["keywords"].as_array().unwrap().iter().map(|k| k.as_str().unwrap()).collect();
        expected_kw.extend(cli["extra_keywords"].as_array().unwrap().iter().map(|k| k.as_str().unwrap()));
        let actual_kw: BTreeSet<&str> = code_role.keywords.iter().copied().collect();
        assert_eq!(expected_kw.len(), code_role.keywords.len(), "keyword count mismatch for {}", code_role.id);
        assert_eq!(expected_kw, actual_kw, "keywords mismatch for {}", code_role.id);
    }
}

#[test]
fn provider_defaults_parity() {
    let v = read_spec("provider_defaults.json");
    let defaults = &v["defaults"];
    let d = ProviderConfig::default();
    assert_eq!(defaults["api_key_env"].as_str(), Some(d.api_key_env.as_str()));
    assert_eq!(defaults["models"].as_array().unwrap().len(), d.models.len());
    assert_eq!(serde_json::to_value(d.tool_mode).unwrap(), defaults["tool_mode"]);
    assert_eq!(defaults["supports_tools"].as_bool(), Some(d.supports_tools));
    assert_eq!(defaults["prompt_cache"].as_bool(), Some(d.prompt_cache));
    assert_eq!(defaults["prompt_cache_field"].as_str(), Some(d.prompt_cache_field.as_str()));
    assert_eq!(defaults["stream_usage"].as_bool(), Some(d.stream_usage));
}

#[test]
fn settings_policy_parity() {
    let v = read_spec("settings_policy.json");
    let untrusted: Vec<&str> = v["untrusted_blocked"].as_array().unwrap().iter().map(|s| s.as_str().unwrap()).collect();
    assert_eq!(untrusted, settings_spec::UNTRUSTED_BLOCKED);

    let changeable = v["chat_changeable"].as_array().unwrap();
    assert_eq!(changeable.len(), settings_spec::CHAT_CHANGEABLE.len());
    let s = Settings::default();
    for (spec_item, (code_key, code_label)) in changeable.iter().zip(settings_spec::CHAT_CHANGEABLE.iter()) {
        assert_eq!(spec_item["cli_key"].as_str(), Some(*code_key));
        assert_eq!(spec_item["label"].as_str(), Some(*code_label));
        assert!(settings_spec::get_value(&s, code_key).is_some(), "missing setting {code_key}");
        assert!(settings_spec::blocked_reason(code_key).is_none(), "{code_key} should not be blocked");
        if *code_key == "coding.enabled" {
            assert_eq!(*code_label, "分担モード（plan＋coding の分担）");
        } else if *code_key == "coding.parallel" {
            assert_eq!(*code_label, "1 つの coding が同時に走らせる数");
        } else if *code_key == "coding.result_chars" {
            assert_eq!(*code_label, "plan が読む結果の長さ");
        }
        let kind = spec_item["kind"].as_str().unwrap();
        if let Some(min_v) = spec_item.get("min") {
            assert!(settings_spec::with_json(&s, code_key, min_v.clone()).is_ok(), "{code_key} should accept min {min_v}");
            let below = if kind == "decimal" {
                serde_json::json!(min_v.as_f64().unwrap() - 0.1)
            } else {
                serde_json::json!(min_v.as_i64().unwrap() - 1)
            };
            assert!(settings_spec::with_json(&s, code_key, below.clone()).is_err(), "{code_key} should reject below min {below}");
        }
        if let Some(max_v) = spec_item.get("max") {
            assert!(settings_spec::with_json(&s, code_key, max_v.clone()).is_ok(), "{code_key} should accept max {max_v}");
            let above = if kind == "decimal" {
                serde_json::json!(max_v.as_f64().unwrap() + 0.1)
            } else {
                serde_json::json!(max_v.as_i64().unwrap() + 1)
            };
            assert!(settings_spec::with_json(&s, code_key, above.clone()).is_err(), "{code_key} should reject above max {above}");
        }
    }

    for cat in v["blocked"]["cli_categories"].as_array().unwrap() {
        let cat = cat.as_str().unwrap();
        assert!(settings_spec::blocked_reason(cat).is_some(), "category {cat} should be blocked");
    }

    let sd = &v["shared_defaults"];
    assert_eq!(sd["thinking"].as_bool(), Some(s.thinking));
    assert_eq!(sd["fallback_enabled"].as_bool(), Some(s.fallback_enabled));
    assert_eq!(sd["online"]["use_model_max"].as_bool(), Some(s.online.use_model_max));
    assert_eq!(sd["compaction"]["enabled"].as_bool(), Some(s.compaction.enabled));
    assert_eq!(sd["compaction"]["at_percent"].as_u64(), Some(u64::from(s.compaction.at_percent)));
    assert_eq!(sd["compaction"]["keep_turns"].as_u64(), Some(s.compaction.keep_turns as u64));
    assert_eq!(sd["compaction"]["summary_chars"].as_u64(), Some(s.compaction.summary_chars as u64));
    assert_eq!(sd["compaction"]["tool_result_chars"].as_u64(), Some(s.compaction.tool_result_chars as u64));
    assert_eq!(sd["token_precheck"]["enabled"].as_bool(), Some(s.token_precheck.enabled));
    assert_eq!(sd["token_precheck"]["overhead_percent"].as_u64(), Some(u64::from(s.token_precheck.overhead_percent)));
    assert_eq!(sd["coding"]["enabled"].as_bool(), Some(s.coding.enabled));
    assert_eq!(sd["coding"]["planner_follows_model"].as_bool(), Some(s.coding.planner_follows_model));
    assert_eq!(sd["coding"]["max_tasks"].as_u64(), Some(s.coding.max_tasks as u64));
    assert_eq!(sd["coding"]["parallel"].as_u64(), Some(s.coding.parallel as u64));
    assert_eq!(sd["coding"]["review_rounds"].as_u64(), Some(u64::from(s.coding.review_rounds)));
    assert_eq!(sd["coding"]["developer_max_tokens"].as_u64(), Some(u64::from(s.coding.developer_max_tokens)));
    assert_eq!(sd["coding"]["developer_temperature"].as_f64(), Some(s.coding.developer_temperature));
    assert_eq!(sd["coding"]["result_chars"].as_u64(), Some(s.coding.result_chars as u64));
    assert_eq!(sd["coding"]["apply_files"].as_bool(), Some(s.coding.apply_files));
    assert_eq!(sd["limits"]["max_tool_rounds"].as_u64(), Some(u64::from(s.limits.max_tool_rounds)));
    assert_eq!(sd["limits"]["repeat_limit"].as_u64(), Some(u64::from(s.limits.repeat_limit)));
    assert_eq!(sd["limits"]["retry_limit"].as_u64(), Some(u64::from(s.limits.retry_limit)));
    assert_eq!(sd["limits"]["connect_timeout_secs"].as_u64(), Some(s.limits.connect_timeout_secs));
    assert_eq!(sd["limits"]["command_timeout_secs"].as_u64(), Some(s.limits.command_timeout_secs));
    assert_eq!(sd["http"]["confirm_after_external"].as_bool(), Some(s.permissions.confirm_after_external));
    assert_eq!(sd["http"]["allow_insecure"].as_bool(), Some(s.permissions.http_allow_insecure));
    assert_eq!(sd["http"]["max_redirects"].as_u64(), Some(u64::from(s.permissions.http_max_redirects)));
    assert_eq!(sd["http"]["timeout_secs"].as_u64(), Some(s.permissions.http_timeout_secs));
    assert_eq!(sd["http"]["max_response_chars"].as_u64(), Some(s.permissions.http_max_response_chars as u64));
}

#[derive(Deserialize)]
struct RedactionVectorFile {
    min_length: usize,
    min_aligned_length: usize,
    cases: Vec<RedactionCase>,
}

#[derive(Deserialize)]
struct RedactionCase {
    name: String,
    secrets: BTreeMap<String, String>,
    input: String,
    trim_tail: bool,
    expected: String,
    forbidden_substrings: Vec<String>,
}

#[test]
fn redaction_vectors_parity() {
    let f: RedactionVectorFile = serde_json::from_value(read_spec("vectors/redaction.json")).unwrap();
    assert_eq!(redaction::MIN_LENGTH, f.min_length);
    assert_eq!(redaction::MIN_ALIGNED_LENGTH, f.min_aligned_length);
    for c in f.cases {
        let actual = redaction::redact(&c.input, &c.secrets, c.trim_tail);
        assert_eq!(actual, c.expected, "redaction case {}", c.name);
        for forbidden in c.forbidden_substrings {
            assert!(!actual.contains(&forbidden), "case {} leaked {forbidden}: {actual}", c.name);
        }
    }
}

#[derive(Deserialize)]
struct HostsSsrfFile {
    is_private_cases: Vec<IsPrivateCase>,
    problem_cases: Vec<ProblemCase>,
}

#[derive(Deserialize)]
struct IsPrivateCase {
    host: String,
    expected: bool,
}

#[derive(Deserialize)]
struct ProblemCase {
    url: String,
    allowed: Vec<String>,
    allow_insecure: bool,
    expected_allowed: bool,
}

#[test]
fn hosts_ssrf_vectors_parity() {
    let f: HostsSsrfFile = serde_json::from_value(read_spec("vectors/hosts_ssrf.json")).unwrap();
    for c in f.is_private_cases {
        assert_eq!(hosts::is_private(&c.host), c.expected, "is_private({})", c.host);
    }
    for c in f.problem_cases {
        let allowed = hosts::problem(&c.url, &c.allowed, c.allow_insecure).is_none();
        assert_eq!(allowed, c.expected_allowed, "problem(url={}, allowed={:?}, insecure={})", c.url, c.allowed, c.allow_insecure);
    }
}

#[derive(Deserialize)]
struct SegmenterFile {
    cases: Vec<SegmenterCase>,
}

#[derive(Deserialize)]
struct SegmenterCase {
    name: String,
    tools_as_text: bool,
    chunks: Vec<String>,
    expected: Vec<ExpectedPiece>,
    expected_inside_tool_call_before_finish: bool,
}

#[derive(Deserialize)]
struct ExpectedPiece {
    kind: String,
    value: String,
}

#[test]
fn segmenter_vectors_parity() {
    let f: SegmenterFile = serde_json::from_value(read_spec("vectors/segmenter.json")).unwrap();
    for c in f.cases {
        let mut seg = Segmenter::new(c.tools_as_text);
        let mut actual = vec![];
        for chunk in &c.chunks {
            for p in seg.push(chunk) {
                coalesce_piece(&mut actual, p);
            }
        }
        assert_eq!(seg.in_tool_call(), c.expected_inside_tool_call_before_finish, "in_tool_call {}", c.name);
        for p in seg.finish() {
            coalesce_piece(&mut actual, p);
        }
        let expected: Vec<Piece> = c
            .expected
            .into_iter()
            .map(|e| match e.kind.as_str() {
                "text" => Piece::Text(e.value),
                "thinking" => Piece::Thinking(e.value),
                "tool_call" => Piece::ToolCall(e.value),
                other => panic!("unknown piece kind {other}"),
            })
            .collect();
        assert_eq!(actual, expected, "segmenter case {}", c.name);
    }
}

#[derive(Deserialize)]
struct PlanGraphFile {
    parse_cases: Vec<PlanParseCase>,
    from_tasks_cases: Vec<PlanFromTasksCase>,
}

#[derive(Deserialize)]
struct PlanParseCase {
    name: String,
    input: String,
    expected_null: bool,
    expected_ids: Vec<String>,
    expected_labels: BTreeMap<String, String>,
    expected_edges: Vec<(String, String)>,
    expected_has_cycle: bool,
    expected_cycle_nodes_set: BTreeSet<String>,
}

#[derive(Deserialize)]
struct PlanFromTasksCase {
    name: String,
    tasks: Vec<PlanTaskItem>,
    expected_labels: BTreeMap<String, String>,
    expected_edges: Vec<(String, String)>,
}

#[derive(Deserialize)]
struct PlanTaskItem {
    id: String,
    title: String,
    depends_on: Vec<String>,
}

#[test]
fn plan_graph_vectors_parity() {
    let f: PlanGraphFile = serde_json::from_value(read_spec("vectors/plan_graph.json")).unwrap();
    for c in f.parse_cases {
        let parsed = PlanGraph::parse(&c.input);
        if c.expected_null {
            assert!(parsed.is_none(), "case {} expected None", c.name);
            continue;
        }
        let g = parsed.unwrap_or_else(|| panic!("case {} expected Some", c.name));
        let ids: Vec<String> = g.ids().into_iter().map(str::to_string).collect();
        assert_eq!(ids, c.expected_ids, "ids {}", c.name);
        let labels: BTreeMap<String, String> = g.labels.iter().cloned().collect();
        assert_eq!(labels, c.expected_labels, "labels {}", c.name);
        assert_eq!(g.edges, c.expected_edges, "edges {}", c.name);
        let cycle = g.cycle();
        assert_eq!(cycle.is_some(), c.expected_has_cycle, "has_cycle {}", c.name);
        if let Some(cyc) = cycle {
            let cyc_set: BTreeSet<String> = cyc.into_iter().collect();
            assert_eq!(cyc_set, c.expected_cycle_nodes_set, "cycle set {}", c.name);
        }
    }
    for c in f.from_tasks_cases {
        let input: Vec<(String, String, Vec<String>)> = c.tasks.into_iter().map(|t| (t.id, t.title, t.depends_on)).collect();
        let mermaid = PlanGraph::from_tasks(&input);
        let g = PlanGraph::parse(&mermaid).unwrap_or_else(|| panic!("from_tasks {} failed parse", c.name));
        let labels: BTreeMap<String, String> = g.labels.iter().cloned().collect();
        assert_eq!(labels, c.expected_labels, "from_tasks labels {}", c.name);
        assert_eq!(g.edges, c.expected_edges, "from_tasks edges {}", c.name);
    }
}

#[test]
fn compaction_vectors_parity() {
    let v = read_spec("vectors/compaction.json");
    for c in v["estimate_tokens_cases"].as_array().unwrap() {
        let input = c["input"].as_str().unwrap();
        let expected = c["expected"].as_u64().unwrap();
        assert_eq!(compaction::estimate_tokens(input), expected, "estimate_tokens({input:?})");
    }

    let parse_history = |arr: &[Value]| -> Vec<Message> {
        arr.iter()
            .map(|m| match m["role"].as_str().unwrap() {
                "user" => Message::user(m["content"].as_str().unwrap()),
                "assistant" => Message::Assistant {
                    content: m["content"].as_str().unwrap().to_string(),
                    reasoning: None,
                    tool_calls: m
                        .get("tool_calls")
                        .and_then(Value::as_array)
                        .map(|tc| {
                            tc.iter()
                                .map(|c| ToolCall {
                                    id: c["id"].as_str().unwrap().to_string(),
                                    name: c["name"].as_str().unwrap().to_string(),
                                    arguments: c["arguments"].as_str().unwrap().to_string(),
                                    extra: None,
                                })
                                .collect()
                        })
                        .unwrap_or_default(),
                },
                "tool" => Message::Tool {
                    tool_call_id: m["tool_call_id"].as_str().unwrap().to_string(),
                    name: m["name"].as_str().unwrap().to_string(),
                    content: m["content"].as_str().unwrap().to_string(),
                },
                other => panic!("unknown role {other}"),
            })
            .collect()
    };

    for c in v["cut_index_cases"].as_array().unwrap() {
        let history = parse_history(c["history"].as_array().unwrap());
        for chk in c["checks"].as_array().unwrap() {
            let keep = chk["keep_turns"].as_u64().unwrap() as usize;
            let expected = chk["expected"].as_u64().map(|n| n as usize);
            assert_eq!(compaction::cut_index(&history, keep), expected, "cut_index keep={keep}");
        }
    }

    for c in v["clip_tool_results_cases"].as_array().unwrap() {
        let max_chars = c["max_chars"].as_u64().unwrap() as usize;
        let up_to = c["up_to"].as_u64().unwrap() as usize;
        let tools = c["tool_contents"].as_array().unwrap();
        let history: Vec<Message> = tools
            .iter()
            .map(|t| Message::Tool {
                tool_call_id: "id".into(),
                name: "grep".into(),
                content: "x".repeat(t["len"].as_u64().unwrap() as usize),
            })
            .collect();
        let any_clipped = tools.iter().any(|t| t["expected_clipped"].as_bool().unwrap());
        let clipped = compaction::clip_tool_results(&history, up_to, max_chars);
        assert_eq!(clipped.is_some(), any_clipped, "clip presence {}", c["name"]);
        if let Some(out) = clipped {
            for t in tools {
                let idx = t["index"].as_u64().unwrap() as usize;
                let expect = t["expected_clipped"].as_bool().unwrap();
                if expect {
                    let omitted = t["expected_omitted"].as_u64().unwrap();
                    let marker = format!("[… {omitted} characters left out to save room]");
                    assert!(out[idx].text().contains(&marker), "expected {marker} in {}", out[idx].text());
                } else {
                    assert_eq!(out[idx], history[idx]);
                }
            }
        }
    }

    for c in v["chunks_cases"].as_array().unwrap() {
        let lines: Vec<String> = c["lines"].as_array().unwrap().iter().map(|s| s.as_str().unwrap().to_string()).collect();
        let max_chars = c["max_chars"].as_u64().unwrap() as usize;
        let expected: Vec<String> = c["expected"].as_array().unwrap().iter().map(|s| s.as_str().unwrap().to_string()).collect();
        assert_eq!(compaction::chunks(&lines, max_chars), expected, "chunks {}", c["name"]);
    }

    for c in v["replace_cases"].as_array().unwrap() {
        let history = parse_history(c["history"].as_array().unwrap());
        let cut = c["cut"].as_u64().unwrap() as usize;
        let summary = c["summary"].as_str().unwrap();
        let out = compaction::replace(&history, cut, summary);
        assert_eq!(out.len(), c["expected_len"].as_u64().unwrap() as usize);
        assert!(out[0].text().starts_with(compaction::SUMMARY_HEADER));
        assert!(out[0].text().ends_with(c["expected_first_ends_with"].as_str().unwrap()));
    }

    for c in v["clean_cases"].as_array().unwrap() {
        let input = c["input"].as_str().unwrap();
        let expected = c["expected"].as_str().map(str::to_string);
        assert_eq!(compaction::clean(input), expected, "clean({input:?})");
    }
}

#[derive(Deserialize)]
struct ToolCallSplitFile {
    cases: Vec<ToolCallSplitCase>,
}

#[derive(Deserialize)]
struct ToolCallSplitCase {
    name: String,
    input: String,
    expected: Vec<String>,
}

#[test]
fn tool_call_split_vectors_parity() {
    let f: ToolCallSplitFile = serde_json::from_value(read_spec("vectors/tool_call_split.json")).unwrap();
    for c in f.cases {
        assert_eq!(llm::split_objects(&c.input), c.expected, "tool_call_split {}", c.name);
    }
}

#[test]
fn safe_url_vectors_parity() {
    let v = read_spec("vectors/safe_url.json");
    for c in v["safe_web_url_cases"].as_array().unwrap() {
        let input_storage: Option<String> = if let Some(rep) = c.get("repeat_a").and_then(Value::as_u64) {
            Some(format!("https://example.com/{}", "a".repeat(rep as usize)))
        } else {
            c["input"].as_str().map(str::to_string)
        };
        let expected_allowed = c["expected_allowed"].as_bool().unwrap();
        let expected_host = c["expected_host"].as_str();
        let res = input_storage.as_deref().and_then(safe_web_url);
        assert_eq!(res.is_some(), expected_allowed, "safe_web_url({input_storage:?})");
        if let Some(u) = res {
            let parsed = url::Url::parse(&u).unwrap();
            assert_eq!(parsed.host_str(), expected_host);
            if let Some(expected_url) = c.get("expected_url").and_then(Value::as_str) {
                assert_eq!(u, expected_url, "safe_web_url({input_storage:?})");
            }
        }
    }

    for c in v["cleartext_cases"].as_array().unwrap() {
        let url_str = c["url"].as_str().unwrap();
        let expected = c["expected_cleartext"].as_bool().unwrap();
        assert_eq!(provider::sends_secrets_in_the_clear(url_str), expected, "cleartext({url_str:?})");
    }
}

#[test]
fn tool_calls_vectors_parity() {
    let v = read_spec("vectors/tool_calls.json");
    for c in v["cases"].as_array().unwrap() {
        let name = c["name"].as_str().unwrap();
        let input = c["input"].as_str().unwrap();
        let n = c["n"].as_u64().unwrap() as usize;
        let actual = arce_base::llm::parse_text_call(input, n);
        let expected = &c["expected"];
        if expected.is_null() {
            assert!(actual.is_none(), "tool_calls {name}: expected null");
        } else {
            let actual = actual.unwrap_or_else(|| panic!("tool_calls {name}: expected Some"));
            assert_eq!(actual.id, expected["id"].as_str().unwrap(), "tool_calls {name} id");
            assert_eq!(actual.name, expected["name"].as_str().unwrap(), "tool_calls {name} name");
            assert_eq!(actual.arguments, expected["arguments"].as_str().unwrap(), "tool_calls {name} arguments");
        }
    }
}

fn hex_to_rgb(hex: &str) -> (f64, f64, f64) {
    let hex = hex.trim_start_matches('#');
    let r = u8::from_str_radix(&hex[0..2], 16).unwrap() as f64 / 255.0;
    let g = u8::from_str_radix(&hex[2..4], 16).unwrap() as f64 / 255.0;
    let b = u8::from_str_radix(&hex[4..6], 16).unwrap() as f64 / 255.0;
    (r, g, b)
}

fn to_linear(c: f64) -> f64 {
    if c <= 0.03928 { c / 12.92 } else { ((c + 0.055) / 1.055).powf(2.4) }
}

fn luminance(hex: &str) -> f64 {
    let (r, g, b) = hex_to_rgb(hex);
    0.2126 * to_linear(r) + 0.7152 * to_linear(g) + 0.0722 * to_linear(b)
}

fn contrast_ratio(a: &str, b: &str) -> f64 {
    let (l1, l2) = (luminance(a), luminance(b));
    let (hi, lo) = if l1 > l2 { (l1, l2) } else { (l2, l1) };
    (hi + 0.05) / (lo + 0.05)
}

#[test]
fn tokens_contrast_wcag_aa() {
    let v = read_spec("tokens.json");
    let mut all: Vec<(String, &serde_json::Map<String, Value>)> = vec![];
    for mode in ["light", "dark"] {
        all.push((mode.to_string(), v[mode].as_object().unwrap()));
    }
    for (id, t) in v["themes"].as_object().unwrap() {
        for mode in ["light", "dark"] {
            if let Some(p) = t.get(mode) {
                all.push((format!("{id}.{mode}"), p.as_object().unwrap()));
            }
        }
    }
    for (mode, palette) in &all {
        let bg = palette["bg"].as_str().unwrap();
        let surface = palette["surface"].as_str().unwrap();
        // the colours of status and links on the page: at least 3:1 (WCAG 1.4.11), in every theme
        if mode.contains('.') {
            for name in ["accent", "green", "amber", "red"] {
                let color = palette[name].as_str().unwrap();
                let c = contrast_ratio(color, bg).min(contrast_ratio(color, surface));
                assert!(c >= 3.0, "{mode}.{name} ({color}) contrast {c:.2} < 3");
            }
        }
        for name in ["ink", "muted", "faint"] {
            let color = palette[name].as_str().unwrap();
            let c_bg = contrast_ratio(color, bg);
            let c_surface = contrast_ratio(color, surface);
            assert!(c_bg >= 4.5, "{mode}.{name} ({color}) vs bg ({bg}) contrast {c_bg:.2} < 4.5");
            assert!(c_surface >= 4.5, "{mode}.{name} ({color}) vs surface ({surface}) contrast {c_surface:.2} < 4.5");
        }
    }
}

/// The themes of AInum's own made for reading and for every colour vision (`universal`, `contrast`, `soft`):
/// every text and state colour passes 4.5:1 (the high-contrast one 7:1 for its text and 6.5:1 for
/// its state colours) on every surface, and the four state colours (accent, green, amber, red) stay apart for normal,
/// protan, deutan and tritan vision (Machado et al. 2009, severity 1; CIEDE2000).
#[test]
fn own_themes_read_well_and_keep_their_states_apart_for_every_colour_vision() {
    let v = read_spec("tokens.json");
    for (id, text_floor, state_floor) in [("universal", 4.5, 4.5), ("contrast", 7.0, 6.5), ("soft", 4.5, 4.5)] {
        for mode in ["dark", "light"] {
            let p = v["themes"][id][mode].as_object().unwrap_or_else(|| panic!("{id}.{mode}"));
            let col = |name: &str| p[name].as_str().unwrap();
            let surfaces = ["bg", "surface", "surface2", "surface3"].map(col);
            for (names, floor) in [(&["ink", "muted", "faint"][..], text_floor), (&["accent", "green", "amber", "red"][..], state_floor)] {
                for name in names {
                    let worst = surfaces.iter().map(|s| contrast_ratio(col(name), s)).fold(f64::MAX, f64::min);
                    assert!(worst >= floor, "{id}.{mode}.{name}: {worst:.2} < {floor}");
                }
            }
            // a light page leaves its state colours less room (all must be dark enough to read), so less apart
            let apart = if mode == "dark" { 13.0 } else { 8.0 };
            let states = ["accent", "green", "amber", "red"];
            for vision in [None, Some(PROTAN), Some(DEUTAN), Some(TRITAN)] {
                for (i, a) in states.iter().enumerate() {
                    for b in &states[i + 1..] {
                        let d = ciede2000(lab(seen(col(a), vision)), lab(seen(col(b), vision)));
                        assert!(d >= apart, "{id}.{mode}: {a} and {b} are only {d:.1} apart ({vision:?})");
                    }
                }
            }
        }
    }
}

type Matrix = [[f64; 3]; 3];
const PROTAN: Matrix = [[0.152286, 1.052583, -0.204868], [0.114503, 0.786281, 0.099216], [-0.003882, -0.048116, 1.051998]];
const DEUTAN: Matrix = [[0.367322, 0.860646, -0.227968], [0.280085, 0.672501, 0.047413], [-0.011820, 0.042940, 0.968881]];
const TRITAN: Matrix = [[1.255528, -0.076749, -0.178779], [-0.078411, 0.930809, 0.147602], [0.004733, 0.691367, 0.303900]];

/// The linear RGB of a colour as a kind of colour vision sees it (None: as it is).
fn seen(hex: &str, vision: Option<Matrix>) -> [f64; 3] {
    let (r, g, b) = hex_to_rgb(hex);
    let rgb = [to_linear(r), to_linear(g), to_linear(b)];
    match vision {
        None => rgb,
        Some(m) => m.map(|row| (row[0] * rgb[0] + row[1] * rgb[1] + row[2] * rgb[2]).clamp(0.0, 1.0)),
    }
}

/// CIELAB (D65) of a linear RGB.
fn lab([r, g, b]: [f64; 3]) -> [f64; 3] {
    let x = (0.4124 * r + 0.3576 * g + 0.1805 * b) / 0.95047;
    let y = 0.2126 * r + 0.7152 * g + 0.0722 * b;
    let z = (0.0193 * r + 0.1192 * g + 0.9505 * b) / 1.08883;
    let f = |t: f64| if t > 0.008856 { t.cbrt() } else { 7.787 * t + 16.0 / 116.0 };
    [116.0 * f(y) - 16.0, 500.0 * (f(x) - f(y)), 200.0 * (f(y) - f(z))]
}

/// The CIEDE2000 colour difference.
fn ciede2000([l1, a1, b1]: [f64; 3], [l2, a2, b2]: [f64; 3]) -> f64 {
    let c_mean = (a1.hypot(b1) + a2.hypot(b2)) / 2.0;
    let g = 0.5 * (1.0 - (c_mean.powi(7) / (c_mean.powi(7) + 25f64.powi(7))).sqrt());
    let (a1p, a2p) = ((1.0 + g) * a1, (1.0 + g) * a2);
    let (c1p, c2p) = (a1p.hypot(b1), a2p.hypot(b2));
    let hue = |b: f64, a: f64| b.atan2(a).to_degrees().rem_euclid(360.0);
    let (h1p, h2p) = (hue(b1, a1p), hue(b2, a2p));
    let mut dh = h2p - h1p;
    if c1p * c2p == 0.0 {
        dh = 0.0;
    } else if dh > 180.0 {
        dh -= 360.0;
    } else if dh < -180.0 {
        dh += 360.0;
    }
    let d_hp = 2.0 * (c1p * c2p).sqrt() * (dh / 2.0).to_radians().sin();
    let (lpm, cpm) = ((l1 + l2) / 2.0, (c1p + c2p) / 2.0);
    let hpm = if c1p * c2p == 0.0 {
        h1p + h2p
    } else if (h1p - h2p).abs() <= 180.0 {
        (h1p + h2p) / 2.0
    } else if h1p + h2p < 360.0 {
        (h1p + h2p + 360.0) / 2.0
    } else {
        (h1p + h2p - 360.0) / 2.0
    };
    let cos = |d: f64| d.to_radians().cos();
    let t = 1.0 - 0.17 * cos(hpm - 30.0) + 0.24 * cos(2.0 * hpm) + 0.32 * cos(3.0 * hpm + 6.0) - 0.20 * cos(4.0 * hpm - 63.0);
    let dtheta = 30.0 * (-((hpm - 275.0) / 25.0).powi(2)).exp();
    let rc = 2.0 * (cpm.powi(7) / (cpm.powi(7) + 25f64.powi(7))).sqrt();
    let sl = 1.0 + 0.015 * (lpm - 50.0).powi(2) / (20.0 + (lpm - 50.0).powi(2)).sqrt();
    let (sc, sh) = (1.0 + 0.045 * cpm, 1.0 + 0.015 * cpm * t);
    let rt = -(2.0 * dtheta).to_radians().sin() * rc;
    let (dl, dc, dhh) = ((l2 - l1) / sl, (c2p - c1p) / sc, d_hp / sh);
    (dl * dl + dc * dc + dhh * dhh + rt * dc * dhh).sqrt()
}
