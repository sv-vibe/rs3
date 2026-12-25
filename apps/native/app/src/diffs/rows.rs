//! The rows one file of a diff is drawn as.
use gpui_kit::SharedString;
use rs3_core::diff::{Change, Contents, Excerpt, FileDiff, Kind, review_lines};
use std::{collections::HashMap, ops::Range, sync::Arc};

/// How many hidden lines one step reveals.
pub const STEP: usize = 20;

#[derive(Clone, Debug, PartialEq)]
pub enum Row {
    Header,
    /// Says what a file without lines, or besides them, went through.
    Notice(SharedString),
    Image,
    /// Hidden unchanged lines before hunk `at`. How many come after the last hunk may be unknown.
    Gap { at: usize, hidden: Option<usize>, up: bool, down: bool },
    /// A line, by its place in `Lines::all`.
    Line(usize),
    /// The old and the new side of one row.
    Pair(Option<usize>, Option<usize>),
    Comment(usize),
    Draft,
    End,
}

#[derive(Debug)]
enum Part {
    /// Lines of a gap whose text is known.
    Hidden(usize, Range<usize>),
    Unknown(usize, Option<usize>),
    Hunk(Range<usize>),
}

/// Everything a file can show, whatever is folded.
#[derive(Default)]
pub struct Lines {
    pub all: Vec<Excerpt>,
    parts: Vec<Part>,
}

/// How far each gap is open, from its top and its bottom.
pub type Open = HashMap<usize, (usize, usize)>;

impl Lines {
    pub fn new(file: &FileDiff, contents: Option<&Arc<Contents>>, can_expand: bool) -> Self {
        let all = review_lines(file, contents.map(|contents| &**contents));
        let (mut parts, mut at) = (Vec::new(), 0);
        for hunk in 0..=file.hunks.len() {
            if let Some((_, _, length)) = file.gap(hunk, contents.map(|contents| &**contents)) {
                if contents.is_some() {
                    parts.push(Part::Hidden(hunk, at..at + length));
                    at += length;
                } else {
                    parts.push(Part::Unknown(hunk, Some(length)));
                }
            }
            match file.hunks.get(hunk) {
                Some(hunk) => {
                    parts.push(Part::Hunk(at..at + hunk.lines.len()));
                    at += hunk.lines.len();
                }
                // Git ends a hunk with three unchanged lines unless the file ends first.
                None if contents.is_none() && can_expand && matches!(file.change, Change::Modified | Change::RenamedAndModified) => {
                    let tail = file.hunks.last().map_or(0, |hunk| hunk.lines.iter().rev().take_while(|line| line.kind == Kind::Context).count());
                    if tail >= 3 {
                        parts.push(Part::Unknown(hunk, None));
                    }
                }
                None => {}
            }
        }
        Lines { all, parts }
    }

    /// The gap that hides a line, unless it is open that far.
    pub fn hiding(&self, line: usize, open: &Open) -> Option<(usize, Range<usize>)> {
        self.parts.iter().find_map(|part| match part {
            Part::Hidden(at, lines) if lines.contains(&line) => {
                let (top, bottom) = open.get(at).copied().unwrap_or_default();
                (line >= lines.start + top && line + bottom < lines.end).then(|| (*at, lines.clone()))
            }
            _ => None,
        })
    }

    pub fn hunks(&self) -> impl Iterator<Item = Range<usize>> + '_ {
        self.parts.iter().filter_map(|part| if let Part::Hunk(lines) = part { Some(lines.clone()) } else { None })
    }

    /// Stretches without a hole, for colouring code that spans lines.
    pub fn stretches(&self) -> Vec<Range<usize>> {
        let mut found: Vec<Range<usize>> = Vec::new();
        for part in &self.parts {
            if let Part::Hidden(_, lines) | Part::Hunk(lines) = part {
                match found.last_mut() {
                    Some(last) if last.end == lines.start && self.all.get(lines.start).zip(self.all.get(lines.start.wrapping_sub(1))).is_some_and(|(next, last)| next.at.1 == last.at.1 + last.new.is_some() as usize) => last.end = lines.end,
                    _ => found.push(lines.clone()),
                }
            }
        }
        found
    }

    /// The rows below the header. `after` names what stands under a line.
    pub fn rows(&self, split: bool, open: &Open, after: &HashMap<usize, Vec<Row>>) -> Vec<Row> {
        let mut rows = Vec::new();
        let plain = |rows: &mut Vec<Row>, lines: Range<usize>| {
            for line in lines {
                rows.push(if split { Row::Pair(Some(line), Some(line)) } else { Row::Line(line) });
                rows.extend(after.get(&line).into_iter().flatten().cloned());
            }
        };
        for (index, part) in self.parts.iter().enumerate() {
            let (first, last) = (index == 0, index + 1 == self.parts.len());
            match part {
                Part::Unknown(at, hidden) => rows.push(Row::Gap { at: *at, hidden: *hidden, up: !first, down: !last }),
                Part::Hidden(at, lines) => {
                    let (top, bottom) = open.get(at).copied().unwrap_or_default();
                    if top + bottom >= lines.len() {
                        plain(&mut rows, lines.clone());
                        continue;
                    }
                    plain(&mut rows, lines.start..lines.start + top);
                    rows.push(Row::Gap { at: *at, hidden: Some(lines.len() - top - bottom), up: !first, down: !last });
                    plain(&mut rows, lines.end - bottom..lines.end);
                }
                Part::Hunk(lines) => {
                    let mut at = lines.start;
                    while at < lines.end {
                        let run = |from: usize, kind: Kind| from + self.all[from..lines.end].iter().take_while(|line| line.kind == kind).count();
                        let unchanged = run(at, Kind::Context);
                        plain(&mut rows, at..unchanged);
                        let removed = run(unchanged, Kind::Removed);
                        let added = run(removed, Kind::Added);
                        if split {
                            for step in 0..(removed - unchanged).max(added - removed) {
                                let (old, new) = ((unchanged + step < removed).then_some(unchanged + step), (removed + step < added).then_some(removed + step));
                                rows.push(Row::Pair(old, new));
                                rows.extend([old, new].into_iter().flatten().filter_map(|line| after.get(&line)).flatten().cloned());
                            }
                        } else {
                            plain(&mut rows, unchanged..added);
                        }
                        at = added;
                    }
                }
            }
        }
        rows
    }
}

/// What to say about a file besides its lines.
pub fn notices(file: &FileDiff) -> Vec<SharedString> {
    let mut notices = Vec::new();
    if let (Some(old), Some(new)) = (&file.previous_mode, &file.mode)
        && old != new
    {
        notices.push(format!("File mode changed from {old} to {new}").into());
    }
    if file.hunks.is_empty() {
        match file.change {
            _ if file.is_binary => notices.push("Binary file not shown".into()),
            Change::Renamed => notices.push("File renamed without changes".into()),
            Change::Added => notices.push("Empty file added".into()),
            Change::Deleted => notices.push("Empty file deleted".into()),
            _ if notices.is_empty() => notices.push("No changes to show".into()),
            _ => {}
        }
    }
    notices
}

/// Tabs drawn as the web's two columns, and very long lines cut.
pub const TAB: &str = "  ";
const LONGEST: usize = 5_000;

pub fn shown(text: &str) -> (String, usize) {
    let end = text.floor_char_boundary(LONGEST.min(text.len()));
    let mut out = text[..end].replace('\t', TAB);
    let code = out.len();
    if end < text.len() {
        out.push_str(&format!(" …[{} more characters]", text[end..].chars().count()));
    }
    (out, code)
}

/// The place in the drawn text of a place in the line.
pub fn to_shown(text: &str, at: usize) -> usize {
    let end = text.floor_char_boundary(at.min(LONGEST).min(text.len()));
    end + text[..end].matches('\t').count() * (TAB.len() - 1)
}

/// The place in the line of a place in the drawn text. The cut end of a line stands for all of it.
pub fn from_shown(text: &str, at: usize) -> usize {
    let mut drawn = 0;
    for (index, c) in text.char_indices() {
        if drawn >= at {
            return index;
        }
        if index >= LONGEST {
            break;
        }
        drawn += if c == '\t' { TAB.len() } else { c.len_utf8() };
    }
    text.len()
}

/// Columns a line takes, near enough to size the horizontal scroll.
pub fn columns(text: &str) -> usize {
    text.chars().take(LONGEST).map(|c| if c == '\t' { TAB.len() } else if c >= '\u{1100}' { 2 } else { 1 }).sum()
}

#[cfg(test)]
mod tests {
    use super::*;
    use rs3_core::diff::parse;

    const PATCH: &str = "--- a\n+++ a\n@@ -5,4 +5,5 @@\n e\n-f\n+F\n+f2\n g\n h\n";

    fn letters() -> (String, String) {
        let old: Vec<String> = ('a'..='z').map(|c| c.to_string()).collect();
        let mut new = old.clone();
        new.splice(5..6, ["F".to_owned(), "f2".to_owned()]);
        (old.join("\n"), new.join("\n"))
    }

    #[test]
    fn gaps_open_from_both_ends_and_comments_stay_under_their_line() {
        let file = parse(PATCH).remove(0);
        let lines = Lines::new(&file, None, true);
        let after = HashMap::from([(2, vec![Row::Comment(0)])]);
        let rows = lines.rows(false, &Open::new(), &after);
        assert_eq!(rows[..5], [Row::Gap { at: 0, hidden: Some(4), up: false, down: true }, Row::Line(0), Row::Line(1), Row::Line(2), Row::Comment(0)]);
        assert_eq!(lines.rows(true, &Open::new(), &after)[2..5], [Row::Pair(Some(1), Some(2)), Row::Comment(0), Row::Pair(None, Some(3))]);

        let (old, new) = letters();
        let contents = Arc::new(file.contents(&old, &new).unwrap());
        let lines = Lines::new(&file, Some(&contents), true);
        let open = Open::from([(0, (0, 1)), (1, (2, 3))]);
        let text: String = lines.rows(false, &open, &HashMap::new()).iter().map(|row| match row {
            Row::Line(line) => lines.all[*line].text.clone(),
            Row::Gap { hidden, .. } => format!("({})", hidden.unwrap()),
            _ => "?".into(),
        }).collect();
        assert_eq!(text, "(3)defFf2ghij(13)xyz");
        assert_eq!(lines.hiding(0, &open).unwrap().0, 0);
        assert!(lines.hiding(3, &open).is_none());
        assert_eq!(lines.stretches(), vec![0..28]);
    }

    #[test]
    fn places_survive_tabs_and_cut_lines() {
        let line = "\ta\tb";
        for at in [0, 1, 2, 3, 4] {
            assert_eq!(from_shown(line, to_shown(line, at)), at);
        }
        let long = "x".repeat(9_000);
        assert_eq!(from_shown(&long, shown(&long).0.len()), long.len());
    }
}
