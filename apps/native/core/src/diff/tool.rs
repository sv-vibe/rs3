//! The diff of one tool call, as its provider recorded it: `toolCallDiff.ts`.
use super::patch::{Change, FileDiff, Hunk, Kind, Line, bare, parse};
use rs3_wire::generated::{OrchestrationV2FileOperation as Operation, OrchestrationV2TurnItemFileChange as FileChange, OrchestrationV2TurnItemStatus as Status};
use similar::{Algorithm, DiffOp, capture_diff_slices_deadline, group_diff_ops};
use std::time::{Duration, Instant};

const CUT: &str = "\n… output truncated for transport";

pub type ToolChange = FileChange;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Recorded {
    pub files: Vec<FileDiff>,
    /// What was recorded when it is no diff, each with its title.
    pub content: Vec<(&'static str, String)>,
    pub is_cut: bool,
    /// Changed files the recorded patch leaves out.
    pub omitted: usize,
}

fn recorded(text: Option<&str>) -> (Option<&str>, bool) {
    match text.map(|text| text.strip_suffix(CUT).ok_or(text)) {
        Some(Ok(cut)) => (Some(cut), true),
        Some(Err(whole)) => (Some(whole), false),
        None => (None, false),
    }
}

pub fn tool_diff(item: &ToolChange, root: Option<&str>) -> Recorded {
    let changes = item.changes.as_deref().unwrap_or_default();
    let change = changes.first();
    let operation = change.map_or("", |change| change.operation.as_str());
    let (diff, diff_cut) = recorded(item.diff_str.as_deref());
    let empty = |is: &str| (diff == Some("") && operation == is).then_some("");
    let (before, before_cut) = recorded(item.old_str.as_deref().or(empty("delete")));
    let (after, after_cut) = recorded(item.new_str.as_deref().or(empty("add")));
    let is_cut = diff_cut || before_cut || after_cut;
    let path = change.map_or(&item.file_name, |change| &change.path);
    let previous = change.and_then(|change| change.old_path.as_ref()).filter(|old| *old != path);
    let mut files = match diff.filter(|diff| !diff.trim().is_empty()) {
        Some(diff) => from_patch(item, diff, operation, changes.len(), path, previous),
        None => match (before, after) {
            (Some(before), Some(after)) if !is_cut && before != after && item.status == Status::Completed && changes.len() < 2 => {
                let hunks = compare(before, after);
                let kind = if previous.is_some() { Change::RenamedAndModified } else { Change::Modified };
                vec![FileDiff { path: path.clone(), previous_path: previous.cloned(), change: kind, hunks, ..Default::default() }]
            }
            _ => vec![],
        },
    };
    // Cut inside a later file's header, that file has nothing to show.
    if diff_cut && files.len() > 1 && files.last().is_some_and(|file| file.hunks.is_empty()) {
        files.pop();
    }
    for file in &mut files {
        file.path = relative(&file.path, root);
        file.previous_path = file.previous_path.as_ref().map(|path| relative(path, root)).filter(|previous| *previous != file.path);
    }
    let content = if files.is_empty() {
        let other = diff.filter(|diff| !diff.trim().is_empty()).map(|diff| ("Recorded patch", diff));
        let sides = [("Recorded content before", before), ("Recorded content after", after)];
        let sides = sides.into_iter().filter_map(|(title, text)| Some((title, text?)));
        other.into_iter().chain(sides).map(|(title, text)| (title, text.to_owned())).collect()
    } else {
        vec![]
    };
    let omitted = if files.is_empty() { 0 } else { changes.len().saturating_sub(files.len()) };
    Recorded { files, content, is_cut, omitted }
}

fn from_patch(item: &ToolChange, diff: &str, operation: &str, changes: usize, path: &str, previous: Option<&String>) -> Vec<FileDiff> {
    // Such a provider records the file's text instead of a patch, and that text may be a patch file.
    let is_file_text = matches!(operation, "add" | "delete") && !(changes > 1 && (diff.starts_with("Index: ") || diff.starts_with("diff --git ")));
    let one_sided = |file: &FileDiff| {
        let (added, removed) = file.counts();
        added.min(removed) == 0
    };
    let whole = |operation: &str, lines: &str| {
        let is_new = operation == "add";
        let mut lines: Vec<Line> = lines.lines().map(|text| Line { kind: if is_new { Kind::Added } else { Kind::Removed }, text: text.to_owned(), unterminated: false }).collect();
        if let Some(last) = lines.last_mut() {
            last.unterminated = !diff.ends_with('\n');
        }
        let (count, start) = (lines.len(), 1);
        let hunk = if is_new { Hunk { new_start: start, new_count: count, lines, ..Default::default() } } else { Hunk { old_start: start, old_count: count, lines, ..Default::default() } };
        vec![FileDiff { path: path.to_owned(), change: if is_new { Change::Added } else { Change::Deleted }, hunks: vec![hunk], ..Default::default() }]
    };
    if diff.trim_start().starts_with("@@ ") && !is_file_text {
        let mut files = parse(&format!("--- a\n+++ a\n{}", diff.trim_start()));
        for file in &mut files {
            (file.path, file.previous_path) = (path.to_owned(), previous.cloned());
            file.change = if previous.is_some() { Change::RenamedAndModified } else { Change::Modified };
        }
        return files;
    }
    let mut files = parse(diff);
    if is_file_text {
        let is_recorded = |file: &FileDiff| {
            let known = item.changes.iter().flatten().any(|change| {
                let (added, removed) = file.counts();
                let fits = match change.operation.as_str() {
                    "add" => removed == 0,
                    "delete" => added == 0,
                    _ => true,
                };
                let recorded = change.path.replace('\\', "/");
                let path = file.path.replace('\\', "/");
                fits && (recorded == path || recorded.ends_with(&format!("/{path}")))
            });
            known && (!file.hunks.is_empty() || changes > 1)
        };
        if files.is_empty() || !files.iter().all(is_recorded) {
            return whole(operation, diff);
        }
    }
    if let [file] = files.as_mut_slice()
        && file.change == Change::Modified
        && changes < 2
        && !file.hunks.is_empty()
        && one_sided(file)
    {
        // Its headers name the file on both sides even where one has none.
        match item.operation {
            Some(Operation::Create) if file.counts().1 == 0 => file.change = Change::Added,
            Some(Operation::Delete) if file.counts().0 == 0 => file.change = Change::Deleted,
            _ => {}
        }
    }
    files
}

fn relative(path: &str, root: Option<&str>) -> String {
    let Some(root) = root.map(|root| root.trim_end_matches(['/', '\\'])).filter(|root| !root.is_empty()) else { return path.to_owned() };
    let is_windows = root.as_bytes().get(1) == Some(&b':') || root.starts_with("\\\\");
    let plain = |text: &str| if is_windows { text.replace('\\', "/").to_lowercase() } else { text.to_owned() };
    let inside = plain(path).strip_prefix(&plain(root)).is_some_and(|rest| rest.starts_with('/'));
    if inside { path[root.len()..].trim_start_matches(['/', '\\']).to_owned() } else { path.to_owned() }
}

fn split(text: &str) -> Vec<&str> {
    text.lines().collect()
}

/// The hunks that turn one text into the other, with three lines around each change.
fn compare(before: &str, after: &str) -> Vec<Hunk> {
    let (old, new) = (split(before), split(after));
    let ops = capture_diff_slices_deadline(Algorithm::Myers, &old, &new, Some(Instant::now() + Duration::from_millis(500)));
    group_diff_ops(ops, 3)
        .into_iter()
        .map(|ops| {
            let lines: Vec<Line> = ops.iter().flat_map(|op| lines(op, &old, &new)).collect();
            let (first, last) = (ops[0], ops[ops.len() - 1]);
            let (old_count, new_count) = (last.old_range().end - first.old_range().start, last.new_range().end - first.new_range().start);
            let (old_start, new_start) = (first.old_range().start + (old_count > 0) as usize, first.new_range().start + (new_count > 0) as usize);
            Hunk { old_start, old_count, new_start, new_count, heading: String::new(), lines }
        })
        .collect()
}

fn lines(op: &DiffOp, old: &[&str], new: &[&str]) -> Vec<Line> {
    let line = |kind: Kind| move |text: &&str| Line { kind, text: (*text).to_owned(), unterminated: false };
    if let DiffOp::Equal { new_index, len, .. } = op {
        return new[*new_index..new_index + len].iter().map(line(Kind::Context)).collect();
    }
    old[op.old_range()].iter().map(line(Kind::Removed)).chain(new[op.new_range()].iter().map(line(Kind::Added))).collect()
}

/// Leaves out changes that only touch white space, as `git diff -w` does.
pub fn without_whitespace(file: &mut FileDiff) {
    for hunk in &mut file.hunks {
        // Comparing a one-sided hunk again hides nothing but can move its lines.
        if hunk.old_count == 0 || hunk.new_count == 0 || hunk.lines.iter().all(|line| line.kind != Kind::Added) || hunk.lines.iter().all(|line| line.kind != Kind::Removed) {
            continue;
        }
        let side = |other: Kind| hunk.lines.iter().filter(|line| line.kind != other).cloned().collect::<Vec<Line>>();
        let (old, new) = (side(Kind::Added), side(Kind::Removed));
        let keys = |lines: &[Line]| lines.iter().map(|line| bare(&line.text)).collect::<Vec<_>>();
        let ops = capture_diff_slices_deadline(Algorithm::Myers, &keys(&old), &keys(&new), Some(Instant::now() + Duration::from_millis(100)));
        let take = |lines: &[Line], kind: Kind| lines.iter().map(|line| Line { kind, ..line.clone() }).collect::<Vec<_>>();
        hunk.lines = ops
            .iter()
            .flat_map(|op| match op {
                DiffOp::Equal { new_index, len, .. } => take(&new[*new_index..new_index + len], Kind::Context),
                _ => [take(&old[op.old_range()], Kind::Removed), take(&new[op.new_range()], Kind::Added)].concat(),
            })
            .collect();
    }
}
