//! The web composer's inline Markdown and file mentions: `richText.ts` and `composerInlineTokens.ts`.
use regex::Regex;
use std::{ops::Range, sync::LazyLock};

pub type Marks = u8;
pub const BOLD: Marks = 1;
pub const ITALIC: Marks = 2;
pub const STRIKE: Marks = 4;
pub const CODE: Marks = 8;
/// Text shown as its Markdown source while the caret is in it.
pub const SOURCE: Marks = 16;
/// Outermost first.
pub const NESTING: [Marks; 4] = [STRIKE, BOLD, ITALIC, CODE];

/// Stands in the text for a mention.
pub const CHIP: char = '\u{fffc}';

pub fn delimiter(mark: Marks) -> &'static str {
    match mark {
        BOLD => "**",
        ITALIC => "*",
        STRIKE => "~~",
        _ => "`",
    }
}

fn pattern(source: &str) -> Regex {
    Regex::new(source).expect("a valid pattern")
}

/// JavaScript's idea of white space.
pub fn is_space(c: char) -> bool {
    c != '\u{85}' && c.is_whitespace() || c == '\u{feff}'
}

fn one(regex: &Regex, c: char) -> bool {
    regex.is_match(c.encode_utf8(&mut [0; 4]))
}

fn is_punctuation(c: char) -> bool {
    static MARK: LazyLock<Regex> = LazyLock::new(|| pattern(r"[\p{P}\p{S}]"));
    if c.is_ascii() { c.is_ascii_punctuation() } else { c != CHIP && one(&MARK, c) }
}

fn is_cjk(c: char) -> bool {
    static CJK: LazyLock<Regex> = LazyLock::new(|| pattern(r"[\p{Han}\p{Hiragana}\p{Katakana}\p{Hangul}\p{Bopomofo}\u{3000}-\u{303F}\u{FF00}-\u{FFEF}]"));
    !c.is_ascii() && one(&CJK, c)
}

fn flanks_punctuation(c: Option<char>) -> bool {
    c.is_none_or(|c| is_space(c) || is_punctuation(c) || is_cjk(c))
}

struct Piece {
    range: Range<usize>,
    marks: Marks,
}

struct Frame {
    delimiter: char,
    length: usize,
    mark: Marks,
    start: usize,
    pieces: Vec<Piece>,
}

fn push(stack: &mut [Frame], root: &mut Vec<Piece>, range: Range<usize>, marks: Marks) {
    if range.is_empty() {
        return;
    }
    let pieces = stack.last_mut().map_or(root, |frame| &mut frame.pieces);
    match pieces.last_mut() {
        Some(last) if last.range.end == range.start && last.marks == marks => last.range.end = range.end,
        _ => pieces.push(Piece { range, marks }),
    }
}

/// The marks of every byte of `text`, or None for a delimiter that parsing drops. `_` is always text.
pub fn units(text: &str) -> Vec<Option<Marks>> {
    // A backtick in an HTML tag's quoted attribute is text, as in CommonMark, and opens no code span.
    static TAG: LazyLock<Regex> = LazyLock::new(|| pattern(r#"^<[A-Za-z][A-Za-z0-9-]*(?:\s+[A-Za-z_:][\w.:-]*(?:\s*=\s*(?:[^\s"'=<>`]+|'[^']*'|"[^"]*"))?)*\s*/?>"#));
    let bytes = text.as_bytes();
    let run = |from: usize, byte: u8| bytes[from..].iter().take_while(|b| **b == byte).count();
    let (mut root, mut stack): (Vec<Piece>, Vec<Frame>) = (vec![], vec![]);
    let mut index = 0;
    while index < bytes.len() {
        let byte = bytes[index];
        match byte {
            b'\\' => {
                let end = text[index + 1..].chars().next().map_or(index + 1, |c| index + 1 + c.len_utf8());
                push(&mut stack, &mut root, index..end, 0);
                index = end;
                continue;
            }
            b'<' if text[index..].contains('`') => {
                if let Some(tag) = TAG.find(&text[index..]).filter(|tag| tag.as_str().contains('`')) {
                    push(&mut stack, &mut root, index..index + tag.len(), 0);
                    index += tag.len();
                    continue;
                }
            }
            b'`' => {
                let length = run(index, b'`');
                let open = index + length;
                let (mut at, mut close) = (open, None);
                while at < bytes.len() && bytes[at] != b'\n' {
                    let ticks = run(at, b'`');
                    if ticks == length {
                        close = Some(at);
                        break;
                    }
                    at += ticks.max(1);
                }
                match close {
                    None => {
                        push(&mut stack, &mut root, index..open, 0);
                        index = open;
                    }
                    Some(close) if length == 1 => {
                        push(&mut stack, &mut root, open..close, CODE);
                        index = close + 1;
                    }
                    // Only single-backtick code is styled; longer spans stay literal.
                    Some(close) => {
                        push(&mut stack, &mut root, index..close + length, 0);
                        index = close + length;
                    }
                }
                continue;
            }
            _ => {}
        }
        if byte != b'*' && byte != b'~' {
            let end = text[index..].find(['\\', '<', '`', '*', '~']).map_or(text.len(), |at| index + at.max(1));
            push(&mut stack, &mut root, index..end, 0);
            index = end;
            continue;
        }
        let end = index + run(index, byte);
        if byte == b'~' && end - index != 2 {
            push(&mut stack, &mut root, index..end, 0);
            index = end;
            continue;
        }
        let (before, after) = (text[..index].chars().next_back(), text[end..].chars().next());
        let blocked = |c: char| is_punctuation(c) && !is_cjk(c);
        let can_close = before.is_some_and(|c| !is_space(c) && (!blocked(c) || flanks_punctuation(after)));
        let can_open = after.is_some_and(|c| !is_space(c) && (!blocked(c) || flanks_punctuation(before)));
        let start = index;
        let char = byte as char;
        while index < end {
            let deep = stack.len();
            let same = |frame: &Frame| frame.delimiter == char;
            if can_close && end - index == 2 && deep >= 2 {
                let (top, below) = (&stack[deep - 1], &stack[deep - 2]);
                if top.mark == ITALIC && same(top) && below.mark == BOLD && same(below) && below.start + 2 == top.start {
                    let (top, below) = (stack.pop().unwrap(), stack.pop().unwrap());
                    stack.push(Frame { delimiter: char, length: 1, mark: ITALIC, start: below.start, pieces: vec![] });
                    for piece in top.pieces {
                        push(&mut stack, &mut root, piece.range, piece.marks | BOLD);
                    }
                    index += 2;
                    continue;
                }
            }
            let top = stack.last();
            let nests = top.is_some_and(|top| top.mark == ITALIC) && end - index == 2 && can_open && byte == b'*' && !stack.iter().any(|frame| frame.mark == BOLD);
            if !nests && can_close && top.is_some_and(|top| top.start < start && same(top) && index + top.length <= end) {
                let top = stack.pop().unwrap();
                for piece in top.pieces {
                    push(&mut stack, &mut root, piece.range, piece.marks | top.mark);
                }
                index += top.length;
            } else if can_open {
                let length = (end - index).min(2);
                let mark = if byte == b'~' { STRIKE } else if length == 2 { BOLD } else { ITALIC };
                if top.is_some_and(|top| top.mark == mark && same(top) && top.start < start) {
                    let top = stack.pop().unwrap();
                    push(&mut stack, &mut root, top.start..top.start + top.length, 0);
                    for piece in top.pieces {
                        push(&mut stack, &mut root, piece.range, piece.marks);
                    }
                } else if stack.iter().any(|frame| frame.mark == mark) {
                    push(&mut stack, &mut root, index..end, 0);
                    index = end;
                    continue;
                }
                stack.push(Frame { delimiter: char, length, mark, start: index, pieces: vec![] });
                index += length;
            } else {
                push(&mut stack, &mut root, index..end, 0);
                index = end;
            }
        }
    }
    while let Some(frame) = stack.pop() {
        push(&mut stack, &mut root, frame.start..frame.start + frame.length, 0);
        for piece in frame.pieces {
            push(&mut stack, &mut root, piece.range, piece.marks);
        }
    }
    let mut units = vec![None; text.len()];
    for piece in root {
        units[piece.range].fill(Some(piece.marks));
    }
    units
}

/// Runs of bytes that parse the same way.
pub fn unit_runs(units: &[Option<Marks>]) -> Vec<(Range<usize>, Option<Marks>)> {
    let mut runs: Vec<(Range<usize>, Option<Marks>)> = vec![];
    for (at, unit) in units.iter().enumerate() {
        match runs.last_mut() {
            Some((range, marks)) if marks == unit => range.end = at + 1,
            _ => runs.push((at..at + 1, *unit)),
        }
    }
    runs
}

pub struct Mention {
    pub range: Range<usize>,
    pub path: String,
}

const SCRIPT: &str = r"[[\u{3000}-\u{303F}\u{FF00}-\u{FFEF}،؛؟۔]&&[\p{P}\p{S}]]";

fn is_script_punctuation(c: char) -> bool {
    static MARK: LazyLock<Regex> = LazyLock::new(|| pattern(SCRIPT));
    !c.is_ascii() && one(&MARK, c)
}

/// File links whose label is the file's name, and `@path` followed by white space.
pub fn mentions(text: &str) -> Vec<Mention> {
    let mut found = vec![];
    if text.contains("](") {
        references(text, &mut found);
        links(text, &mut found);
    }
    if text.contains('@') {
        typed_mentions(text, &mut found);
    }
    found.extend(rs3_core::composer::skill_ranges(text, true).map(|range| Mention { path: text[range.clone()].to_owned(), range }));
    found.sort_by(|a, b| a.range.start.cmp(&b.range.start).then(b.range.end.cmp(&a.range.end)));
    let mut end = 0;
    found.retain(|mention| {
        let keep = mention.range.start >= end;
        if keep {
            end = mention.range.end;
        }
        keep
    });
    found
}

/// A message as people read it, for a title: links give way to what they name. Follows `threadTitle.ts`.
pub fn spoken(text: &str) -> String {
    static MODEL: LazyLock<Regex> = LazyLock::new(|| pattern(r#"(^|[\s,(\["'])model:[a-zA-Z][a-zA-Z0-9_-]*/([^\s,"']+)"#));
    // A link counts as one only before white space.
    let padded = format!("{text} ");
    let quotes = rs3_core::cite::quotes(&padded).into_iter().map(|(range, quote)| {
        let comment = quote.comment.map(|comment| format!(" Comment: {comment}")).unwrap_or_default();
        (range, quote.text + &comment)
    });
    let mut found: Vec<(Range<usize>, String)> = quotes.collect();
    let mut mentions = vec![];
    if padded.contains("](") {
        references(&padded, &mut mentions);
        links(&padded, &mut mentions);
    }
    found.extend(mentions.into_iter().map(|mention| {
        let source = &padded[mention.range.clone()];
        let words = match source.contains("](rs3-context://") {
            true if source.contains("](rs3-context://v1/image/") => String::new(),
            true => mention.path,
            false => mention.path.trim_end_matches(['/', '\\']).rsplit(['/', '\\']).next().unwrap_or_default().to_owned(),
        };
        (mention.range, words)
    }));
    found.sort_by_key(|(range, _)| (range.start, std::cmp::Reverse(range.end)));
    let (mut out, mut from) = (String::new(), 0);
    for (range, words) in found.into_iter() {
        if range.start < from { continue; }
        out.push_str(&padded[from..range.start]);
        out.push_str(&words);
        from = range.end;
    }
    out.push_str(&padded[from..]);
    MODEL.replace_all(&out, "$1$2").trim().to_owned()
}

/// Quotes and what was attached in the window. Unlike files, they need no space around them.
fn references(text: &str, found: &mut Vec<Mention>) {
    static RECORD: LazyLock<Regex> = LazyLock::new(|| pattern(r"!?\[([^\[\]\n]{0,512})\]\(rs3-context://v1/[^\s)]{1,200}\)"));
    found.extend(rs3_core::cite::quotes(text).into_iter().map(|(range, quote)| Mention { range, path: quote.label() }));
    found.extend(RECORD.captures_iter(text).map(|link| Mention { range: link.get(0).unwrap().range(), path: link[1].replace("&#91;", "[").replace("&#93;", "]") }));
}

fn links(text: &str, found: &mut Vec<Mention>) {
    static OPEN: LazyLock<Regex> = LazyLock::new(|| pattern(&format!(r#"((?:^|\s|{SCRIPT})[(*~"'“‘«»„‚‹›]*)\[((?:\\.|[^\[\]\\])*)\]\("#)));
    static SCHEME: LazyLock<Regex> = LazyLock::new(|| pattern(r"^[A-Za-z][A-Za-z0-9+.-]*:"));
    static DRIVE: LazyLock<Regex> = LazyLock::new(|| pattern(r"^[A-Za-z]:[\\/]"));
    static ESCAPE: LazyLock<Regex> = LazyLock::new(|| pattern(r"\\(.)|&#9(1|3);"));
    let mut from = 0;
    while let Some(open) = OPEN.captures_at(text, from) {
        let (whole, label) = (open.get(0).unwrap(), &open[2]);
        let begin = whole.end();
        let step = |at: usize| text[at..].chars().next().map_or(text.len(), |c| at + c.len_utf8());
        let close = text[begin..].find(|c| c == ')' || is_space(c)).map(|at| begin + at).filter(|at| *at > begin && text.as_bytes()[*at] == b')');
        let ends = close.is_some_and(|close| {
            let next = text[close + 1..].trim_start_matches(['*', '~', ')', '"', '\'', '«', '“', '‘', '‹', '.', ',', '!', '?', ';', ':', '…', '’', '”', '»', '›']);
            next.chars().next().is_some_and(|c| is_space(c) || is_script_punctuation(c))
        });
        let Some(close) = close.filter(|_| ends) else {
            from = step(whole.start());
            continue;
        };
        from = close + 1;
        let encoded = &text[begin..close];
        let path = percent_decode(encoded).unwrap_or_else(|| encoded.to_owned());
        let label = ESCAPE.replace_all(label, |found: &regex::Captures| match (found.get(1), found.get(2)) {
            (Some(escaped), _) => escaped.as_str().to_owned(),
            (_, Some(code)) if code.as_str() == "1" => "[".to_owned(),
            _ => "]".to_owned(),
        });
        // What was attached in the window, such as a comment on a diff, is named by its label.
        if path.starts_with("rs3-context://") {
            found.push(Mention { range: whole.start() + open[1].len()..close + 1, path: label.into_owned() });
            continue;
        }
        let external = SCHEME.is_match(&path) && !DRIVE.is_match(&path);
        if !encoded.starts_with("//") && !external && label == file_name(&path) {
            found.push(Mention { range: whole.start() + open[1].len()..close + 1, path });
        }
    }
}

fn typed_mentions(text: &str, found: &mut Vec<Mention>) {
    static AT: LazyLock<Regex> = LazyLock::new(|| pattern(r#"(^|\s)@(?:"((?:\\.|[^"\\])*)"|([^\s@"]+))"#));
    static PACKAGE: LazyLock<Regex> = LazyLock::new(|| pattern(r#"^[a-z0-9][a-z0-9._-]*/[a-z0-9][a-z0-9._-]*(?:/[^\s@"]+)*$"#));
    static DECORATOR: LazyLock<Regex> = LazyLock::new(|| pattern(r"^[\p{ID_Start}_$][\p{ID_Continue}.$\u{200c}\u{200d}]*\("));
    static ESCAPE: LazyLock<Regex> = LazyLock::new(|| pattern(r#"\\(["\\])"#));
    let mut from = 0;
    while let Some(at) = AT.captures_at(text, from) {
        let whole = at.get(0).unwrap();
        if !text[whole.end()..].chars().next().is_some_and(is_space) {
            from = text[whole.start()..].chars().next().map_or(text.len(), |c| whole.start() + c.len_utf8());
            continue;
        }
        from = whole.end();
        let start = whole.start() + at[1].len();
        let (path, end) = match (at.get(2), at.get(3)) {
            (Some(quoted), _) => (ESCAPE.replace_all(quoted.as_str(), "$1").into_owned(), whole.end()),
            (_, Some(raw)) => {
                let path = without_trailing_punctuation(raw.as_str());
                if PACKAGE.is_match(path) || DECORATOR.is_match(path) {
                    continue;
                }
                (path.to_owned(), whole.end() - (raw.len() - path.len()))
            }
            _ => continue,
        };
        if !path.is_empty() {
            found.push(Mention { range: start..end, path });
        }
    }
}

fn without_trailing_punctuation(path: &str) -> &str {
    let extra = |open: char, close: char| path.matches(close).count() as isize - path.matches(open).count() as isize;
    let (mut ascii, mut wide) = (extra('(', ')'), extra('（', '）'));
    let mut end = path.len();
    while let Some(c) = path[..end].chars().next_back() {
        match c {
            ')' if ascii > 0 => ascii -= 1,
            '）' if wide > 0 => wide -= 1,
            ')' | '）' | '（' => break,
            '.' | ',' | '!' | '?' | ';' | ':' | '…' | '’' | '”' | '»' | '›' => {}
            c if is_script_punctuation(c) => {}
            _ => break,
        }
        end -= c.len_utf8();
    }
    &path[..end]
}

pub fn file_name(path: &str) -> &str {
    path.rsplit(['/', '\\']).next().unwrap_or(path)
}

fn percent_decode(text: &str) -> Option<String> {
    let bytes = text.as_bytes();
    let (mut out, mut at) = (Vec::with_capacity(bytes.len()), 0);
    while at < bytes.len() {
        if bytes[at] == b'%' {
            out.push(u8::from_str_radix(text.get(at + 1..at + 3)?, 16).ok()?);
            at += 3;
        } else {
            out.push(bytes[at]);
            at += 1;
        }
    }
    String::from_utf8(out).ok()
}

/// The link the composer writes for a file.
pub fn file_link(path: &str) -> String {
    let mut label = String::new();
    for c in file_name(path).chars() {
        match c {
            '[' => label.push_str("&#91;"),
            ']' => label.push_str("&#93;"),
            '\\' | '*' | '_' | '~' | '&' | '`' | '<' => label.extend(['\\', c]),
            c => label.push(c),
        }
    }
    let mut target = String::new();
    for byte in path.bytes() {
        if byte.is_ascii_alphanumeric() || b"-_.!~*';/:@=+$,".contains(&byte) {
            target.push(byte as char);
        } else {
            target.push_str(&format!("%{byte:02X}"));
        }
    }
    // Without `./`, `C:x` or `a:b` would read as a URL.
    static SCHEME: LazyLock<Regex> = LazyLock::new(|| pattern(r"(?i)^[a-z][a-z\d+.-]*:"));
    static ROOTED: LazyLock<Regex> = LazyLock::new(|| pattern(r"(?i)^(?:[a-z]:[\\/]|[\\/])"));
    let dot = SCHEME.is_match(path) && !ROOTED.is_match(path);
    format!("[{label}]({}{target})", if dot { "./" } else { "" })
}
