//! Split coding mode `delegate`: the planner's jobs carried out by developer models.
//!
//! Jobs with nothing to wait for start at once on the least busy developer model; a job that waits
//! gets the results it waited for; a failed job's dependants are not run; a model that fails hands
//! its job to one it has not tried; a developer that asks a question is told once to decide itself.

use std::collections::{BTreeMap, HashMap};
use std::sync::LazyLock;
use std::time::Duration;

use regex::Regex;
use serde_json::{Map, Value};
use tokio::task::JoinSet;
use tokio_util::sync::CancellationToken;

use crate::llm::{self, ChatRequest, Message};
use crate::plan_graph::PlanGraph;
use crate::prompt;
use crate::provider::ProviderConfig;

#[derive(Clone, Debug, PartialEq)]
pub struct Task {
    pub id: String,
    pub title: String,
    pub instructions: String,
    pub depends_on: Vec<String>,
    pub files: Vec<String>,
}

/// The two rounds of a `delegate` call when the parts are investigated first.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Phase {
    /// each developer looks into its part and reports; nothing is written
    Investigate,
    /// each developer writes its part (after the user answered the design)
    Build,
}

#[derive(Clone, Debug, PartialEq)]
pub struct DelegateArgs {
    pub plan: String,
    pub summary: String,
    pub tasks: Vec<Task>,
    pub revise: Option<(String, String)>,
    /// the round the planner asked for; None: the settings decide
    pub phase: Option<Phase>,
    /// how many parts the planner wants to run at the same time (the 分担数)
    pub workers: Option<usize>,
}

/// What a developer is told in the investigation round.
pub const INVESTIGATOR: &str = "You are a developer on a team, in the investigation round. Look into exactly the part you are given, using the plan's decisions, and report. Do not write the implementation yet: it is built after the user approves the design.
Write a short report with these headings:
- What to do: the changes your part needs, step by step.
- Files: the files you would write or change, and the functions or classes in them.
- Interfaces: the names, signatures and data formats the other parts must agree on with yours.
- Risks and open points: what could go wrong, and any decision the plan did not make (make the most reasonable choice and say it).
- Size: small, medium or large, and whether your part should be split further or given more workers.
Nobody is available to answer you: decide yourself. Reply in the user's language.";

/// What the planner is told about the two rounds while the parts are investigated first.
pub fn rounds_instructions(max_workers: usize) -> String {
    format!(
        "# Investigate first
For anything bigger, work in rounds:
1. Design it and choose the number of parts that run at the same time (workers, at most {max_workers}). Call delegate with phase \"investigate\": each developer looks into its part and reports. You get every report together, once all are done.
2. Combine the reports into the design and show it to the user: the diagram, what each part does, the risks, and the number of workers. Then ask with ask_user whether to build it (options such as Build it / Change the design, with free input), and wait for the answer.
3. If the user wants changes, revise the design and investigate again. If the user approves, call delegate with phase \"build\" with the same task ids, so each developer gets its own report.
delegate with phase \"build\" is refused until the user has answered after the last investigation."
    )
}

/// Which round a call runs, or why it is refused: a build waits for an investigation and for the user's
/// answer after it when [investigate_first] is on.
pub fn round(args: &DelegateArgs, investigate_first: bool, store: &Store) -> Result<Phase, String> {
    let investigate = args.phase == Some(Phase::Investigate) || (args.phase.is_none() && investigate_first && !store.approved());
    if investigate {
        return Ok(Phase::Investigate);
    }
    if investigate_first && args.revise.is_none() {
        if !store.investigated() {
            return Err("Not built: investigate first. Call delegate with phase \"investigate\" (the same tasks), show the user the design made of the reports, and ask with ask_user whether to build it.".into());
        }
        if !store.approved() {
            return Err("Not built: the user has not answered since the reports came. Show the design and ask with ask_user whether to build it (or what to change), and wait for the answer.".into());
        }
    }
    Ok(Phase::Build)
}

fn strings(v: Option<&Value>) -> Vec<String> {
    v.and_then(Value::as_array)
        .map(|a| a.iter().filter_map(Value::as_str).map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).collect())
        .unwrap_or_default()
}

/// Reads and checks a `delegate` call; `Err` says what to write differently.
pub fn parse(a: &Map<String, Value>, max_tasks: usize) -> Result<DelegateArgs, String> {
    let revise = match a.get("revise") {
        Some(Value::Object(r)) => {
            let id = r.get("id").and_then(Value::as_str).unwrap_or("").trim().to_string();
            let fb = r.get("feedback").and_then(Value::as_str).unwrap_or("").trim().to_string();
            if id.is_empty() || fb.is_empty() {
                return Err("revise needs an id (such as d1) and feedback".into());
            }
            Some((id, fb))
        }
        _ => None,
    };
    let phase = match a.get("phase") {
        None | Some(Value::Null) => None,
        Some(Value::String(p)) => match p.trim().to_lowercase().as_str() {
            "" => None,
            "investigate" => Some(Phase::Investigate),
            "build" => Some(Phase::Build),
            _ => return Err("phase must be investigate or build".into()),
        },
        Some(_) => return Err("phase must be investigate or build".into()),
    };
    let workers = match a.get("workers") {
        None | Some(Value::Null) => None,
        Some(v) => match v.as_u64() {
            Some(n) if n >= 1 => Some(n as usize),
            _ => return Err("workers must be a whole number of 1 or more".into()),
        },
    };
    let plan = a.get("plan").and_then(Value::as_str).unwrap_or("").to_string();
    let summary = a.get("summary").and_then(Value::as_str).unwrap_or("").to_string();
    let mut tasks = vec![];
    for t in a.get("tasks").and_then(Value::as_array).into_iter().flatten() {
        let id = t.get("id").and_then(Value::as_str).unwrap_or("").trim().to_string();
        let instructions = t.get("instructions").and_then(Value::as_str).unwrap_or("").trim().to_string();
        if id.is_empty() || !id.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') {
            return Err(format!("task id \"{id}\" must use only letters, digits and _ (the same id as the graph node)"));
        }
        if instructions.is_empty() {
            return Err(format!("task {id} has no instructions"));
        }
        if tasks.iter().any(|x: &Task| x.id == id) {
            return Err(format!("task id {id} is used more than once"));
        }
        let raw_title = t.get("title").and_then(Value::as_str).unwrap_or("").trim();
        let title = if raw_title.is_empty() { id.clone() } else { raw_title.to_string() };
        tasks.push(Task { title, id, instructions, depends_on: strings(t.get("depends_on")), files: strings(t.get("files")) });
    }
    if revise.is_some() {
        return Ok(DelegateArgs { plan, summary, tasks: vec![], revise, phase, workers });
    }
    if tasks.is_empty() {
        return Err("tasks is empty (split a large request into small tasks)".into());
    }
    if tasks.len() > max_tasks {
        return Err(format!(
            "too many tasks: {} (the limit per call is {max_tasks}). Merge them or split them over two calls",
            tasks.len()
        ));
    }
    let ids: Vec<String> = tasks.iter().map(|t| t.id.clone()).collect();
    if !plan.trim().is_empty() {
        let Some(graph) = PlanGraph::parse(&plan) else {
            return Err("cannot read the Mermaid graph in plan (write flowchart TD, nodes as id[\"title\"], arrows as a --> b)".into());
        };
        for id in graph.ids() {
            if !ids.iter().any(|t| t == id) {
                return Err(format!("graph node {id} has no matching task (use the same ids in the graph and the tasks)"));
            }
        }
        let loops = PlanGraph::self_loops(&plan);
        if !loops.is_empty() {
            return Err(format!("the task dependencies form a cycle ({}). Rewrite them so the order is clear", loops.join(" → ")));
        }
        for t in tasks.iter_mut() {
            for d in graph.waits_for(&t.id) {
                if !t.depends_on.contains(&d) {
                    t.depends_on.push(d);
                }
            }
        }
    }
    for t in &tasks {
        for d in &t.depends_on {
            if !ids.contains(d) {
                return Err(format!("task {} waits for {d}, which is not a task", t.id));
            }
        }
    }
    let edges: Vec<(String, String)> = tasks.iter().flat_map(|t| t.depends_on.iter().map(move |d| (d.clone(), t.id.clone()))).collect();
    let g = PlanGraph { labels: tasks.iter().map(|t| (t.id.clone(), t.title.clone())).collect(), edges };
    if let Some(cycle) = g.cycle() {
        return Err(format!("the task dependencies form a cycle ({}). Rewrite them so the order is clear", cycle.join(" → ")));
    }
    let plan = if plan.trim().is_empty() {
        PlanGraph::from_tasks(&tasks.iter().map(|t| (t.id.clone(), t.title.clone(), t.depends_on.clone())).collect::<Vec<_>>())
    } else {
        plan
    };
    Ok(DelegateArgs { plan, summary, tasks, revise: None, phase, workers })
}

/// The text of a developer's question, or None when `[answer]` is not one.
pub fn question_in(answer: &str) -> Option<String> {
    static Q: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?is)^question\s*[:：]\s*(.+)$").unwrap());
    Q.captures(answer.trim()).map(|c| c[1].trim().to_string()).filter(|q| !q.is_empty())
}

/// The files a developer wrote: a `File: path` line, then a fenced block.
pub fn files_in(answer: &str) -> Vec<(String, String)> {
    static FILE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^\s*(?:\*\*)?File\s*[:：]\s*`?([^\s`*]+)`?(?:\*\*)?\s*$").unwrap());
    let lines: Vec<&str> = answer.lines().collect();
    let mut out: Vec<(String, String)> = vec![];
    let mut i = 0;
    while i < lines.len() {
        if let Some(c) = FILE.captures(lines[i]) {
            let path = c[1].to_string();
            // the next fence, within a few lines
            let mut j = i + 1;
            while j < lines.len() && j <= i + 3 && !lines[j].trim_start().starts_with("```") {
                j += 1;
            }
            if j < lines.len() && lines[j].trim_start().starts_with("```") {
                let fence: String = lines[j].trim_start().chars().take_while(|c| *c == '`').collect();
                let mut body = vec![];
                let mut k = j + 1;
                while k < lines.len() && !(lines[k].trim_start().starts_with(&fence) && lines[k].trim().chars().all(|c| c == '`')) {
                    body.push(lines[k]);
                    k += 1;
                }
                let mut content = body.join("\n");
                content.push('\n');
                out.retain(|(p, _)| *p != path);
                out.push((path, content));
                i = k + 1;
                continue;
            }
        }
        i += 1;
    }
    out
}

/// What a developer is asked for one job; `[given]`: (result id, title, answer) of the jobs it waited for.
pub fn developer_task(summary: &str, task: &Task, given: &[(String, String, String)]) -> String {
    developer_task_with_report(summary, task, given, "")
}

/// [developer_task] with the developer's own report of the investigation the user approved ([report]; empty: none).
pub fn developer_task_with_report(summary: &str, task: &Task, given: &[(String, String, String)], report: &str) -> String {
    let mut b = String::new();
    if !summary.trim().is_empty() {
        b.push_str(&format!("# The plan (shared by every task)\n{}\n\n", summary.trim()));
    }
    for (id, title, answer) in given {
        b.push_str(&format!("# Result of the job you waited for: {id} — {title}\n{}\n\n", answer.trim()));
    }
    if !report.trim().is_empty() {
        b.push_str(&format!("# Your own investigation report (the user approved the design made of it)\n{}\n\n", report.trim()));
    }
    b.push_str(&format!("# Your task: {}\n{}", task.title, task.instructions.trim()));
    if !task.files.is_empty() {
        b.push_str(&format!("\n\nFiles to write: {}", task.files.join(", ")));
    }
    b
}

/// One developer model, ready to be asked.
#[derive(Clone)]
pub struct Developer {
    pub reference: String,
    pub provider: ProviderConfig,
    pub model: String,
    pub api_key: Option<String>,
    pub max_tokens: Option<u32>,
    pub temperature: Option<f64>,
}

#[derive(Clone, Debug)]
pub struct JobResult {
    /// d1, d2 … (what revise names)
    pub id: String,
    pub task: Task,
    pub answer: String,
    pub ok: bool,
    pub model: String,
    pub conversation: Vec<Message>,
    pub summary: String,
}

/// The results so far (for revise), at most 200.
#[derive(Default)]
pub struct Store {
    pub results: Vec<JobResult>,
    pub next: usize,
    /// how many times the user has written or answered in this conversation (it only grows)
    pub inputs: u64,
    /// the reports of the last investigation, by the planner's task id
    pub reports: BTreeMap<String, String>,
    /// [inputs] when the last investigation ended; None before the first one
    pub reported_at: Option<u64>,
}

impl Store {
    /// An investigation has ended in this conversation.
    pub fn investigated(&self) -> bool {
        self.reported_at.is_some()
    }

    /// The user has written or answered since the last investigation ended.
    pub fn approved(&self) -> bool {
        self.reported_at.is_some_and(|at| self.inputs > at)
    }

    /// Keeps the reports of an investigation that just ended (the parts that failed have none).
    pub fn keep_reports(&mut self, results: &[JobResult]) {
        self.reports = results.iter().filter(|r| r.ok).map(|r| (r.task.id.clone(), r.answer.clone())).collect();
        self.reported_at = Some(self.inputs);
    }

    pub fn take_id(&mut self) -> String {
        self.next += 1;
        format!("d{}", self.next)
    }
    pub fn keep(&mut self, r: JobResult) {
        self.results.push(r);
        if self.results.len() > 200 {
            self.results.remove(0);
        }
    }
    pub fn get(&self, id: &str) -> Option<&JobResult> {
        self.results.iter().find(|r| r.id == id)
    }
}

/// Progress notifications for callers.
pub trait Progress: Send + Sync {
    fn status(&self, done: usize, total: usize, working: &[String]);
    fn finished(&self, result: &JobResult);
    fn request(&self);
}

pub struct Limits {
    /// jobs one developer model runs at the same time
    pub parallel: usize,
    /// jobs that run at the same time over all the models (the 分担数); 0: no cap but [parallel]
    pub workers: usize,
    pub idle_timeout: Duration,
    /// the round the jobs run in (an investigation writes nothing and uses [INVESTIGATOR])
    pub phase: Phase,
}

pub async fn ask(
    client: reqwest::Client,
    dev: Developer,
    conversation: Vec<Message>,
    cancel: CancellationToken,
    idle: Duration,
) -> Result<String, String> {
    ask_as(client, dev, prompt::DEVELOPER, conversation, cancel, idle).await
}

/// [ask] with the developer's instructions given ([prompt::DEVELOPER] or [INVESTIGATOR]).
pub async fn ask_as(
    client: reqwest::Client,
    dev: Developer,
    system: &'static str,
    conversation: Vec<Message>,
    cancel: CancellationToken,
    idle: Duration,
) -> Result<String, String> {
    let req = ChatRequest {
        provider: &dev.provider,
        model: &dev.model,
        api_key: dev.api_key.clone(),
        system: system.to_string(),
        messages: &conversation,
        tools: &[],
        temperature: dev.temperature,
        top_p: None,
        max_tokens: dev.max_tokens,
        extra: Map::new(),
        cache_key: None,
        pass_reasoning: false,
    };
    let mut ignore = |_e: llm::StreamEvent| {};
    match llm::stream_chat(&client, &req, &mut ignore, &cancel, idle).await {
        Ok(c) if !c.text.trim().is_empty() => Ok(c.text),
        Ok(c) if c.finish_reason.as_deref() == Some("length") => Err("thinking used up the output limit (raise the max tokens)".into()),
        Ok(_) => Err("the answer was empty".into()),
        Err(e) => Err(e.message),
    }
}

struct Running {
    task: usize,
    dev: usize,
    asked_to_decide: bool,
    conversation: Vec<Message>,
}

/// Runs the jobs of `[args]` on `[devs]`; the results in task order.
pub async fn run(
    args: &DelegateArgs,
    devs: &[Developer],
    store: &mut Store,
    client: &reqwest::Client,
    cancel: &CancellationToken,
    limits: &Limits,
    progress: &dyn Progress,
) -> Vec<JobResult> {
    if let Some((id, feedback)) = &args.revise {
        return revise(id, feedback, devs, store, client, cancel, limits, progress).await.into_iter().collect();
    }
    let n = args.tasks.len();
    let mut results: Vec<Option<JobResult>> = vec![None; n];
    let mut tried: Vec<Vec<usize>> = vec![vec![]; n];
    let mut started = vec![false; n];
    let mut active = vec![0usize; devs.len()];
    let mut set: JoinSet<(Running, Result<String, String>)> = JoinSet::new();
    let index: HashMap<&str, usize> = args.tasks.iter().enumerate().map(|(i, t)| (t.id.as_str(), i)).collect();
    let cap = limits.parallel.max(1);
    let total = if limits.workers == 0 { usize::MAX } else { limits.workers };
    let investigate = limits.phase == Phase::Investigate;
    let system = if investigate { INVESTIGATOR } else { prompt::DEVELOPER };

    loop {
        // start what can start
        for i in 0..n {
            if started[i] {
                continue;
            }
            let deps: Vec<usize> = args.tasks[i].depends_on.iter().filter_map(|d| index.get(d.as_str()).copied()).collect();
            if deps.iter().any(|d| results[*d].is_none()) {
                continue;
            }
            if let Some(failed) = deps.iter().find(|d| !results[**d].as_ref().unwrap().ok) {
                let f = results[*failed].as_ref().unwrap();
                started[i] = true;
                let r = JobResult {
                    id: store.take_id(),
                    task: args.tasks[i].clone(),
                    answer: format!("not run because the earlier job {} ({}) failed", f.id, f.task.title),
                    ok: false,
                    model: String::new(),
                    conversation: vec![],
                    summary: args.summary.clone(),
                };
                progress.finished(&r);
                results[i] = Some(r);
                continue;
            }
            if active.iter().sum::<usize>() >= total {
                continue;
            }
            let Some(dev) = (0..devs.len()).filter(|d| active[*d] < cap && !tried[i].contains(d)).min_by_key(|d| active[*d]) else {
                continue;
            };
            let given: Vec<(String, String, String)> = deps
                .iter()
                .map(|d| {
                    let r = results[*d].as_ref().unwrap();
                    (r.id.clone(), r.task.title.clone(), r.answer.clone())
                })
                .collect();
            // a part that is built gets its own report of the approved investigation
            let report = if investigate { "" } else { store.reports.get(&args.tasks[i].id).map(String::as_str).unwrap_or("") };
            let conversation = vec![Message::user(developer_task_with_report(&args.summary, &args.tasks[i], &given, report))];
            started[i] = true;
            tried[i].push(dev);
            active[dev] += 1;
            progress.request();
            let run = Running { task: i, dev, asked_to_decide: false, conversation: conversation.clone() };
            let (c, d, k, idle) = (client.clone(), devs[dev].clone(), cancel.clone(), limits.idle_timeout);
            set.spawn(async move { (run, ask_as(c, d, system, conversation, k, idle).await) });
        }
        let done = results.iter().filter(|r| r.is_some()).count();
        if done == n {
            break;
        }
        let working: Vec<String> = (0..n).filter(|i| started[*i] && results[*i].is_none()).map(|i| args.tasks[i].title.clone()).collect();
        progress.status(done, n, &working);
        let joined = tokio::select! {
            _ = cancel.cancelled() => { set.abort_all(); break; }
            j = set.join_next() => j,
        };
        let Some(Ok((mut run, answer))) = joined else {
            if set.is_empty() {
                break;
            }
            continue;
        };
        active[run.dev] -= 1;
        let i = run.task;
        let finish = |ok: bool, answer: String, run: &Running, store: &mut Store| JobResult {
            id: store.take_id(),
            task: args.tasks[run.task].clone(),
            answer,
            ok,
            model: devs[run.dev].reference.clone(),
            conversation: run.conversation.clone(),
            summary: args.summary.clone(),
        };
        match answer {
            Ok(text) => match question_in(&text) {
                Some(_q) if !run.asked_to_decide => {
                    run.conversation.push(Message::Assistant { content: text, reasoning: None, tool_calls: vec![] });
                    run.conversation.push(Message::user(prompt::DECIDE_YOURSELF));
                    run.asked_to_decide = true;
                    active[run.dev] += 1;
                    progress.request();
                    let conv = run.conversation.clone();
                    let (c, d, k, idle) = (client.clone(), devs[run.dev].clone(), cancel.clone(), limits.idle_timeout);
                    set.spawn(async move { (run, ask_as(c, d, system, conv, k, idle).await) });
                }
                Some(q) => {
                    let r = finish(false, format!("the coding model asked a question (even after being told to decide): {q}"), &run, store);
                    progress.finished(&r);
                    results[i] = Some(r);
                }
                None => {
                    run.conversation.push(Message::Assistant { content: text.clone(), reasoning: None, tool_calls: vec![] });
                    let r = finish(true, text, &run, store);
                    progress.finished(&r);
                    results[i] = Some(r);
                }
            },
            Err(e) => {
                // the job goes to a model it has not tried, once
                let other = (0..devs.len()).filter(|d| !tried[i].contains(d)).min_by_key(|d| active[*d]);
                match other {
                    Some(dev) if tried[i].len() < 2 => {
                        tried[i].push(dev);
                        active[dev] += 1;
                        progress.request();
                        let conv = vec![run.conversation[0].clone()];
                        let next = Running { task: i, dev, asked_to_decide: false, conversation: conv.clone() };
                        let (c, d, k, idle) = (client.clone(), devs[dev].clone(), cancel.clone(), limits.idle_timeout);
                        set.spawn(async move { (next, ask_as(c, d, system, conv, k, idle).await) });
                    }
                    _ => {
                        let r = finish(false, format!("failed: {e}"), &run, store);
                        progress.finished(&r);
                        results[i] = Some(r);
                    }
                }
            }
        }
    }
    let out: Vec<JobResult> = results.into_iter().flatten().collect();
    for r in &out {
        store.keep(r.clone());
    }
    if investigate && !cancel.is_cancelled() {
        store.keep_reports(&out);
    }
    out
}

#[allow(clippy::too_many_arguments)]
pub async fn revise(
    id: &str,
    feedback: &str,
    devs: &[Developer],
    store: &mut Store,
    client: &reqwest::Client,
    cancel: &CancellationToken,
    limits: &Limits,
    progress: &dyn Progress,
) -> Option<JobResult> {
    let earlier = store.get(id)?.clone();
    let dev = devs.iter().position(|d| d.reference == earlier.model).unwrap_or(0);
    let mut conversation = earlier.conversation.clone();
    if conversation.is_empty() {
        conversation.push(Message::user(developer_task(&earlier.summary, &earlier.task, &[])));
        conversation.push(Message::Assistant { content: earlier.answer.clone(), reasoning: None, tool_calls: vec![] });
    }
    conversation.push(Message::user(prompt::correction(feedback)));
    progress.request();
    progress.status(0, 1, std::slice::from_ref(&earlier.task.title));
    let system = if limits.phase == Phase::Investigate { INVESTIGATOR } else { prompt::DEVELOPER };
    let answer = ask_as(client.clone(), devs[dev].clone(), system, conversation.clone(), cancel.clone(), limits.idle_timeout).await;
    let (ok, text) = match answer {
        Ok(t) => (true, t),
        Err(e) => (false, format!("failed: {e}")),
    };
    if ok {
        conversation.push(Message::Assistant { content: text.clone(), reasoning: None, tool_calls: vec![] });
    }
    let r = JobResult {
        id: store.take_id(),
        task: earlier.task.clone(),
        answer: text,
        ok,
        model: devs[dev].reference.clone(),
        conversation,
        summary: earlier.summary.clone(),
    };
    progress.finished(&r);
    store.keep(r.clone());
    if limits.phase == Phase::Investigate && r.ok {
        store.reports.insert(r.task.id.clone(), r.answer.clone());
    }
    Some(r)
}

/// What the planner reads back: each result with its id, cut to `[chars]`.
pub fn report(results: &[JobResult], chars: usize, written: &BTreeMap<String, Vec<String>>) -> String {
    if results.is_empty() {
        return "no results (stopped, or the revise id was not found)".into();
    }
    let mut b = String::new();
    for r in results {
        let state = if r.ok { "ok" } else { "failed" };
        b.push_str(&format!(
            "## {} — {} (task {}, {state}, {})\n",
            r.id,
            r.task.title,
            r.task.id,
            if r.model.is_empty() { "-" } else { &r.model }
        ));
        if let Some(files) = written.get(&r.id)
            && !files.is_empty()
        {
            b.push_str(&format!("Files written: {}\n", files.join(", ")));
        }
        b.push_str(&crate::clip_middle(r.answer.trim(), chars));
        b.push_str("\n\n");
    }
    if results.iter().all(|r| !r.ok) {
        b.push_str("Every job failed. Do the work yourself, or split it into simpler jobs.\n");
    }
    b
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn args(v: Value) -> Map<String, Value> {
        v.as_object().unwrap().clone()
    }

    #[test]
    fn parse_joins_the_graph_and_depends_on() {
        let a = args(json!({
            "plan": "flowchart TD\n a[\"Model\"] --> c[\"Screen\"]\n b[\"API\"]",
            "tasks": [
                {"id":"a","title":"Model","instructions":"x"},
                {"id":"b","title":"API","instructions":"y"},
                {"id":"c","title":"Screen","instructions":"z","depends_on":["b"]}
            ]
        }));
        let d = parse(&a, 8).unwrap();
        assert_eq!(d.tasks[2].depends_on, vec!["b", "a"]);
    }

    #[test]
    fn parse_refuses_what_cannot_run() {
        let cyc =
            args(json!({"tasks":[{"id":"a","instructions":"x","depends_on":["b"]},{"id":"b","instructions":"y","depends_on":["a"]}]}));
        assert!(parse(&cyc, 8).unwrap_err().contains("cycle"));
        let unknown = args(json!({"plan":"flowchart TD\nq --> a","tasks":[{"id":"a","instructions":"x"}]}));
        assert!(parse(&unknown, 8).unwrap_err().contains("node q"));
        let many = args(json!({"tasks":[{"id":"a","instructions":"x"},{"id":"b","instructions":"y"}]}));
        assert!(parse(&many, 1).unwrap_err().contains("limit per call is 1"));
        let empty = args(json!({"tasks":[{"id":"a","instructions":""}]}));
        assert!(parse(&empty, 8).is_err());
        let revise = args(json!({"revise":{"id":"d2","feedback":"fix"}}));
        assert_eq!(parse(&revise, 8).unwrap().revise, Some(("d2".into(), "fix".into())));
        let self_loop = args(json!({"plan":"flowchart TD\na --> a","tasks":[{"id":"a","instructions":"x"}]}));
        assert!(parse(&self_loop, 8).unwrap_err().contains("cycle"));
        let empty_title = args(json!({"tasks":[{"id":"a","title":"   ","instructions":"x"}]}));
        assert_eq!(parse(&empty_title, 8).unwrap().tasks[0].title, "a");
    }

    #[test]
    fn questions_and_files_are_read() {
        assert_eq!(question_in("QUESTION: which db?"), Some("which db?".into()));
        assert_eq!(question_in("here is code\nQUESTION: x"), None);
        let ans = "File: src/a.rs\n```rust\nfn a() {}\n```\nsome text\n**File: `web/index.html`**\n\n```html\n<p>x</p>\n```\n";
        assert_eq!(files_in(ans), vec![("src/a.rs".into(), "fn a() {}\n".into()), ("web/index.html".into(), "<p>x</p>\n".into())]);
    }

    #[test]
    fn parse_reads_the_round_and_the_workers() {
        let a = args(json!({"phase": "Investigate", "workers": 3, "tasks": [{"id":"a","instructions":"x"}]}));
        let d = parse(&a, 8).unwrap();
        assert_eq!((d.phase, d.workers), (Some(Phase::Investigate), Some(3)));
        let d = parse(&args(json!({"tasks": [{"id":"a","instructions":"x"}]})), 8).unwrap();
        assert_eq!((d.phase, d.workers), (None, None));
        assert!(parse(&args(json!({"phase": "ship", "tasks": [{"id":"a","instructions":"x"}]})), 8).unwrap_err().contains("phase"));
        assert!(parse(&args(json!({"workers": 0, "tasks": [{"id":"a","instructions":"x"}]})), 8).unwrap_err().contains("workers"));
        assert!(parse(&args(json!({"workers": 1.5, "tasks": [{"id":"a","instructions":"x"}]})), 8).is_err());
    }

    fn call(phase: Option<Phase>) -> DelegateArgs {
        DelegateArgs { plan: String::new(), summary: String::new(), tasks: vec![], revise: None, phase, workers: None }
    }

    #[test]
    fn a_build_waits_for_an_investigation_and_the_users_answer() {
        let mut store = Store::default();
        // investigate first: an unnamed round is an investigation until the user answered one
        assert_eq!(round(&call(None), true, &store), Ok(Phase::Investigate));
        assert!(round(&call(Some(Phase::Build)), true, &store).unwrap_err().contains("investigate first"));
        store.inputs = 2;
        let r = |ok: bool, id: &str| JobResult {
            id: "d1".into(),
            task: Task { id: id.into(), title: id.into(), instructions: "x".into(), depends_on: vec![], files: vec![] },
            answer: format!("report of {id}"),
            ok,
            model: String::new(),
            conversation: vec![],
            summary: String::new(),
        };
        store.keep_reports(&[r(true, "a"), r(false, "b")]);
        assert_eq!(store.reports.keys().collect::<Vec<_>>(), vec!["a"], "a failed part has no report");
        assert!(store.investigated() && !store.approved());
        assert!(round(&call(Some(Phase::Build)), true, &store).unwrap_err().contains("has not answered"));
        assert_eq!(round(&call(None), true, &store), Ok(Phase::Investigate));
        store.inputs += 1;
        assert!(store.approved());
        assert_eq!(round(&call(Some(Phase::Build)), true, &store), Ok(Phase::Build));
        assert_eq!(round(&call(None), true, &store), Ok(Phase::Build));
        // with the setting off, a call builds at once unless it asks to investigate
        let fresh = Store::default();
        assert_eq!(round(&call(None), false, &fresh), Ok(Phase::Build));
        assert_eq!(round(&call(Some(Phase::Investigate)), false, &fresh), Ok(Phase::Investigate));
        assert!(rounds_instructions(3).contains("at most 3"));
    }

    #[test]
    fn a_built_part_gets_its_own_report() {
        let t = Task { id: "a".into(), title: "A".into(), instructions: "do".into(), depends_on: vec![], files: vec![] };
        let s = developer_task_with_report("", &t, &[], "use sqlite");
        assert!(s.starts_with("# Your own investigation report (the user approved the design made of it)\nuse sqlite\n\n# Your task: A"));
        assert!(!developer_task("", &t, &[]).contains("investigation report"));
    }

    fn dev(base: &str) -> Developer {
        Developer {
            reference: "p|m".into(),
            provider: ProviderConfig { id: "p".into(), base_url: base.into(), ..Default::default() },
            model: "m".into(),
            api_key: None,
            max_tokens: None,
            temperature: None,
        }
    }

    struct Quiet;
    impl Progress for Quiet {
        fn status(&self, _done: usize, _total: usize, _working: &[String]) {}
        fn finished(&self, _result: &JobResult) {}
        fn request(&self) {}
    }

    #[tokio::test]
    async fn an_investigation_asks_for_reports_and_the_build_hands_each_part_its_own() {
        use crate::test_server::{Reply, Server};
        let server = Server::start(|req, _| {
            let body = req.json();
            let text = if body["messages"][0]["content"].as_str().unwrap_or("").contains("investigation round") {
                "REPORT"
            } else {
                "File: a.rs\n```rust\nfn a() {}\n```"
            };
            Reply::sse(&[json!({"choices": [{"delta": {"content": text}, "finish_reason": "stop"}]})])
        });
        let client = reqwest::Client::builder().no_proxy().build().unwrap();
        let a = parse(&args(json!({"tasks": [{"id":"a","instructions":"x"},{"id":"b","instructions":"y"}]})), 8).unwrap();
        let mut store = Store::default();
        let limits = |phase| Limits { parallel: 4, workers: 1, idle_timeout: Duration::from_secs(10), phase };
        let cancel = CancellationToken::new();
        let out = run(&a, &[dev(&server.base)], &mut store, &client, &cancel, &limits(Phase::Investigate), &Quiet).await;
        assert!(out.iter().all(|r| r.ok && r.answer == "REPORT"), "{out:?}");
        assert_eq!(store.reports.len(), 2);
        assert!(store.investigated());
        let out = run(&a, &[dev(&server.base)], &mut store, &client, &cancel, &limits(Phase::Build), &Quiet).await;
        assert!(out.iter().all(|r| r.ok && r.answer.contains("fn a()")));
        let bodies: Vec<String> =
            server.requests().iter().map(|r| r.json()["messages"][1]["content"].as_str().unwrap_or("").to_string()).collect();
        assert_eq!(bodies.len(), 4);
        assert!(bodies[2].contains("# Your own investigation report") && bodies[2].contains("REPORT"), "{bodies:?}");
    }

    #[test]
    fn developer_task_carries_what_it_waited_for() {
        let t = Task { id: "b".into(), title: "B".into(), instructions: "do".into(), depends_on: vec![], files: vec!["b.rs".into()] };
        let s = developer_task("shared", &t, &[("d1".into(), "A".into(), "fn a()".into())]);
        assert!(s.starts_with("# The plan (shared by every task)\nshared"));
        assert!(s.contains("# Result of the job you waited for: d1 — A\nfn a()"));
        assert!(s.ends_with("Files to write: b.rs"));
    }
}
