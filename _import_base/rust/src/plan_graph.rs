//! The split of a job as a graph: what has to be done (nodes) and what has to come first (arrows).
//!
//! The planner writes it as a Mermaid flowchart: a form a model writes well, a person reads at a
//! glance, and other tools take as it is. Only the part that says "this, then that" is read:
//! `flowchart`/`graph`, nodes (`a["title"]`, `a[title]`, `a(title)`, `a((title))`, `a{title}`, `a`)
//! and arrows (`-->`, `---`, `==>`, `-.->`, with or without a label, `a --> b & c`, `a --> b --> c`).
//! Styling, subgraphs and the rest are skipped. An arrow `a --> b` means `b` starts after `a`.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::LazyLock;

use regex::Regex;

#[derive(Clone, Debug, PartialEq)]
pub struct PlanGraph {
    /// node id -> its title ('' when none), in the order first seen
    pub labels: Vec<(String, String)>,
    /// (from, to): `to` starts after `from`
    pub edges: Vec<(String, String)>,
}

static ARROW: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?:-{2,}>|={2,}>|-\.+->|-{3,}|--[xo]|~~~)").unwrap());
static LABELLED: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"--\s+[^>\-][^>]*?\s+-->").unwrap());
static PIPE_LABEL: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\|[^|]*\|").unwrap());
static SKIP: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)^(classdef|class|style|linkstyle|click|direction)\b").unwrap());
static CLASS_SUFFIX: LazyLock<Regex> = LazyLock::new(|| Regex::new(r":::[A-Za-z0-9_-]+\s*$").unwrap());
static NODE_ID: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^[A-Za-z0-9_]+$").unwrap());

impl PlanGraph {
    /// Reads `[text]`; None when no node is found in it.
    pub fn parse(text: &str) -> Option<PlanGraph> {
        Self::parse_raw(text).map(|(g, _)| g)
    }

    /// Node ids that have a self-loop (`a --> a`) in `[text]`.
    pub fn self_loops(text: &str) -> Vec<String> {
        Self::parse_raw(text).map_or_else(Vec::new, |(_, loops)| loops)
    }

    fn parse_raw(text: &str) -> Option<(PlanGraph, Vec<String>)> {
        let mut labels: Vec<(String, String)> = vec![];
        let mut edges: Vec<(String, String)> = vec![];
        let mut loops: Vec<String> = vec![];
        let mut seen = BTreeSet::new();
        let set_label = |labels: &mut Vec<(String, String)>, id: &str, label: &str| match labels.iter_mut().find(|(i, _)| i == id) {
            Some(entry) => {
                if !label.is_empty() {
                    entry.1 = label.to_string();
                }
            }
            None => labels.push((id.to_string(), label.to_string())),
        };
        for raw in split_statements(text) {
            let line = raw.trim();
            if line.is_empty() || line.starts_with("%%") || line.starts_with("```") {
                continue;
            }
            let lower = line.to_lowercase();
            if lower.starts_with("flowchart") || lower.starts_with("graph ") || lower == "graph" {
                continue;
            }
            if lower.starts_with("subgraph") || lower == "end" || SKIP.is_match(line) {
                continue;
            }
            let (masked, prefix, originals) = mask_quotes(line);
            let masked = LABELLED.replace_all(&masked, "-->");
            let masked = PIPE_LABEL.replace_all(&masked, " ");
            let mut previous: Option<Vec<String>> = None;
            for part in ARROW.split(&masked) {
                let mut ids = vec![];
                for piece in split_and(part) {
                    let restored = restore_quotes(piece.trim(), &prefix, &originals);
                    if let Some((id, label)) = node(restored.trim()) {
                        set_label(&mut labels, &id, &label);
                        ids.push(id);
                    }
                }
                if let Some(prev) = &previous {
                    for from in prev {
                        for to in &ids {
                            if from == to {
                                if !loops.contains(from) {
                                    loops.push(from.clone());
                                }
                            } else if seen.insert(format!("{from}>{to}")) {
                                edges.push((from.clone(), to.clone()));
                            }
                        }
                    }
                }
                if !ids.is_empty() {
                    previous = Some(ids);
                }
            }
        }
        (!labels.is_empty()).then_some((PlanGraph { labels, edges }, loops))
    }

    pub fn ids(&self) -> Vec<&str> {
        self.labels.iter().map(|(i, _)| i.as_str()).collect()
    }

    pub fn label(&self, id: &str) -> &str {
        self.labels.iter().find(|(i, _)| i == id).map_or("", |(_, l)| l.as_str())
    }

    /// The ids a node waits for.
    pub fn waits_for(&self, id: &str) -> Vec<String> {
        self.edges.iter().filter(|(_, t)| t == id).map(|(f, _)| f.clone()).collect()
    }

    /// A cycle when there is one (the ids on it), else None.
    pub fn cycle(&self) -> Option<Vec<String>> {
        let ids = self.ids();
        let n = ids.len();
        if n == 0 {
            return None;
        }
        let idx_of: BTreeMap<&str, usize> = ids.iter().enumerate().map(|(i, id)| (*id, i)).collect();
        let mut adj: Vec<Vec<usize>> = vec![vec![]; n];
        let mut self_loop = vec![false; n];
        for (f, t) in &self.edges {
            if let (Some(&u), Some(&v)) = (idx_of.get(f.as_str()), idx_of.get(t.as_str())) {
                if u == v {
                    self_loop[u] = true;
                } else {
                    adj[u].push(v);
                }
            }
        }
        let mut index = 0usize;
        let mut indices = vec![usize::MAX; n];
        let mut lowlink = vec![0usize; n];
        let mut on_stack = vec![false; n];
        let mut stack = vec![];
        let mut in_cycle = vec![false; n];

        #[allow(clippy::too_many_arguments)]
        fn strongconnect(
            v: usize,
            adj: &[Vec<usize>],
            index: &mut usize,
            indices: &mut [usize],
            lowlink: &mut [usize],
            on_stack: &mut [bool],
            stack: &mut Vec<usize>,
            in_cycle: &mut [bool],
        ) {
            indices[v] = *index;
            lowlink[v] = *index;
            *index += 1;
            stack.push(v);
            on_stack[v] = true;
            for &w in &adj[v] {
                if indices[w] == usize::MAX {
                    strongconnect(w, adj, index, indices, lowlink, on_stack, stack, in_cycle);
                    lowlink[v] = lowlink[v].min(lowlink[w]);
                } else if on_stack[w] {
                    lowlink[v] = lowlink[v].min(indices[w]);
                }
            }
            if lowlink[v] == indices[v] {
                let mut scc = vec![];
                loop {
                    let w = stack.pop().unwrap();
                    on_stack[w] = false;
                    scc.push(w);
                    if w == v {
                        break;
                    }
                }
                if scc.len() > 1 {
                    for w in scc {
                        in_cycle[w] = true;
                    }
                }
            }
        }

        for v in 0..n {
            if indices[v] == usize::MAX {
                strongconnect(v, &adj, &mut index, &mut indices, &mut lowlink, &mut on_stack, &mut stack, &mut in_cycle);
            }
        }
        let cyc: Vec<String> = (0..n).filter(|&i| in_cycle[i] || self_loop[i]).map(|i| ids[i].to_string()).collect();
        (!cyc.is_empty()).then_some(cyc)
    }

    /// The ids grouped into waves: everything in a wave can run in parallel once earlier waves complete.
    /// Empty for a graph with a cycle.
    pub fn waves(&self) -> Vec<Vec<String>> {
        if self.cycle().is_some() {
            return vec![];
        }
        let mut done: BTreeSet<String> = BTreeSet::new();
        let mut out: Vec<Vec<String>> = vec![];
        while done.len() < self.labels.len() {
            let ready: Vec<String> = self
                .labels
                .iter()
                .map(|(id, _)| id)
                .filter(|id| !done.contains(*id) && self.waits_for(id).iter().all(|d| done.contains(d)))
                .cloned()
                .collect();
            if ready.is_empty() {
                return vec![];
            }
            for id in &ready {
                done.insert(id.clone());
            }
            out.push(ready);
        }
        out
    }

    /// A Mermaid flowchart of tasks and their dependencies (when the planner did not draw one).
    pub fn from_tasks(tasks: &[(String, String, Vec<String>)]) -> String {
        let mut b = String::from("flowchart TD\n");
        for (id, title, _) in tasks {
            let safe = title.replace('"', "'").replace("\r\n", " ").replace(['\r', '\n'], " ");
            b.push_str(&format!("    {id}[\"{safe}\"]\n"));
        }
        for (id, _, deps) in tasks {
            for d in deps {
                b.push_str(&format!("    {d} --> {id}\n"));
            }
        }
        b
    }
}

fn split_statements(text: &str) -> Vec<&str> {
    let mut out = vec![];
    for line in text.split('\n') {
        let mut quoted = false;
        let mut start = 0usize;
        for (i, ch) in line.char_indices() {
            match ch {
                '"' => quoted = !quoted,
                ';' if !quoted => {
                    out.push(&line[start..i]);
                    start = i + 1;
                }
                _ => {}
            }
        }
        out.push(&line[start..]);
    }
    out
}

fn mask_quotes(line: &str) -> (String, String, Vec<String>) {
    let mut prefix = String::from("\u{FFFC}");
    while line.contains(&prefix) {
        prefix.push('_');
    }
    let mut masked = String::with_capacity(line.len());
    let mut originals = vec![];
    let mut chars = line.char_indices().peekable();
    while let Some((start, ch)) = chars.next() {
        if ch != '"' {
            masked.push(ch);
            continue;
        }
        let mut end = None;
        for (i, c) in chars.by_ref() {
            if c == '"' {
                end = Some(i + c.len_utf8());
                break;
            }
        }
        if let Some(e) = end {
            let idx = originals.len();
            originals.push(line[start..e].to_string());
            masked.push_str(&format!("{prefix}{idx}Q"));
        } else {
            masked.push_str(&line[start..]);
            break;
        }
    }
    (masked, prefix, originals)
}

fn restore_quotes(s: &str, prefix: &str, originals: &[String]) -> String {
    if originals.is_empty() {
        return s.to_string();
    }
    let mut out = s.to_string();
    for (i, orig) in originals.iter().enumerate() {
        let token = format!("{prefix}{i}Q");
        if out.contains(&token) {
            out = out.replace(&token, orig);
        }
    }
    out
}

/// `b & c` -> `b`, `c`, without splitting inside quotes or brackets.
fn split_and(text: &str) -> Vec<String> {
    let mut out = vec![];
    let mut depth = 0i32;
    let mut quoted = false;
    let mut cur = String::new();
    for ch in text.chars() {
        match ch {
            '"' => quoted = !quoted,
            '[' | '(' | '{' if !quoted => depth += 1,
            ']' | ')' | '}' if !quoted => depth -= 1,
            '&' if !quoted && depth == 0 => {
                out.push(std::mem::take(&mut cur));
                continue;
            }
            _ => {}
        }
        cur.push(ch);
    }
    out.push(cur);
    out
}

fn node(raw: &str) -> Option<(String, String)> {
    const DELIMS: [(&str, &str); 9] =
        [("((", "))"), ("([", "])"), ("[[", "]]"), ("[(", ")]"), ("{{", "}}"), ("[", "]"), ("(", ")"), ("{", "}"), (">", "]")];
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    let text = CLASS_SUFFIX.replace(trimmed, "");
    let text = text.trim();
    let shape = text.find(['[', '(', '{', '>']);
    let id = match shape {
        Some(pos) => text[..pos].trim(),
        None => text,
    };
    if !NODE_ID.is_match(id) {
        return None;
    }
    let Some(pos) = shape else {
        return Some((id.to_string(), String::new()));
    };
    let shape_str = text[pos..].trim();
    let inner = DELIMS
        .iter()
        .find_map(|(open, close)| shape_str.strip_prefix(open).and_then(|rest| rest.strip_suffix(close)))
        .unwrap_or_else(|| shape_str.trim_start_matches(['[', '(', '{', '>']).trim_end_matches([']', ')', '}']));
    let mut label = inner.trim();
    if label.len() >= 2 && label.starts_with('"') && label.ends_with('"') {
        label = &label[1..label.len() - 1];
    }
    let clean = label.replace("<br/>", " ").replace("<br>", " ").trim().to_string();
    Some((id.to_string(), clean))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_nodes_arrows_chains_and_groups() {
        let g = PlanGraph::parse(
            "```mermaid\nflowchart TD\n  a[\"Model\"] --> d[\"Screen\"]\n  b[API] & c(Settings) --> d\n  d -->|then| e{Tests}\n  style a fill:#fff\n```",
        )
        .unwrap();
        assert_eq!(g.ids(), vec!["a", "d", "b", "c", "e"]);
        assert_eq!(g.label("c"), "Settings");
        assert_eq!(g.label("e"), "Tests");
        assert_eq!(g.waits_for("d"), vec!["a", "b", "c"]);
        assert_eq!(g.waits_for("e"), vec!["d"]);
        assert!(g.cycle().is_none());
        assert_eq!(g.waves(), vec![vec!["a", "b", "c"], vec!["d"], vec!["e"]]);
    }

    #[test]
    fn supports_double_parens_br_and_class_suffix() {
        let g = PlanGraph::parse("flowchart TD\n  a[\"OK\"]:::done --> i((Two<br/>Lines))").unwrap();
        assert_eq!(g.label("a"), "OK");
        assert_eq!(g.label("i"), "Two Lines");
        assert_eq!(g.edges, vec![("a".into(), "i".into())]);
    }

    #[test]
    fn labelled_arrows_and_chains() {
        let g = PlanGraph::parse("graph LR\na -- uses --> b --> c\nc -.-> d\nd ==> e").unwrap();
        assert_eq!(g.edges.len(), 4);
        assert_eq!(g.waits_for("e"), vec!["d"]);
    }

    #[test]
    fn finds_cycles() {
        let g = PlanGraph::parse("flowchart TD\na --> b\nb --> c\nc --> a\nx").unwrap();
        let mut c = g.cycle().unwrap();
        c.sort();
        assert_eq!(c, vec!["a", "b", "c"]);
        assert!(g.waves().is_empty());
    }

    #[test]
    fn nothing_readable_is_none() {
        assert!(PlanGraph::parse("flowchart TD\n%% nothing").is_none());
    }

    #[test]
    fn draws_tasks_back_into_mermaid() {
        let text = PlanGraph::from_tasks(&[("a".into(), "A".into(), vec![]), ("b".into(), "B \"x\"".into(), vec!["a".into()])]);
        let g = PlanGraph::parse(&text).unwrap();
        assert_eq!(g.waits_for("b"), vec!["a"]);
        assert_eq!(g.label("b"), "B 'x'");
    }

    #[test]
    fn quoted_pipes_arrows_semicolons_hyphen_classes_and_parens() {
        let g = PlanGraph::parse("flowchart TD\n  a[\"a | b\"]:::my-class --> b[\"x --> y\"]\n  b --> c[Call foo(bar)]").unwrap();
        assert_eq!(g.ids(), vec!["a", "b", "c"]);
        assert_eq!(g.label("a"), "a | b");
        assert_eq!(g.label("b"), "x --> y");
        assert_eq!(g.label("c"), "Call foo(bar)");
        assert_eq!(g.edges, vec![("a".into(), "b".into()), ("b".into(), "c".into())]);

        let text = PlanGraph::from_tasks(&[("a".into(), "Step 1; init".into(), vec![]), ("b".into(), "Step 2".into(), vec!["a".into()])]);
        let rt = PlanGraph::parse(&text).unwrap();
        assert_eq!(rt.label("a"), "Step 1; init");
        assert_eq!(rt.label("b"), "Step 2");
        assert_eq!(rt.edges, vec![("a".into(), "b".into())]);

        let nl = PlanGraph::from_tasks(&[
            ("a".into(), "Line 1\nLine 2".into(), vec![]),
            ("b".into(), "Line 3\r\nLine 4".into(), vec!["a".into()]),
        ]);
        let rt_nl = PlanGraph::parse(&nl).unwrap();
        assert_eq!(rt_nl.label("a"), "Line 1 Line 2");
        assert_eq!(rt_nl.label("b"), "Line 3 Line 4");
        assert_eq!(rt_nl.edges, vec![("a".into(), "b".into())]);
    }

    #[test]
    fn cycle_excludes_acyclic_downstream_nodes() {
        let g = PlanGraph::parse("flowchart TD\n  a --> b\n  b --> a\n  a --> x").unwrap();
        let mut c = g.cycle().unwrap();
        c.sort();
        assert_eq!(c, vec!["a", "b"]);
    }
}
