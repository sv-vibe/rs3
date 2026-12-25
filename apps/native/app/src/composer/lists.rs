//! Tab, Shift+Tab and Enter in lists, as edits of the Markdown: a port of the web's `listContinuation.ts`.
use super::{
    doc::{content_column, indent_width, next_number},
    inline::mentions,
};
use regex::Regex;
use std::{collections::HashMap, ops::Range, sync::LazyLock};

#[derive(Debug, PartialEq)]
pub struct Edit {
    pub range: Range<usize>,
    pub text: String,
    pub caret: usize,
}

#[derive(Clone, Debug)]
struct Marker {
    indent: String,
    /// The bullet, or the digits of a number.
    mark: String,
    /// `.` or `)` for a number.
    delimiter: Option<char>,
    task: bool,
    space: String,
    end: usize,
    column: usize,
}

impl Marker {
    fn width(&self) -> usize {
        indent_width(&self.indent, 0)
    }

    fn number(&self) -> u64 {
        self.mark.parse().unwrap_or(0)
    }

    fn after(&self) -> String {
        match self.delimiter {
            Some(delimiter) => next_number(&format!("{}{delimiter}", self.mark)),
            None => self.mark.clone(),
        }
    }

    fn next(&self) -> String {
        format!("{}{} {}", self.indent, self.after(), if self.task { "[ ] " } else { "" })
    }
}

fn marker(line: &str) -> Option<Marker> {
    static ORDERED: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^([0-9]{1,9})([.)])([ \t]+|\s*$)").unwrap());
    static BOX: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^\[[ xX]\]([ \t]+|\s*$)").unwrap());
    static TASK: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^([-*+])([ \t]{1,4})\[[ xX]\]([ \t]+|\s*$)").unwrap());
    static BULLET: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^([-*+])([ \t]+|\s*$)").unwrap());
    let rest = line.trim_start_matches([' ', '\t']);
    let indent = &line[..line.len() - rest.len()];
    let start = indent.len();
    if let Some(found) = ORDERED.captures(rest) {
        let space = &found[3];
        let checkbox = (!space.is_empty()).then(|| BOX.captures(&rest[found[0].len()..])).flatten();
        return Some(Marker {
            indent: indent.into(),
            mark: found[1].into(),
            delimiter: found[2].chars().next(),
            task: checkbox.is_some(),
            space: checkbox.as_ref().map_or(space, |checkbox| checkbox.get(1).unwrap().as_str()).into(),
            end: start + found[0].len() + checkbox.map_or(0, |checkbox| checkbox[0].len()),
            column: content_column(indent, found[1].len() + 1, space),
        });
    }
    if let Some(found) = TASK.captures(rest).filter(|found| indent_width(&found[2], indent_width(indent, 0) + 1) <= 4) {
        return Some(Marker {
            indent: indent.into(),
            mark: found[1].into(),
            delimiter: None,
            task: true,
            space: found[3].into(),
            end: start + found[0].len(),
            column: content_column(indent, 1, &found[2]),
        });
    }
    let found = BULLET.captures(rest)?;
    Some(Marker { indent: indent.into(), mark: found[1].into(), delimiter: None, task: false, space: found[2].into(), end: start + found[0].len(), column: content_column(indent, 1, &found[2]) })
}

/// The Markdown, and where its mentions are: no line starts inside one.
struct Source<'a> {
    value: &'a str,
    chips: Vec<Range<usize>>,
}

impl<'a> Source<'a> {
    fn new(value: &'a str) -> Self {
        Source { value, chips: mentions(value).into_iter().map(|mention| mention.range).collect() }
    }

    fn line(&self, at: usize) -> Range<usize> {
        line(self.value, at)
    }

    fn in_chip(&self, at: usize) -> bool {
        self.chips.iter().any(|chip| chip.start < at && at < chip.end)
    }

    /// The items directly above a line, nearest first.
    fn above(&self, start: usize) -> impl Iterator<Item = Marker> {
        let mut start = start;
        std::iter::from_fn(move || {
            let end = start.checked_sub(1)?;
            start = self.line(end).start;
            while let Some(chip) = self.chips.iter().find(|chip| chip.start < start && start < chip.end) {
                start = self.line(chip.start).start;
            }
            marker(&self.value[start..end])
        })
    }

    fn parent(&self, start: usize, item: &Marker) -> Option<Marker> {
        self.above(start).find(|above| above.width() < item.width())
    }
}

fn line(value: &str, at: usize) -> Range<usize> {
    let start = value[..at].rfind('\n').map_or(0, |at| at + 1);
    start..value[at..].find('\n').map_or(value.len(), |end| at + end)
}

/// Where the items left under a lifted one end up.
struct Lifted {
    column: usize,
    shift: isize,
    selected: usize,
    continues: bool,
}

impl Default for Lifted {
    fn default() -> Self {
        Lifted { column: 0, shift: 0, selected: 0, continues: true }
    }
}

struct Following {
    end: usize,
    text: String,
}

struct Moved {
    column: usize,
    shift: isize,
    from: String,
    indent: String,
}

fn spaces(count: isize) -> String {
    " ".repeat(count.max(0) as usize)
}

/// Numbers the items after `line_end` from `expected`, moving nested ones with a marker that changes width.
fn renumber(source: &Source, line_end: usize, item: &Marker, expected: u64, lifted: Lifted, moved_from: Option<usize>) -> Option<Following> {
    let value = source.value;
    let base = item.width();
    let (mut expected, mut position, mut copied, mut out) = (expected, line_end, line_end, String::new());
    let mut padding: Option<String> = None;
    let mut parents: Vec<Moved> = vec![];
    // The moved items the next line could nest under, by the indent each had and now has.
    let mut open: Vec<(String, String)> = vec![];
    let mut changed = false;
    while position < value.len() && expected <= 999_999_999 {
        let start = position + 1;
        let end = value[start..].find('\n').map_or(value.len(), |at| start + at);
        position = end;
        if source.in_chip(start) {
            continue;
        }
        let line = &value[start..end];
        let width = indent_width(line, 0);
        let selected = start < lifted.selected;
        if line.trim().is_empty() {
            break;
        }
        if moved_from.is_some_and(|from| selected && width > from) {
            continue;
        }
        if width < base || moved_from.is_some() && !line.starts_with(&item.indent) {
            break;
        }
        while parents.last().is_some_and(|parent| parent.column > width) {
            parents.pop();
        }
        if width > base {
            let shift = if selected { lifted.shift } else { 0 };
            if (width as isize + shift) < lifted.column as isize {
                padding.get_or_insert_default();
            }
            if parents.is_empty() {
                continue;
            }
            let indent = &line[..line.len() - line.trim_start_matches([' ', '\t']).len()];
            let parent = parents.iter().rposition(|parent| indent.starts_with(&parent.from));
            let mut moved = match parent {
                Some(index) => {
                    parents.truncate(index + 1);
                    let parent = &parents[index];
                    parent.indent.clone() + &spaces(width as isize + parent.shift - indent_width(&parent.indent, 0) as isize)
                }
                None => indent.to_owned(),
            };
            while let Some((from, to)) = open.last() {
                if indent != from && indent.starts_with(from.as_str()) {
                    break;
                }
                if moved.starts_with(to.as_str()) {
                    moved = to.clone();
                }
                open.pop();
            }
            out.push_str(&value[copied..start]);
            out.push_str(&moved);
            changed = true;
            copied = start + indent.len();
            if let Some(child) = marker(line) {
                open.push((indent.to_owned(), moved.clone()));
                if parent.is_some() && let Some(after) = marker(&format!("{moved}{}", &line[indent.len()..])) {
                    parents.push(Moved { column: child.column, shift: after.column as isize - child.column as isize, from: indent.to_owned(), indent: moved });
                }
            }
            continue;
        }
        let Some(current) = marker(line).filter(|current| current.delimiter.is_some() && current.delimiter == item.delimiter) else { break };
        let number_end = start + current.indent.len() + current.mark.len();
        if selected && !lifted.continues {
            break;
        }
        let pad = padding.get_or_insert_with(|| if selected { String::new() } else { spaces(lifted.column as isize - base as isize) }).clone();
        let padded = format!("{}{pad}", current.indent);
        let indent = if open.iter().any(|(_, to)| padded.starts_with(to.as_str())) { current.indent.clone() } else { padded };
        open.clear();
        let number = if current.mark.starts_with('0') { format!("{expected:0width$}", width = current.mark.len()) } else { expected.to_string() };
        if indent != current.indent || number != current.mark {
            out.push_str(&value[copied..start]);
            out.push_str(&indent);
            out.push_str(&number);
            changed = true;
            copied = number_end;
            let from = current.indent.clone();
            if indent != from {
                parents.push(Moved { column: base + 1, shift: pad.len() as isize, from: from.clone(), indent: indent.clone() });
            }
            if (!pad.is_empty() || number.len() != current.mark.len()) && let Some(after) = marker(&format!("{indent}{number}{}", &value[number_end..end])) {
                let shift = after.column as isize - current.column as isize;
                if !pad.is_empty() || shift != 0 {
                    parents.push(Moved { column: current.column, shift, from, indent });
                }
            }
        }
        expected += 1;
    }
    changed.then_some(Following { end: copied, text: out })
}

/// Two renumberings of the same lines: the first ends before the second begins changing.
fn both(first: Option<Following>, second: Option<Following>, line_end: usize) -> Option<Following> {
    match (first, second) {
        (Some(first), Some(second)) => Some(Following { end: second.end, text: first.text + second.text.get(first.end - line_end..).unwrap_or_default() }),
        (first, second) => first.or(second),
    }
}

pub fn enter(value: &str, at: usize) -> Option<Edit> {
    let source = Source::new(value);
    let line = source.line(at);
    let item = marker(&value[line.clone()]).filter(|item| !item.space.is_empty())?;
    let marker_end = line.start + item.end;
    if at < marker_end || source.in_chip(at) {
        return None;
    }
    if value[marker_end..line.end].trim().is_empty() {
        let parent = source.parent(line.start, &item);
        let replacement = parent.as_ref().map(Marker::next).unwrap_or_default();
        let caret = line.start + replacement.len();
        let end = at.max(marker_end);
        let renumbered = parent.as_ref().filter(|parent| parent.delimiter.is_some()).and_then(|parent| renumber(&source, line.end, parent, parent.number() + 2, Lifted::default(), None));
        let lifted = parent.as_ref().and_then(|_| marker(&format!("{replacement}{}", &value[end..line.end])));
        let left = lifted.filter(|_| item.delimiter.is_some()).and_then(|lifted| {
            renumber(&source, line.end, &item, 1, Lifted { column: lifted.column, shift: lifted.column as isize - item.column as isize, ..Lifted::default() }, None)
        });
        return Some(match both(left, renumbered, line.end) {
            Some(following) => Edit { range: line.start..following.end, text: replacement + &value[end..line.end] + &following.text, caret },
            None => Edit { range: line.start..end, text: replacement, caret },
        });
    }
    let insertion = format!("\n{}", item.next());
    let caret = at + insertion.len();
    let renumbered = item.delimiter.and_then(|_| renumber(&source, line.end, &item, item.number() + 2, Lifted::default(), None));
    Some(match renumbered {
        Some(following) => Edit { range: at..following.end, text: insertion + &value[at..line.end] + &following.text, caret },
        None => Edit { range: at..at, text: insertion, caret },
    })
}

pub fn indent(value: &str, start: usize, end: usize) -> Option<Edit> {
    if start == end { indent_line(value, start, 0) } else { selected_lines(value, start, end, indent_line) }
}

pub fn outdent(value: &str, start: usize, end: usize) -> Option<Edit> {
    if start == end { outdent_line(value, start, 0) } else { selected_lines(value, start, end, outdent_line) }
}

fn finish(value: &str, line: Range<usize>, replaced: usize, replacement: String, at: usize, indent: usize, following: Option<Following>) -> Edit {
    let caret = if at < replaced { line.start + indent } else { at - replaced + line.start + replacement.len() };
    match following {
        Some(following) => Edit { range: line.start..following.end, text: replacement + &value[replaced..line.end] + &following.text, caret },
        None => Edit { range: line.start..replaced, text: replacement, caret },
    }
}

fn nested_number(item: &Marker, previous: Option<&Marker>) -> (usize, String) {
    let Some(delimiter) = item.delimiter else { return (0, String::new()) };
    let number = match previous.filter(|previous| previous.delimiter == Some(delimiter)) {
        Some(previous) => previous.after().trim_end_matches(delimiter).to_owned(),
        None => "1".to_owned(),
    };
    (item.mark.len(), number)
}

fn indent_line(value: &str, at: usize, selected: usize) -> Option<Edit> {
    let source = Source::new(value);
    let line = source.line(at);
    let item = marker(&value[line.clone()])?;
    if source.in_chip(at) {
        return None;
    }
    let width = item.width();
    let mut child: Option<Marker> = None;
    for above in source.above(line.start) {
        let above_width = above.width();
        if above_width < width {
            break;
        }
        if above_width > width {
            if child.as_ref().is_none_or(|child| above_width < child.width()) {
                child = Some(above);
            }
            continue;
        }
        let indent = child.as_ref().map_or_else(|| above.indent.clone() + &spaces(above.column as isize - above_width as isize), |child| child.indent.clone());
        let (replaced, number) = nested_number(&item, child.as_ref());
        let following = item.delimiter.and_then(|_| {
            let renumbered = renumber(&source, line.end, &item, item.number(), Lifted::default(), None);
            let nested = Marker { indent: indent.clone(), mark: number.clone(), ..item.clone() };
            let adopted = renumber(&source, line.end, &nested, nested.number() + 1, Lifted { selected, ..Lifted::default() }, Some(width));
            both(adopted, renumbered, line.end)
        });
        let replaced = line.start + item.indent.len() + replaced;
        return Some(finish(value, line, replaced, format!("{indent}{number}"), at, indent.len(), following));
    }
    Some(Edit { range: line.start..line.start, text: "  ".into(), caret: at + 2 })
}

fn outdent_line(value: &str, at: usize, selected: usize) -> Option<Edit> {
    let source = Source::new(value);
    let line = source.line(at);
    let item = marker(&value[line.clone()]).filter(|item| !item.indent.is_empty())?;
    if source.in_chip(at) {
        return None;
    }
    let parent = source.parent(line.start, &item);
    // With no parent above, undo one step of Tab's two spaces.
    let indent = parent.as_ref().map_or_else(|| item.indent.strip_prefix('\t').or(item.indent.strip_prefix("  ")).or(item.indent.strip_prefix(' ')).unwrap_or_default().to_owned(), |parent| parent.indent.clone());
    let continues = item.delimiter.is_some() && parent.as_ref().is_some_and(|parent| parent.delimiter == item.delimiter);
    let (replaced, number) = if continues { nested_number(&item, parent.as_ref()) } else { (0, String::new()) };
    let replaced = line.start + item.indent.len() + replaced;
    let replacement = format!("{indent}{number}");
    let renumbered = parent.as_ref().filter(|_| continues).and_then(|parent| renumber(&source, line.end, parent, parent.number() + 2, Lifted::default(), None));
    let column = marker(&format!("{replacement}{}", &value[replaced..line.end]))?.column;
    let left = item.delimiter.and_then(|_| renumber(&source, line.end, &item, 1, Lifted { column, shift: column as isize - item.column as isize, selected, continues }, None));
    let following = both(left, renumbered, line.end);
    Some(finish(value, line, replaced, replacement, at, indent.len(), following))
}

struct Root {
    index: usize,
    width: usize,
}

struct Child {
    index: usize,
    width: usize,
    parent: usize,
    root: usize,
}

fn starts(value: &str) -> Vec<usize> {
    std::iter::once(0).chain(value.match_indices('\n').map(|(at, _)| at + 1)).collect()
}

fn column_at(value: &str, at: usize) -> isize {
    marker(&value[line(value, at)]).map_or(0, |marker| marker.column as isize)
}

/// Applies a one-line edit to every list line the selection touches. A line whose parent is also
/// selected moves with it; the others are edited shallowest first, so each still finds its original
/// siblings and parent above it.
fn selected_lines(value: &str, start: usize, end: usize, edit_line: fn(&str, usize, usize) -> Option<Edit>) -> Option<Edit> {
    let source = Source::new(value);
    let original = starts(value);
    let (mut roots, mut children, mut open): (Vec<Root>, Vec<Child>, Vec<Child>) = (vec![], vec![], vec![]);
    let (mut end_line, mut from_end, mut at_start, mut last) = (0, 0, false, 0);
    for (index, at) in original.iter().copied().enumerate().take_while(|(_, at)| *at <= end) {
        let line_end = line(value, at).end;
        if end <= line_end {
            (end_line, from_end, at_start) = (index, line_end - end, end == at);
        }
        // A selection ending at the start of a line does not select that line.
        if line_end < start || at >= end {
            continue;
        }
        last = index;
        let Some(item) = marker(&value[at..line_end]).filter(|_| !source.in_chip(at)) else {
            open.clear();
            continue;
        };
        let width = item.width();
        while open.last().is_some_and(|above| above.width >= width) {
            open.pop();
        }
        let root = match open.last() {
            Some(parent) => {
                children.push(Child { index, width, parent: parent.index, root: parent.root });
                parent.root
            }
            None => {
                roots.push(Root { index, width });
                index
            }
        };
        open.push(Child { index, width, parent: 0, root });
    }
    roots.sort_by_key(|root| (root.width, root.index));
    let mut next = value.to_owned();
    let mut shifts: HashMap<usize, isize> = HashMap::new();
    let edit_at = |next: &mut String, shifts: &mut HashMap<usize, isize>, index: usize| {
        let now = starts(next);
        let Some(edit) = edit_line(next, now[index], line(next, now[last]).end) else { return };
        next.replace_range(edit.range, &edit.text);
        shifts.insert(index, column_at(next, starts(next)[index]) - column_at(value, original[index]));
    };
    let move_child = |next: &mut String, shifts: &mut HashMap<usize, isize>, child: &Child| {
        let Some(shift) = shifts.get(&child.parent).copied() else { return edit_at(next, shifts, child.index) };
        if shift != 0 {
            let at = starts(next)[child.index];
            let indent = next[at..].len() - next[at..].trim_start_matches([' ', '\t']).len();
            next.replace_range(at..at + indent, &spaces(child.width as isize + shift));
        }
        let moved = if shift == 0 { 0 } else { column_at(next, starts(next)[child.index]) - column_at(value, original[child.index]) };
        shifts.insert(child.index, moved);
    };
    // Children follow a root that moved deeper at once, so a later sibling does not take one for its
    // previous sibling; after a root moves shallower they wait, so none looks like a parent.
    let deeper = |shifts: &HashMap<usize, isize>, root: usize| shifts.get(&root).is_some_and(|shift| *shift > 0);
    for root in &roots {
        edit_at(&mut next, &mut shifts, root.index);
        if deeper(&shifts, root.index) {
            for child in children.iter().filter(|child| child.root == root.index) {
                move_child(&mut next, &mut shifts, child);
            }
        }
    }
    for child in &children {
        if !deeper(&shifts, child.root) {
            move_child(&mut next, &mut shifts, child);
        }
    }
    if next == value {
        return None;
    }
    let line = line(&next, starts(&next)[end_line]);
    let caret = if at_start { line.start } else { line.start.max(line.end.saturating_sub(from_end)) };
    Some(Edit { range: 0..value.len(), text: next, caret })
}
