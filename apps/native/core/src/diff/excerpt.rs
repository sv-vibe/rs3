//! What a review comment quotes: `diffExcerpt.ts` and `reviewCommentFormat.ts`.
use super::patch::{Contents, FileDiff, Kind};
use serde::{Deserialize, Serialize};
use std::cmp::Reverse;

const CUT: &str = "\n… truncated …";
const MAX_DIFF: usize = 32_000;
const MAX_TEXT: usize = 16_000;

/// One line a comment can cover.
#[derive(Clone, Debug, PartialEq)]
pub struct Excerpt {
    pub kind: Kind,
    pub old: Option<usize>,
    pub new: Option<usize>,
    /// Where the line sits on each side, including the one it is not on.
    pub at: (usize, usize),
    pub text: String,
}

/// The wire's `review-comment` context record.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ReviewComment {
    pub version: u8,
    pub context_id: String,
    pub kind: String,
    pub label: String,
    pub section_id: String,
    pub section_title: String,
    pub file_path: String,
    pub start_index: usize,
    pub end_index: usize,
    pub range_label: String,
    pub text: String,
    pub diff: String,
    pub fence_language: String,
}

impl ReviewComment {
    /// `lines` are the ones from `start` in the file's `review_lines`.
    pub fn new(id: &str, section: (&str, &str), path: &str, start: usize, lines: &[Excerpt], text: &str) -> Self {
        let range = range_label(lines);
        let name = path.rsplit(['/', '\\']).next().unwrap_or(path);
        Self {
            version: 1,
            context_id: format!("review-comment_{id}"),
            kind: "review-comment".into(),
            label: label(&format!("{name} {range}")),
            section_id: section.0.chars().take(120).collect(),
            section_title: section.1.chars().take(1_024).collect(),
            file_path: path.to_owned(),
            start_index: start,
            end_index: start + lines.len().max(1) - 1,
            range_label: range,
            text: clamp(text.trim(), MAX_TEXT),
            diff: clamp(&format_excerpt(lines), MAX_DIFF),
            fence_language: "diff".into(),
        }
    }

    /// How the message names the comment.
    pub fn reference(&self) -> String {
        format!("[{}](rs3-context://v1/review-comment/{})", self.label, self.context_id)
    }
}

fn label(text: &str) -> String {
    let plain: String = text.chars().map(|c| if matches!(c, '[' | ']' | '\\') { ' ' } else { c }).collect();
    let mut left = 200;
    let fits = |c: &char| {
        left -= c.len_utf16() as i32;
        left >= 0
    };
    plain.split_whitespace().collect::<Vec<_>>().join(" ").chars().take_while(fits).collect::<String>().trim_end().to_owned()
}

fn clamp(text: &str, max: usize) -> String {
    if text.encode_utf16().count() <= max {
        return text.to_owned();
    }
    let mut left = max - CUT.encode_utf16().count();
    let fits = |c: &char| {
        let fits = c.len_utf16() <= left;
        left = left.saturating_sub(c.len_utf16());
        fits
    };
    text.chars().take_while(fits).collect::<String>() + CUT
}

/// Every line of a file's diff in unified order, with the parts between hunks once they are known.
pub fn review_lines(file: &FileDiff, contents: Option<&Contents>) -> Vec<Excerpt> {
    let mut lines = Vec::new();
    for at in 0..=file.hunks.len() {
        if let (Some(contents), Some((old, new, length))) = (contents, file.gap(at, contents)) {
            lines.extend((0..length).filter_map(|step| {
                let text = contents.new.get(new + step - 1)?.clone();
                Some(Excerpt { kind: Kind::Context, old: Some(old + step), new: Some(new + step), at: (old + step, new + step), text })
            }));
        }
        let Some(hunk) = file.hunks.get(at) else { break };
        let (mut old, mut new) = hunk.first();
        for line in &hunk.lines {
            let (has_old, has_new) = (line.kind != Kind::Added, line.kind != Kind::Removed);
            lines.push(Excerpt { kind: line.kind, old: has_old.then_some(old), new: has_new.then_some(new), at: (old, new), text: line.text.clone() });
            (old, new) = (old + has_old as usize, new + has_new as usize);
        }
    }
    lines
}

fn mark(kind: Kind) -> char {
    match kind {
        Kind::Added => '+',
        Kind::Removed => '-',
        Kind::Context => ' ',
    }
}

/// The lines as a unified diff. Each run without a hole gets its own header.
pub fn format_excerpt(lines: &[Excerpt]) -> String {
    let follows = |a: &Excerpt, b: &Excerpt| b.at == (a.at.0 + a.old.is_some() as usize, a.at.1 + a.new.is_some() as usize);
    let mut out = Vec::new();
    for run in lines.chunk_by(follows) {
        let range = |count: usize, at: usize| format!("{},{count}", if count == 0 { at.saturating_sub(1) } else { at });
        let old = range(run.iter().filter(|line| line.old.is_some()).count(), run[0].at.0);
        let new = range(run.iter().filter(|line| line.new.is_some()).count(), run[0].at.1);
        out.push(format!("@@ -{old} +{new} @@"));
        out.extend(run.iter().map(|line| format!("{}{}", mark(line.kind), line.text)));
    }
    out.join("\n")
}

/// Such as `+12 to +14`, `7` or `3 lines`.
pub fn range_label(lines: &[Excerpt]) -> String {
    let number = |line: &Excerpt| line.new.or(line.old);
    let (Some(first), Some(last)) = (lines.first(), lines.last()) else { return "line".into() };
    let numbers = number(first).zip(number(last)).filter(|(first, last)| first <= last);
    let Some((from, to)) = numbers else { return if lines.len() == 1 { "line".into() } else { format!("{} lines", lines.len()) } };
    let alike = first.kind != Kind::Context && lines.iter().all(|line| line.kind == first.kind);
    let mark = if alike { mark(first.kind).to_string() } else { String::new() };
    if from == to { format!("{mark}{from}") } else { format!("{mark}{from} to {mark}{to}") }
}

/// The lines an excerpt quotes, as first and last index: the copy nearest `near` once the file has
/// changed. A cut excerpt stands for `count` lines.
pub fn find_excerpt(lines: &[Excerpt], excerpt: &str, near: usize, count: usize) -> Option<(usize, usize)> {
    let body = excerpt.strip_suffix(CUT);
    let mut quoted: Vec<&str> = body.unwrap_or(excerpt).split('\n').collect();
    let mut is_partial = body.is_some();
    if is_partial && quoted.last().is_some_and(|last| last.is_empty() || last.starts_with('@')) {
        quoted.pop();
        is_partial = false;
    }
    quoted.retain(|line| !line.starts_with("@@"));
    if quoted.is_empty() {
        return None;
    }
    let span = if body.is_some() { quoted.len().max(count) } else { quoted.len() };
    let matches = |start: usize| {
        quoted.iter().enumerate().all(|(offset, quote)| {
            let line = &lines[start + offset];
            let text = quote.strip_prefix(mark(line.kind));
            text.is_some_and(|text| if is_partial && offset + 1 == quoted.len() { line.text.starts_with(text) } else { line.text == text })
        })
    };
    let last = lines.len().checked_sub(quoted.len())?;
    let found = (0..=last).filter(|start| matches(*start)).min_by_key(|start| (Reverse(start + span <= lines.len()), start.abs_diff(near)))?;
    Some((found, (found + span).min(lines.len()) - 1))
}
