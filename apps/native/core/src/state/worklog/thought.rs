//! One plain line out of a model's reasoning. Port of the `liveThoughtLine` part of `presentation.ts`,
//! without its rules for telling globs and exponents from bold.
use super::activity::pattern;

/// How much of a thought is read for one line of it.
const SOURCE_LIMIT: usize = 8192;

pattern!(LEADING_HEADING, r"^\s*\*\*([^*\r\n]+)\*\*[ \t]*\r?(?:\n|$)");
pattern!(HEADING_LINE, r"^ {0,3}\*\*([^*\r\n]+)\*\*[ \t]*\r?$");
pattern!(FENCE, r"^ {0,3}(`{3,}|~{3,})");
pattern!(LINK, r"!?\[([^\]]*)\]\((?:\\.|[^\\()]|\((?:\\.|[^\\()])*\))*\)");
pattern!(BLOCK_MARK, r"(?m)^[ \t]*(?:#{1,6}|[-*+]|\d+\.)[ \t]+");
pattern!(BOLD, r"\*\*([^\s*](?:[^*\n]*[^\s*])?)\*\*");
pattern!(OPEN_BOLD, r"(^|\s)\*\*([\p{L}\p{N}`])");
pattern!(STAR, r"(^|[^\w*])\*([^\s*](?:[^*\n]*[^\s*])?)\*([^\w*]|$)");
pattern!(UNDERSCORE, r"(^|\W)_([^\s_](?:[^_\n]*[^\s_])?)_(\W|$)");
pattern!(SENTENCE_END, r#"[.?!]["'”’)]?(?:\s)|[。！？]["'”’）」』]?"#);

/// The newest section heading of a thought that is written as a run of `**Heading**` sections.
fn heading(markdown: &str) -> Option<&str> {
    let mut found = LEADING_HEADING.captures(markdown)?.get(1)?.as_str();
    let mut fence: Option<&str> = None;
    // The last line may still be growing: `**Note:**` before ` more text`.
    let whole = markdown.rfind('\n').map_or("", |end| &markdown[..end]);
    for line in whole.split('\n') {
        match (FENCE.captures(line).and_then(|mark| mark.get(1)), fence) {
            (Some(mark), None) => fence = Some(mark.as_str()),
            (Some(mark), Some(open)) if mark.as_str().starts_with(open) => fence = None,
            (None, None) => found = HEADING_LINE.captures(line).and_then(|line| line.get(1)).map_or(found, |line| line.as_str()),
            _ => {}
        }
    }
    Some(found)
}

/// Markdown as one line of plain text.
pub fn plain(markdown: &str) -> String {
    let text = LINK.replace_all(markdown, "$1");
    let text = BLOCK_MARK.replace_all(&text, "");
    let text = BOLD.replace_all(&text, "$1");
    let text = OPEN_BOLD.replace_all(&text, "$1$2");
    let text = text.replace('`', "").replace("~~", "");
    let text = STAR.replace_all(&text, "$1$2$3");
    let text = UNDERSCORE.replace_all(&text, "$1$2$3");
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn cut(text: &str, limit: usize) -> &str {
    &text[..text.floor_char_boundary(limit)]
}

/// What a thought is about while it grows: its newest heading, or its first sentence.
pub fn live_line(thought: &str) -> String {
    if let Some(heading) = heading(thought) {
        return plain(cut(heading, SOURCE_LIMIT));
    }
    let text = plain(cut(thought, SOURCE_LIMIT));
    match SENTENCE_END.find(&text) {
        Some(end) => text[..end.end()].trim_end().to_owned(),
        None => text,
    }
}

/// A thought as the label of its row.
pub fn preview(thought: &str) -> String {
    cut(&plain(cut(thought, SOURCE_LIMIT)), 2048).to_owned()
}
