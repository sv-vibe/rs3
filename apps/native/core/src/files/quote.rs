//! Lines of a file quoted in a message. Follows `buildFileReviewComment` and `reviewCommentFormat.ts`.
use serde_json::{Value, json};

use super::line_ranges;

/// A range of lines, counted from 1, with what was written about it.
#[derive(Clone, Debug, PartialEq)]
pub struct Excerpt {
    pub path: String,
    pub first: usize,
    pub last: usize,
    pub lines: String,
    pub comment: String,
}

impl Excerpt {
    pub fn new(path: &str, contents: &str, lines: (usize, usize), comment: &str) -> Self {
        let first = lines.0.min(lines.1).max(1);
        let last = lines.0.max(lines.1).max(first);
        let quoted: Vec<&str> = line_ranges(contents).skip(first - 1).take(last - first + 1).map(|range| &contents[range]).collect();
        Self { path: path.into(), first, last, lines: quoted.join("\n"), comment: comment.trim().into() }
    }

    pub fn range(&self) -> String {
        if self.first == self.last { format!("L{}", self.first) } else { format!("L{} to L{}", self.first, self.last) }
    }

    /// The `ReviewCommentContextRecord` a message carries for it, without its id and label.
    pub fn record(&self) -> Value {
        json!({
            "version": 1, "kind": "review-comment",
            "sectionId": format!("file:{}", self.path),
            "sectionTitle": if self.comment.is_empty() { "File excerpt" } else { "File comment" },
            "filePath": self.path, "startIndex": self.first - 1, "endIndex": self.last - 1,
            "rangeLabel": self.range(), "text": self.comment, "diff": self.lines, "fenceLanguage": fence_language(&self.path),
        })
    }

    /// The same as Markdown, for a message box that has no such records.
    pub fn markdown(&self) -> String {
        let longest = self.lines.split(|c| c != '`').map(str::len).max().unwrap_or(0);
        let fence = "`".repeat((longest + 1).max(3));
        let comment = if self.comment.is_empty() { String::new() } else { format!("{}\n", self.comment) };
        format!("{} {}\n{comment}{fence}{}\n{}\n{fence}\n", self.path, self.range(), fence_language(&self.path), self.lines.trim_end())
    }
}

pub fn fence_language(path: &str) -> String {
    let name = path.rsplit(['/', '\\']).next().unwrap_or(path).to_lowercase();
    let language = match name.rsplit_once('.') {
        Some((stem, extension)) if !stem.is_empty() && !extension.is_empty() => extension,
        Some(_) if name.starts_with('.') && name.len() > 1 => &name[1..],
        _ => "text",
    };
    if language.contains(|c: char| c.is_whitespace() || c == '`') { "text".into() } else { language.chars().take(64).collect() }
}
