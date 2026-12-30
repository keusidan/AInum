//! What a reply showed besides its text, kept for its `reply` record: the tool runs as the screen
//! listed them and the blocks it drew (a shown Markdown, a page). A reader that rebuilds the reply
//! from the session file puts them back where they came.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use crate::session::{PageRef, ShownBlock, ToolRun};
use crate::ui::{Approval, ApprovalRequest, Level, PlanItem, Question, RunMeter, Ui, Waiting};

#[derive(Default)]
struct Log {
    /// characters of the reply's text so far (Unicode scalar values)
    chars: u64,
    tools: Vec<ToolRun>,
    blocks: Vec<ShownBlock>,
    /// the change each file tool is about to make: lines added and removed
    diffs: HashMap<String, (u32, u32)>,
}

/// A [Ui] that passes everything to [inner] and keeps what the reply showed.
pub struct ReplyLog {
    inner: Arc<dyn Ui>,
    log: Mutex<Log>,
}

impl ReplyLog {
    pub fn new(inner: Arc<dyn Ui>) -> Arc<ReplyLog> {
        Arc::new(ReplyLog { inner, log: Mutex::new(Log::default()) })
    }

    /// The screen this passes to.
    pub fn inner(&self) -> Arc<dyn Ui> {
        self.inner.clone()
    }

    /// The tool runs and the blocks, taken out.
    pub fn take(&self) -> (Vec<ToolRun>, Vec<ShownBlock>) {
        let mut log = self.log.lock().unwrap();
        (std::mem::take(&mut log.tools), std::mem::take(&mut log.blocks))
    }

    fn with(&self, f: impl FnOnce(&mut Log)) {
        f(&mut self.log.lock().unwrap());
    }
}

/// Lines added and removed by a unified diff (the headers do not count).
fn diff_stat(diff: &str) -> (u32, u32) {
    let (mut added, mut removed) = (0, 0);
    for line in diff.lines() {
        if line.starts_with("+++") || line.starts_with("---") {
            continue;
        }
        if line.starts_with('+') {
            added += 1;
        } else if line.starts_with('-') {
            removed += 1;
        }
    }
    (added, removed)
}

impl Ui for ReplyLog {
    fn interactive(&self) -> bool {
        self.inner.interactive()
    }
    fn reply_start(&self) {
        self.inner.reply_start()
    }
    fn reply_info(&self, model: &str, agent: &str) {
        self.inner.reply_info(model, agent)
    }
    fn title(&self, title: &str) {
        self.inner.title(title)
    }
    fn page(&self, title: &str, path: &str, url: Option<&str>) {
        self.with(|l| {
            let page = PageRef { title: title.into(), path: path.into(), url: url.map(str::to_string) };
            l.blocks.push(ShownBlock { after_chars: l.chars, markdown: None, page: Some(page) });
        });
        self.inner.page(title, path, url)
    }
    fn text(&self, s: &str) {
        self.with(|l| l.chars += s.chars().count() as u64);
        self.inner.text(s)
    }
    fn reasoning(&self, s: &str) {
        self.inner.reasoning(s)
    }
    fn reasoning_end(&self, secs: f64) {
        self.inner.reasoning_end(secs)
    }
    fn tool_start(&self, name: &str, summary: &str) {
        self.inner.tool_start(name, summary)
    }
    fn tool_output(&self, name: &str, line: &str) {
        self.inner.tool_output(name, line)
    }
    fn tool_end(&self, name: &str, ok: bool, summary: &str) {
        self.with(|l| {
            let (added, removed) = l.diffs.remove(name).unwrap_or_default();
            let changed = added > 0 || removed > 0;
            l.tools.push(ToolRun {
                name: name.into(),
                summary: summary.into(),
                ok,
                added: changed.then_some(added),
                removed: changed.then_some(removed),
            });
        });
        self.inner.tool_end(name, ok, summary)
    }
    fn tool_diff(&self, name: &str, diff: &str) {
        self.with(|l| {
            l.diffs.insert(name.to_string(), diff_stat(diff));
        });
        self.inner.tool_diff(name, diff)
    }
    fn notice(&self, level: Level, msg: &str) {
        self.inner.notice(level, msg)
    }
    fn status(&self, msg: Option<&str>) {
        self.inner.status(msg)
    }
    fn approve(&self, req: &ApprovalRequest) -> Approval {
        self.inner.approve(req)
    }
    fn ask(&self, q: &Question) -> Option<String> {
        self.inner.ask(q)
    }
    fn approve_async(self: Arc<Self>, req: ApprovalRequest) -> Waiting<Approval> {
        self.inner.clone().approve_async(req)
    }
    fn ask_async(self: Arc<Self>, q: Question) -> Waiting<Option<String>> {
        self.inner.clone().ask_async(q)
    }
    fn plan(&self, items: &[PlanItem]) {
        self.inner.plan(items)
    }
    fn shown(&self, markdown: &str) {
        self.with(|l| l.blocks.push(ShownBlock { after_chars: l.chars, markdown: Some(markdown.into()), page: None }));
        self.inner.shown(markdown)
    }
    fn reply_end(&self, meter: &RunMeter, ok: bool) {
        self.inner.reply_end(meter, ok)
    }
    fn steered(&self, count: usize) {
        self.inner.steered(count)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rpc_ui::QuietUi;

    #[test]
    fn it_keeps_the_tool_runs_and_where_the_blocks_came() {
        let log = ReplyLog::new(Arc::new(QuietUi));
        log.text("héllo ");
        log.tool_diff("edit_file", "--- a\n+++ b\n+x\n+y\n-z\n");
        log.tool_end("edit_file", true, "a.txt");
        log.page("Chart", "/w/c.html", None);
        log.tool_end("show", true, "Chart");
        log.text("done");
        log.shown("**plan**");
        let (tools, blocks) = log.take();
        assert_eq!(tools.len(), 2);
        assert_eq!((tools[0].added, tools[0].removed), (Some(2), Some(1)));
        assert_eq!((tools[1].added, tools[1].removed), (None, None));
        assert_eq!(blocks[0].after_chars, 6);
        assert_eq!(blocks[0].page.as_ref().unwrap().path, "/w/c.html");
        assert_eq!(blocks[1].after_chars, 10);
        assert_eq!(blocks[1].markdown.as_deref(), Some("**plan**"));
        assert!(log.take().0.is_empty());
    }
}
