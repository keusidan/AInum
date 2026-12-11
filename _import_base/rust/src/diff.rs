//! Structured unified diffs without terminal formatting.

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DiffTag {
    Equal,
    Insert,
    Delete,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DiffLine {
    pub tag: DiffTag,
    pub text: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DiffHunk {
    pub header: String,
    pub lines: Vec<DiffLine>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DiffRow {
    Header(String),
    Line(DiffLine),
    Truncated { remaining: usize },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DiffPreview {
    pub rows: Vec<DiffRow>,
    pub added: usize,
    pub removed: usize,
}

pub fn unified_hunks(old: &str, new: &str, context_radius: usize) -> Vec<DiffHunk> {
    let d = similar::TextDiff::from_lines(old, new);
    let mut hunks = vec![];
    for hunk in d.unified_diff().context_radius(context_radius).iter_hunks() {
        let header = hunk.header().to_string().trim_end_matches('\n').to_string();
        let mut lines = vec![];
        for change in hunk.iter_changes() {
            let text = change.value().trim_end_matches('\n').to_string();
            let tag = match change.tag() {
                similar::ChangeTag::Delete => DiffTag::Delete,
                similar::ChangeTag::Insert => DiffTag::Insert,
                similar::ChangeTag::Equal => DiffTag::Equal,
            };
            lines.push(DiffLine { tag, text });
        }
        hunks.push(DiffHunk { header, lines });
    }
    hunks
}

pub fn unified_preview(old: &str, new: &str, context_radius: usize, max_rows: usize) -> DiffPreview {
    let hunks = unified_hunks(old, new, context_radius);
    let (added, removed) = counts(old, new);
    let mut rows = vec![];
    for hunk in hunks {
        rows.push(DiffRow::Header(hunk.header));
        for line in hunk.lines {
            rows.push(DiffRow::Line(line));
        }
    }
    if rows.len() > max_rows {
        let remaining = rows.len() - max_rows;
        rows.truncate(max_rows);
        rows.push(DiffRow::Truncated { remaining });
    }
    DiffPreview { rows, added, removed }
}

/// `(+added, -removed)` lines.
pub fn counts(old: &str, new: &str) -> (usize, usize) {
    let d = similar::TextDiff::from_lines(old, new);
    let mut add = 0;
    let mut del = 0;
    for c in d.iter_all_changes() {
        match c.tag() {
            similar::ChangeTag::Insert => add += 1,
            similar::ChangeTag::Delete => del += 1,
            _ => {}
        }
    }
    (add, del)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn counts_added_and_removed_lines() {
        let old = "a\nb\nc\n";
        let new = "a\nx\ny\nc\n";
        assert_eq!(counts(old, new), (2, 1));
    }

    #[test]
    fn preview_truncates_and_carries_structured_rows() {
        let old = (0..20).map(|i| format!("line {i}")).collect::<Vec<_>>().join("\n");
        let new = (0..20).map(|i| if i % 2 == 0 { format!("changed {i}") } else { format!("line {i}") }).collect::<Vec<_>>().join("\n");
        let preview = unified_preview(&old, &new, 2, 5);
        assert_eq!(preview.added, 10);
        assert_eq!(preview.removed, 10);
        assert_eq!(preview.rows.len(), 6);
        assert!(matches!(preview.rows.last(), Some(DiffRow::Truncated { remaining }) if *remaining > 0));
    }
}
