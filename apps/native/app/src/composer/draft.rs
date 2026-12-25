//! Editing: what each key does to the document, as the web composer does it.
use super::{doc::*, inline::*, lists};
use regex::Regex;
use std::{ops::Range, rc::Rc, sync::LazyLock};
use unicode_segmentation::UnicodeSegmentation as _;

/// Typing within this time is undone together.
const GROUP_MS: u64 = 1000;

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Selection {
    pub anchor: Pos,
    pub head: Pos,
}

impl Selection {
    pub fn caret(at: Pos) -> Self {
        Selection { anchor: at, head: at }
    }

    pub fn is_empty(&self) -> bool {
        self.anchor == self.head
    }

    pub fn start(&self) -> Pos {
        self.anchor.min(self.head)
    }

    pub fn end(&self) -> Pos {
        self.anchor.max(self.head)
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Change {
    Insert,
    Delete,
    Other,
}

type State = (Blocks, Selection);

#[derive(Clone, Default)]
struct History {
    done: Vec<State>,
    undone: Vec<State>,
    last: Option<Change>,
    time: Option<u64>,
    touched: Option<(Pos, Pos)>,
}

#[derive(Clone)]
pub struct Draft {
    pub blocks: Blocks,
    pub selection: Selection,
    /// The styles the next typed text takes, when they differ from its surroundings.
    stored: Option<Marks>,
    history: History,
    /// The state Backspace returns to right after a shortcut converted, with the typed text literal.
    converted: Option<Box<State>>,
    /// The text an input method is still composing.
    pub composing: Option<(Pos, usize)>,
    /// A line with a list marker the user may still be typing.
    pending: Option<usize>,
    /// Two backticks typed as a pair: the line, the bytes before them and the bytes after them.
    pair: Option<(usize, usize, usize)>,
    /// Selected with Select all, which takes the kind of the lines along with their text.
    all: bool,
    /// Counts changes to the text.
    pub revision: u64,
    pub now: u64,
}

pub enum Entered {
    Edited,
    Send,
}

fn pos(block: usize, at: usize) -> Pos {
    Pos { block, at }
}

/// The styles text typed at `at` takes from its surroundings.
fn marks_at(inline: &Inline, at: usize) -> Marks {
    let (before, after) = (inline.before(at), inline.after(at));
    let (main, other) = if before.is_some() { (before, after) } else { (after, None) };
    let marks = main.map_or(0, |run| run.marks);
    if other.is_some_and(|run| run.marks & SOURCE != 0) { marks } else { marks & !SOURCE }
}

fn spaces_only(text: &str) -> bool {
    text.chars().all(is_space)
}

/// Stretches of a line shown as Markdown source.
fn sources(inline: &Inline) -> Vec<Range<usize>> {
    let mut found: Vec<Range<usize>> = vec![];
    for (range, run) in inline.spans() {
        if run.marks & SOURCE != 0 {
            match found.last_mut() {
                Some(last) if last.end == range.start => last.end = range.end,
                _ => found.push(range),
            }
        }
    }
    found
}

/// Takes in delimiters typed beside the source, like a closing `**` retyped after its text.
fn with_delimiters(inline: &Inline, range: Range<usize>) -> Range<usize> {
    let delimiter = |c: &char| matches!(c, '*' | '_' | '~' | '`');
    let plain = |run: Option<&Run>| run.is_some_and(|run| run.marks == 0 && run.chip.is_none());
    let mut out = range.clone();
    if plain(inline.before(range.start)) {
        let from = inline.spans().find(|(span, _)| span.start < range.start && range.start <= span.end).map_or(0, |(span, _)| span.start);
        let text = &inline.text[from..range.start];
        let mut count = text.chars().rev().take_while(delimiter).count();
        let slashes = text[..text.len() - count].bytes().rev().take_while(|byte| *byte == b'\\').count();
        if count > 0 && slashes % 2 == 1 {
            count -= 1;
        }
        out.start -= count;
    }
    if plain(inline.after(range.end)) {
        let to = inline.spans().find(|(span, _)| span.start <= range.end && range.end < span.end).map_or(range.end, |(span, _)| span.end);
        out.end += inline.text[range.end..to].chars().take_while(delimiter).count();
    }
    out
}

/// Parses shown source back into styles, and returns where each byte offset went.
fn collapse(inline: &Inline, range: Range<usize>) -> (Inline, Vec<Range<usize>>) {
    let part = inline.slice(range.clone());
    let mut parsed = Inline::default();
    let mut dropped = vec![];
    for (piece, marks) in unit_runs(&units(&part.text)) {
        match marks {
            None => dropped.push(range.start + piece.start..range.start + piece.end),
            Some(marks) => {
                let text = part.slice(piece);
                for (span, run) in text.spans() {
                    parsed.push(&text.text[span], Run { marks: run.marks & !SOURCE | marks, ..run.clone() });
                }
            }
        }
    }
    let mut out = inline.clone();
    out.replace(range, &parsed);
    (out, dropped)
}

struct Styled {
    range: Range<usize>,
    /// Where each delimiter goes, whether it closes, and its text.
    markers: Vec<(usize, bool, String)>,
}

fn styled(inline: &Inline) -> Vec<Styled> {
    let (mut found, mut depth): (Vec<Styled>, usize) = (vec![], 0);
    for (range, open, close, _) in delimited(inline) {
        if !open.is_empty() {
            if depth == 0 {
                found.push(Styled { range: range.clone(), markers: vec![] });
            }
            depth += open.len();
            found.last_mut().unwrap().markers.push((range.start, false, open));
        }
        if depth == 0 {
            continue;
        }
        let last = found.last_mut().unwrap();
        last.range.end = range.end;
        if !close.is_empty() {
            depth -= close.len();
            last.markers.push((range.end, true, close));
        }
    }
    found
}

/// The styled text with its delimiters written out, if that parses back to the same styles.
fn revealed(inline: &Inline, styled: &Styled) -> Option<Inline> {
    let range = &styled.range;
    let slashes = inline.text[..range.start].bytes().rev().take_while(|byte| *byte == b'\\').count();
    if slashes % 2 == 1 || with_delimiters(inline, range.clone()) != *range {
        return None;
    }
    let mut markers = styled.markers.clone();
    markers.sort_by_key(|(at, closing, _)| (*at, !closing));
    let (mut out, mut expected, mut at) = (Inline::default(), vec![], range.start);
    let mut take = |out: &mut Inline, expected: &mut Vec<Option<Marks>>, to: usize| {
        let part = inline.slice(at..to);
        for (span, run) in part.spans() {
            expected.extend(std::iter::repeat_n(Some(run.marks & !SOURCE), span.len()));
            out.push(&part.text[span], Run { marks: SOURCE, ..run.clone() });
        }
        at = to;
    };
    for (to, _, text) in &markers {
        take(&mut out, &mut expected, *to);
        out.push(text, Run { len: text.len(), marks: SOURCE, chip: None });
        expected.extend(std::iter::repeat_n(None, text.len()));
    }
    take(&mut out, &mut expected, range.end);
    (units(&out.text) == expected).then_some(out)
}

/// White space beside a style, which its delimiters cannot hold, loses the style with them.
fn without_edge_spaces(inline: &mut Inline, range: &Range<usize>) {
    let styled = |run: &Run| run.chip.is_none() && run.marks & CODE == 0 && run.marks & (BOLD | ITALIC | STRIKE) != 0;
    let (mut from, mut to) = (range.start, range.end);
    while let Some((span, _)) = inline.spans().find(|(span, run)| span.start < from && from <= span.end && styled(run)) {
        let text = &inline.text[span.start..from];
        let kept = text.trim_end_matches(is_space).len();
        from = span.start + kept;
        if kept > 0 || text.is_empty() {
            break;
        }
    }
    while let Some((span, _)) = inline.spans().find(|(span, run)| span.start <= to && to < span.end && styled(run)) {
        let text = &inline.text[to..span.end];
        let kept = text.trim_start_matches(is_space).len();
        to = span.end - kept;
        if kept > 0 {
            break;
        }
    }
    inline.mark(from..range.start, |marks| marks & CODE);
    inline.mark(range.end..to, |marks| marks & CODE);
}

impl Draft {
    pub fn new(value: &str) -> Self {
        let blocks = open(value);
        let mut draft = Draft {
            blocks,
            selection: Selection::default(),
            stored: None,
            history: History::default(),
            converted: None,
            composing: None,
            pending: None,
            pair: None,
            all: false,
            revision: 0,
            now: 0,
        };
        draft.selection = Selection::caret(draft.end());
        draft.show_source(false);
        draft
    }

    pub fn value(&self) -> String {
        write(&self.blocks).value
    }

    pub fn is_blank(&self) -> bool {
        self.blocks.iter().all(|block| block.is_paragraph() && spaces_only(&block.inline.text))
    }

    pub fn is_empty(&self) -> bool {
        matches!(&self.blocks[..], [only] if only.is_paragraph() && only.inline.is_empty())
    }

    pub fn end(&self) -> Pos {
        let last = self.blocks.len() - 1;
        pos(last, self.blocks[last].inline.len())
    }

    fn block(&self, index: usize) -> &Block {
        &self.blocks[index]
    }

    fn len(&self, index: usize) -> usize {
        self.blocks[index].inline.len()
    }

    fn edit(&mut self, index: usize) -> &mut Block {
        Rc::make_mut(&mut self.blocks[index])
    }

    fn set_kind(&mut self, index: usize, kind: Kind) {
        self.edit(index).kind = kind;
    }

    pub fn in_code(&self) -> bool {
        self.block(self.selection.start().block).is_code() && self.selection.anchor.block == self.selection.head.block
    }

    // History.

    /// Keeps the state before a change, unless the change continues the last one. `from`..`to` is what it touches.
    fn record(&mut self, change: Change, from: Pos, to: Pos) {
        let history = &mut self.history;
        if history.last.is_some_and(|last| last != change || change == Change::Other) {
            history.time = None;
        }
        let adjacent = history.touched.is_some_and(|(start, end)| from <= end && to >= start);
        if !history.time.is_some_and(|time| time + GROUP_MS >= self.now && adjacent) {
            history.done.push((self.blocks.clone(), self.selection));
        }
        history.undone.clear();
        history.last = Some(change);
        history.time = Some(self.now);
        history.touched = None;
        self.converted = None;
        self.all = false;
        self.revision += 1;
    }

    /// Finishes a change that left the caret after it.
    fn changed(&mut self, from: Pos, stored: Option<Marks>, typed: bool) {
        self.stored = stored;
        let from = from.min(self.selection.start());
        self.make_lists(Some(from));
        self.show_source(typed);
        self.history.touched = Some((from.min(self.selection.start()), self.selection.end()));
    }

    pub fn undo(&mut self) -> bool {
        let Some(state) = self.history.done.pop() else { return false };
        let now = (std::mem::take(&mut self.blocks), self.selection);
        self.history.undone.push(now);
        self.restore(state);
        true
    }

    pub fn redo(&mut self) -> bool {
        let Some(state) = self.history.undone.pop() else { return false };
        let now = (std::mem::take(&mut self.blocks), self.selection);
        self.history.done.push(now);
        self.restore(state);
        true
    }

    fn restore(&mut self, state: State) {
        (self.blocks, self.selection) = state;
        (self.stored, self.converted, self.composing, self.pending, self.pair) = (None, None, None, None, None);
        self.history.last = Some(Change::Other);
        self.history.time = None;
        self.revision += 1;
        self.show_source(false);
    }

    // Selection.

    pub fn select(&mut self, selection: Selection) {
        self.stored = None;
        self.converted = None;
        self.selection = selection;
        self.all = false;
        self.close_pair();
        self.make_lists(None);
        self.show_source(false);
    }

    /// Moving past the second of two backticks makes what was typed between them code.
    fn close_pair(&mut self) {
        let Some((index, before, after)) = self.pair.filter(|_| self.selection.is_empty() && self.composing.is_none()) else { return };
        let at = self.selection.head;
        let Some(inline) = self.blocks.get(index).map(|block| &block.inline).filter(|inline| before + after + 2 < inline.len()) else { return };
        let end = inline.len() - after;
        if at != pos(index, end) {
            return;
        }
        let part = inline.slice(before..end);
        let code = part.text.strip_prefix('`').and_then(|text| text.strip_suffix('`')).is_some_and(|text| !text.is_empty() && !text.contains('`'));
        if !code || part.runs.len() != 1 || part.runs[0].marks != 0 || part.runs[0].chip.is_some() || inline.text[..before].ends_with('`') || inline.text[end..].starts_with('`') {
            return;
        }
        self.record(Change::Other, pos(index, before), at);
        self.pair = None;
        let content = Inline::styled(&part.text[1..part.len() - 1], CODE);
        self.edit(index).inline.replace(before..end, &content);
        self.selection = Selection::caret(pos(index, end - 2));
        self.changed(pos(index, before), Some(0), true);
    }

    /// Selects without rewriting the text, as a pointer that is still down needs.
    pub fn drag(&mut self, selection: Selection) {
        self.stored = None;
        self.converted = None;
        self.selection = selection;
    }

    pub fn select_all(&mut self) {
        self.select(Selection { anchor: pos(0, 0), head: self.end() });
        self.all = true;
    }

    /// Selects by offsets in the Markdown. Placing the caret can show delimiters, so it is placed twice.
    pub fn select_markdown(&mut self, source: &str, start: usize, end: usize) {
        for _ in 0..2 {
            let written = write(&self.blocks);
            let at = |offset: usize| written.position(moved_offset(source, &written.value, offset).min(written.value.len()));
            self.select(Selection { anchor: at(start), head: at(end) });
        }
    }

    pub fn markdown_selection(&self) -> (String, usize, usize) {
        let written = write(&self.blocks);
        let (start, end) = (written.offset(self.selection.start()), written.offset(self.selection.end()));
        (written.value, start, end)
    }

    // Styles shown as source.

    fn touches(&self, block: usize, range: &Range<usize>) -> bool {
        let (start, end) = (self.selection.start(), self.selection.end());
        let (from, to) = (pos(block, range.start), pos(block, range.end));
        if self.selection.is_empty() { from <= start && start <= to } else { start < to && end > from }
    }

    /// The styles on each side of a caret between two of them, and those typed text would take.
    fn styled_edge(&self) -> Option<(Marks, Marks, Marks)> {
        let at = self.selection.head;
        let inline = &self.block(at.block).inline;
        let marks = |run: Option<&Run>| run.map_or(0, |run| run.marks & !SOURCE);
        let (before, after) = (marks(inline.before(at.at)), marks(inline.after(at.at)));
        let now = self.stored.unwrap_or_else(|| marks_at(inline, at.at)) & !SOURCE;
        (self.selection.is_empty() && before != after).then_some((before, after, now))
    }

    /// Moves to the other side of a style that is not shown as source, where the caret does not move.
    pub fn cross_edge(&mut self, forward: bool) -> bool {
        let Some((before, after, now)) = self.styled_edge() else { return false };
        let target = if forward { after } else { before };
        if now != before && now != after || now == target {
            return false;
        }
        self.stored = Some(target);
        true
    }

    /// Parses source the selection has left, and shows styled text it touches as source. After typing,
    /// the caret stays inside the delimiters it was typing in.
    fn show_source(&mut self, typed: bool) {
        if self.composing.is_some() {
            return;
        }
        for index in 0..self.blocks.len() {
            if self.blocks[index].inline.runs.iter().any(|run| run.marks & SOURCE != 0) {
                self.parse_source(index, false);
            }
        }
        let inside = self.styled_edge().is_some_and(|(before, _, now)| now == before);
        for index in self.selection.start().block..=self.selection.end().block {
            if self.blocks[index].is_code() || self.blocks[index].inline.runs.iter().all(|run| run.marks & !SOURCE == 0) {
                continue;
            }
            for found in styled(&self.blocks[index].inline).into_iter().rev() {
                if !self.touches(index, &found.range) {
                    continue;
                }
                let Some(shown) = revealed(&self.blocks[index].inline, &found) else { continue };
                let inline = &mut self.edit(index).inline;
                without_edge_spaces(inline, &found.range);
                inline.replace(found.range.clone(), &shown);
                let caret = self.selection.is_empty();
                let stays = |closing: bool| typed && caret && if closing { inside } else { !inside };
                let map = |at: Pos| {
                    let added = found.markers.iter().filter(|(to, closing, _)| *to < at.at || *to == at.at && *closing != stays(*closing)).map(|(_, _, text)| text.len()).sum::<usize>();
                    if at.block == index { pos(index, at.at + added) } else { at }
                };
                self.selection = Selection { anchor: map(self.selection.anchor), head: map(self.selection.head) };
                self.stored = None;
            }
        }
    }

    /// Parses the source shown in a line: all of it, or what the selection does not touch.
    fn parse_source(&mut self, index: usize, all: bool) {
        let inline = &self.blocks[index].inline;
        let mut regions: Vec<Range<usize>> = vec![];
        for region in sources(inline) {
            let region = with_delimiters(inline, region);
            match regions.last_mut() {
                Some(last) if region.start <= last.end => last.end = last.end.max(region.end),
                _ => regions.push(region),
            }
        }
        for region in regions.into_iter().rev() {
            if !all && self.touches(index, &region) {
                self.edit(index).inline.mark(region, |marks| marks | SOURCE);
                continue;
            }
            let (parsed, dropped) = collapse(&self.blocks[index].inline, region.clone());
            let caret = self.selection.head;
            let outside = all && self.selection.is_empty() && caret == pos(index, region.end);
            let marks = self.stored.unwrap_or_else(|| marks_at(&self.blocks[index].inline, caret.at)) & !SOURCE;
            self.edit(index).inline = parsed;
            let map = |at: Pos| {
                let gone: usize = dropped.iter().map(|gone| at.at.min(gone.end).saturating_sub(gone.start)).sum();
                if at.block == index { pos(index, at.at - gone) } else { at }
            };
            self.selection = Selection { anchor: map(self.selection.anchor), head: map(self.selection.head) };
            // Parsed text would take its style on; a caret after the closing delimiter is outside it.
            if outside {
                self.stored = Some(marks);
            }
        }
    }

    fn parse_all_source(&mut self) {
        for index in 0..self.blocks.len() {
            self.parse_source(index, true);
        }
    }

    // Lists that appear without a shortcut.

    /// A line that came to start with a list marker, by deleting or pasting, becomes an item.
    fn make_lists(&mut self, changed: Option<Pos>) {
        if self.composing.is_some() {
            return;
        }
        let head = self.selection.head;
        let mut lines: Vec<usize> = self.pending.take().into_iter().filter(|index| *index < self.blocks.len()).collect();
        // Pasting can bring several.
        lines.extend(changed.map_or(head.block, |from| from.block)..=head.block);
        lines.sort();
        lines.dedup();
        for index in lines {
            self.make_item(index, changed);
        }
    }

    fn make_item(&mut self, index: usize, changed: Option<Pos>) {
        let block = &self.blocks[index];
        if !block.is_paragraph() {
            return;
        }
        let Some((item, length)) = list_prefix(&block.inline.text).filter(|(item, _)| item.indent.is_empty()) else { return };
        if block.inline.slice(0..length).runs.iter().any(|run| run.marks != 0) {
            return;
        }
        let active = self.selection.head.block == index;
        let rest = &block.inline.text[length..];
        let unfinished = match &item.marker {
            Marker::Task { content_space, .. } => content_space.as_deref() == Some(""),
            Marker::List { marker, .. } => marker == "-" && (rest.is_empty() || matches!(rest, "[" | "[ " | "[x" | "[X" | "[ ]" | "[x]" | "[X]")),
        };
        if active && unfinished {
            self.pending = Some(index);
            return;
        }
        // Typing after a marker that was left as text keeps it as text.
        if changed.map_or(active, |from| from.block == index && from.at > length) || matches!(&item.marker, Marker::List { space, .. } if space.is_empty()) {
            return;
        }
        self.become_item(index, item, length);
    }

    fn become_item(&mut self, index: usize, item: Item, length: usize) {
        self.edit(index).inline.replace(0..length, &Inline::default());
        self.set_kind(index, Kind::Item(item));
        let map = |at: Pos| if at.block == index { pos(index, at.at.saturating_sub(length)) } else { at };
        self.selection = Selection { anchor: map(self.selection.anchor), head: map(self.selection.head) };
    }

    // Inserting and deleting.

    fn typing_marks(&self) -> Marks {
        let at = self.selection.start();
        let block = self.block(at.block);
        if block.is_code() {
            return 0;
        }
        if let Some(stored) = self.stored {
            return stored;
        }
        if self.selection.is_empty() {
            return marks_at(&block.inline, at.at);
        }
        let marks = block.inline.after(at.at).map_or(0, |run| run.marks);
        let end = self.selection.end();
        let next = self.block(end.block).inline.after(end.at);
        if next.is_some_and(|run| run.marks & SOURCE != 0) { marks } else { marks & !SOURCE }
    }

    /// Removes the selection, joining what is left of the last line onto the first.
    fn remove(&mut self, from: Pos, to: Pos) {
        if from.block == to.block {
            self.edit(from.block).inline.replace(from.at..to.at, &Inline::default());
            if self.blocks[from.block].is_rule() {
                self.set_kind(from.block, Kind::Paragraph);
            }
        } else {
            let mut tail = self.blocks[to.block].inline.slice(to.at..self.len(to.block));
            let first = self.edit(from.block);
            first.inline = first.inline.slice(0..from.at);
            if first.is_code() {
                tail = Inline::plain(tail.source());
            }
            if first.is_rule() {
                first.kind = Kind::Paragraph;
            }
            first.inline.append(&tail);
            self.blocks.drain(from.block + 1..=to.block);
        }
        self.selection = Selection::caret(from);
        self.split_lines(from.block);
        self.check_depths();
    }

    /// Only code holds line breaks: code joined onto text becomes lines of text.
    fn split_lines(&mut self, index: usize) {
        if self.blocks[index].is_code() || !self.blocks[index].inline.text.contains('\n') {
            return;
        }
        let block = self.blocks[index].clone();
        let mut at = 0;
        let lines = block.inline.text.split('\n').map(|line| {
            at += line.len() + 1;
            block.inline.slice(at - line.len() - 1..at - 1)
        });
        let kinds = std::iter::once(block.kind.clone()).chain(std::iter::repeat(Kind::Paragraph));
        let lines: Vec<_> = lines.zip(kinds).map(|(inline, kind)| Rc::new(Block { kind, inline })).collect();
        self.blocks.splice(index..index + 1, lines);
    }

    /// No item is more than one level below the line above it.
    fn check_depths(&mut self) {
        let mut limit = 0;
        for index in 0..self.blocks.len() {
            let depth = self.blocks[index].item().map(|item| item.depth);
            if depth.is_some_and(|depth| depth > limit)
                && let Kind::Item(item) = &mut self.edit(index).kind
            {
                item.depth = limit;
            }
            limit = depth.map_or(0, |depth| depth.min(limit) + 1);
        }
    }

    /// Deletes the selection as Backspace does.
    fn delete_selection(&mut self) {
        let (from, to) = (self.selection.start(), self.selection.end());
        self.record(Change::Delete, from, to);
        self.remove_selection();
        self.changed(from, None, true);
    }

    fn remove_selection(&mut self) {
        let (from, to) = (self.selection.start(), self.selection.end());
        let everything = from == pos(0, 0) && to == self.end();
        let level = |index: usize| self.depth(index).unwrap_or(0);
        if from.at == 0 && to.at == 0 && from.block < to.block && level(to.block) > level(from.block) {
            // What is nested keeps its place under an emptied item.
            self.blocks.drain(from.block + 1..to.block);
            self.edit(from.block).inline = Inline::default();
            self.selection = Selection::caret(from);
            return self.check_depths();
        }
        let whole = from.at == 0 && from.block < to.block && to.at < self.len(to.block) && !self.blocks[to.block].is_code();
        let kind = self.blocks[to.block].kind.clone();
        // From the start of a line, what is left of the last line is that line, not a part of the first.
        let keeps_last = whole && (kind == Kind::Paragraph || self.blocks[from.block].item().is_some() == self.blocks[to.block].item().is_some());
        self.remove(from, to);
        if everything {
            self.set_kind(0, Kind::Paragraph);
        } else if keeps_last {
            self.set_kind(from.block, kind);
            self.check_depths();
        }
    }

    pub fn delete_range(&mut self, from: Pos, to: Pos) {
        if from != to {
            self.selection = Selection { anchor: from, head: to };
            self.delete_selection();
        }
    }

    /// Puts text in place of the selection, without shortcuts.
    fn put(&mut self, inline: &Inline) {
        let (from, to) = (self.selection.start(), self.selection.end());
        if from != to || self.blocks[from.block].is_rule() {
            let all = self.all;
            self.remove(from, to);
            if all {
                self.set_kind(0, Kind::Paragraph);
            }
        }
        let block = self.edit(from.block);
        if block.is_code() {
            block.inline.replace(from.at..from.at, &Inline::plain(inline.source()));
        } else {
            block.inline.replace(from.at..from.at, inline);
        }
        self.selection = Selection::caret(pos(from.block, from.at + inline.len()));
        self.split_lines(from.block);
    }

    /// Text from the keyboard.
    pub fn type_text(&mut self, text: &str) {
        if self.composing.is_some() {
            return self.commit(text);
        }
        let mut chars = text.chars();
        if let (Some(c), None) = (chars.next(), chars.next())
            && (self.surround(c) || self.pair_backtick(c) || self.shortcut(text))
        {
            return;
        }
        let (from, to) = (self.selection.start(), self.selection.end());
        let marks = self.typing_marks();
        let all = self.all;
        self.record(if from == to { Change::Insert } else { Change::Other }, from, to);
        self.all = all;
        // Only a backtick that is not closing an earlier one opens a pair.
        let inline = &self.blocks[from.block].inline;
        let pairs = text == "`" && from == to && !self.blocks[from.block].is_code() && inline.text[..from.at].ends_with('`') && !inline.text[..from.at - 1].ends_with('`') && Self::open_backtick(inline, from.at);
        self.put(&Inline::styled(text, marks));
        if pairs {
            self.pair = Some((from.block, from.at - 1, self.len(from.block) - from.at - 1));
        }
        self.changed(from, None, true);
    }

    /// Text an input method is composing, in place of what it composed before.
    pub fn compose(&mut self, text: &str) {
        let marks = match self.composing {
            Some((at, len)) => {
                let marks = self.blocks[at.block].inline.after(at.at).filter(|_| len > 0).map(|run| run.marks);
                self.selection = Selection { anchor: at, head: pos(at.block, at.at + len) };
                marks
            }
            None => None,
        };
        let marks = marks.unwrap_or_else(|| self.typing_marks());
        let (from, to) = (self.selection.start(), self.selection.end());
        if self.composing.is_none() {
            // A composition over a selection starts its own step; one at the caret continues the typing before it.
            if from != to {
                self.history.time = None;
            }
            let all = self.all;
            self.record(Change::Insert, from, to);
            self.all = all;
        }
        self.composing = Some((from, text.len()));
        self.put(&Inline::styled(text, marks));
        self.stored = Some(marks);
        self.history.time = Some(self.now);
        self.revision += 1;
    }

    pub fn commit(&mut self, text: &str) {
        self.compose(text);
        self.finish_composing();
    }

    pub fn finish_composing(&mut self) {
        let Some((from, _)) = self.composing.take() else { return };
        self.stored = None;
        if !self.shortcut("") {
            self.changed(from, None, true);
        }
    }

    /// Typing a bracket, quote or `*` over plain selected text wraps it.
    fn surround(&mut self, c: char) -> bool {
        let close = match c {
            '(' => ')',
            '[' => ']',
            '{' => '}',
            '“' => '”',
            '<' => '>',
            '«' => '»',
            '\'' | '"' | '`' | '*' | '_' => c,
            _ => return false,
        };
        let (from, to) = (self.selection.start(), self.selection.end());
        if from == to {
            return false;
        }
        for index in from.block..=to.block {
            let start = if index == from.block { from.at } else { 0 };
            let end = if index == to.block { to.at } else { self.len(index) };
            if self.blocks[index].inline.slice(start..end).runs.iter().any(|run| run.chip.is_some() || run.marks & !SOURCE != 0) {
                return false;
            }
        }
        let code = self.in_code();
        if !code && self.beside_mention() {
            return false;
        }
        self.record(Change::Other, from, to);
        let inline = &self.blocks[from.block].inline;
        let mark = match c {
            '`' => CODE,
            '*' | '_' => ITALIC,
            _ => 0,
        };
        let shown = inline.slice(from.at..if from.block == to.block { to.at } else { from.at }).runs.iter().any(|run| run.marks & SOURCE != 0);
        if mark != 0 && !code && !shown && from.block == to.block {
            let mut wrapped = inline.clone();
            wrapped.mark(from.at..to.at, |marks| marks | mark);
            // Nearby delimiters can change how the saved text parses.
            let mut opaque = Inline::default();
            for (range, run) in wrapped.spans() {
                opaque.push(&wrapped.text[range], Run { chip: None, ..run.clone() });
            }
            let written: String = delimited(&opaque).into_iter().map(|(range, open, close, _)| format!("{open}{}{close}", &opaque.text[range])).collect();
            let mut read = Inline::default();
            for (range, marks) in unit_runs(&units(&written)) {
                if let Some(marks) = marks {
                    read.push(&written[range.clone()], Run { len: range.len(), marks, chip: None });
                }
            }
            if read == opaque {
                self.edit(from.block).inline = wrapped;
                self.changed(from, None, true);
                return true;
            }
        }
        let marks = |draft: &Draft, at: Pos| if code { 0 } else { marks_at(&draft.blocks[at.block].inline, at.at) };
        let after = marks(self, to);
        self.edit(to.block).inline.replace(to.at..to.at, &Inline::styled(close, after));
        let before = marks(self, from);
        self.edit(from.block).inline.replace(from.at..from.at, &Inline::styled(c, before));
        let step = |at: Pos| if at.block == from.block { pos(at.block, at.at + c.len_utf8()) } else { at };
        self.selection = Selection { anchor: step(self.selection.anchor), head: step(self.selection.head) };
        self.changed(from, None, true);
        true
    }

    /// Whether the selection takes the space that ends a mention in the Markdown.
    fn beside_mention(&self) -> bool {
        let (value, start, end) = self.markdown_selection();
        mentions(&value).iter().any(|mention| {
            let space = |at: usize| value[at..].chars().next().is_some_and(is_space) && (start..end).contains(&at);
            mention.range.start > 0 && value.is_char_boundary(mention.range.start - 1) && space(mention.range.start - 1) || space(mention.range.end)
        })
    }

    /// Whether the plain backticks before the caret leave one open.
    fn open_backtick(inline: &Inline, at: usize) -> bool {
        let mut count = 0;
        for (range, run) in inline.spans().filter(|(range, _)| range.start < at) {
            if run.chip.is_some() {
                count = 0;
            } else if run.marks & CODE == 0 {
                let text = &inline.text[range.start..range.end.min(at)];
                count += text.split(|c| c != '`').filter(|ticks| ticks.len() == 1).count();
            }
        }
        count % 2 == 1
    }

    /// A backtick typed before text that ends in one makes that text code.
    fn pair_backtick(&mut self, c: char) -> bool {
        let at = self.selection.head;
        let block = &self.blocks[at.block];
        if c != '`' || !self.selection.is_empty() || block.is_code() {
            return false;
        }
        let inline = &block.inline;
        let shown = |run: Option<&Run>| run.is_some_and(|run| run.marks & SOURCE != 0);
        if shown(inline.before(at.at)) || shown(inline.after(at.at)) || inline.text[..at.at].ends_with('`') {
            return false;
        }
        let rest = &inline.text[at.at..];
        let Some(length) = rest.find('`').filter(|length| *length > 0 && !rest[length + 1..].starts_with('`')) else { return false };
        let end = at.at + length;
        if inline.slice(at.at..end + 1).runs.iter().any(|run| run.marks != 0 || run.chip.is_some()) {
            return false;
        }
        self.record(Change::Other, at, at);
        let inline = &mut self.edit(at.block).inline;
        inline.replace(end..end + 1, &Inline::default());
        inline.mark(at.at..end, |_| CODE);
        self.changed(at, Some(CODE), true);
        true
    }

    /// Converts Markdown that `text` completes. `text` is not in the document yet.
    fn shortcut(&mut self, text: &str) -> bool {
        let at = self.selection.head;
        if !self.selection.is_empty() || self.blocks[at.block].is_code() || self.blocks[at.block].is_rule() {
            return false;
        }
        let inline = &self.blocks[at.block].inline;
        if inline.before(at.at).or(inline.after(at.at)).is_some_and(|run| run.marks & CODE != 0) {
            return false;
        }
        // Text before a mention is a different line as far as shortcuts go.
        let from = inline.spans().filter(|(range, run)| run.chip.is_some() && range.end <= at.at).map(|(range, _)| range.end).last().unwrap_or(0);
        let line = format!("{}{text}", &inline.text[from..at.at]);
        if text == " " && rs3_core::composer::skill_ranges(&line, true).any(|range| range.end + 1 == line.len()) {
            let (_, start, _) = self.markdown_selection();
            self.replace_markdown(start..start, " ", start + 1);
            return true;
        }
        // Rules look only this far back.
        let far = line.char_indices().rev().nth(499).map_or(0, |(at, _)| at);
        let whole = from == 0 && far == 0;
        whole && self.block_shortcut(&line, text) || self.style_shortcut(&line[far..], from + far, text)
    }

    fn style_shortcut(&mut self, line: &str, from: usize, text: &str) -> bool {
        static BOLD_TEXT: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?:^|\s)(\*\*([^*]+)\*\*)$").unwrap());
        static ITALIC_TEXT: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?:^|\s)(\*([^*]+)\*)$").unwrap());
        static STRIKE_TEXT: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?:^|\s)(~~([^~]+)~~)$").unwrap());
        static CODE_TEXT: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?:^|[^`])(`([^`]+)`)$").unwrap());
        let at = self.selection.head;
        for (rule, mark) in [(&BOLD_TEXT, BOLD), (&ITALIC_TEXT, ITALIC), (&STRIKE_TEXT, STRIKE), (&CODE_TEXT, CODE)] {
            let Some(found) = rule.captures(line) else { continue };
            let (whole, content) = (found.get(1).unwrap().range(), found.get(2).unwrap().range());
            let inline = &self.blocks[at.block].inline;
            let (start, begin, end) = (from + whole.start, from + content.start, from + content.end);
            if inline.slice(start..at.at).runs.iter().any(|run| run.marks & SOURCE != 0) {
                continue;
            }
            let code = |range: Range<usize>| inline.slice(range).runs.iter().any(|run| run.marks & CODE != 0);
            let blocked = if mark == CODE {
                Self::open_backtick(inline, start)
            } else {
                let inside = &line[content.clone()];
                inside.starts_with(is_space) || inside.ends_with(is_space) || code(start..begin) || code(end..at.at)
            };
            if blocked {
                continue;
            }
            self.record(Change::Other, pos(at.block, start), at);
            let before = (self.blocks.clone(), self.selection);
            let inline = &mut self.edit(at.block).inline;
            inline.replace(end..at.at, &Inline::default());
            inline.replace(start..begin, &Inline::default());
            let end = end - (begin - start);
            inline.mark(start..end, |marks| marks | mark);
            let outside = inline.before(end).map_or(0, |run| run.marks & !mark);
            self.selection = Selection::caret(pos(at.block, end));
            self.changed(pos(at.block, start), Some(outside), true);
            if self.blocks[at.block].inline.runs.iter().all(|run| run.marks & SOURCE == 0) {
                self.converted = Some(Box::new(Self::literal(before, at, text)));
            }
            return true;
        }
        false
    }

    /// What Backspace right after a shortcut goes back to.
    fn literal((mut blocks, _): State, at: Pos, text: &str) -> State {
        let block = Rc::make_mut(&mut blocks[at.block]);
        let marks = marks_at(&block.inline, at.at);
        block.inline.replace(at.at..at.at, &Inline::styled(text, marks));
        (blocks, Selection::caret(pos(at.block, at.at + text.len())))
    }

    fn block_shortcut(&mut self, line: &str, text: &str) -> bool {
        static BULLET: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^([*+])(\s)$").unwrap());
        static DASH: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^(-)([ \t]+)([^\s\[])$").unwrap());
        static NUMBER: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^([0-9]{1,9}[.)])(\s)$").unwrap());
        static TASK: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^- \[([ xX])\] $").unwrap());
        static BOX: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^\[([ xX])\] $").unwrap());
        static QUOTE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^>\s$").unwrap());
        static RULE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^(?:---\s?|\*\*\*\s|___\s)$").unwrap());
        static HEADING: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^(#{1,6})(\s)$").unwrap());
        let at = self.selection.head;
        let index = at.block;
        let task = |checked: &str, indent: String, space: String| {
            Kind::Item(Item { depth: 0, indent, marker: Marker::Task { checked: checked != " ", marker_space: space, content_space: None } })
        };
        let mut carried = String::new();
        let kind = match &self.blocks[index].kind {
            Kind::Paragraph => {
                if let Some(found) = [&BULLET, &DASH, &NUMBER].into_iter().find_map(|rule| rule.captures(line)) {
                    carried = found.get(3).map(|found| found.as_str().to_owned()).unwrap_or_default();
                    Kind::Item(Item { depth: 0, indent: String::new(), marker: Marker::List { marker: found[1].to_owned(), space: found[2].to_owned() } })
                } else if let Some(found) = TASK.captures(line) {
                    task(&found[1], String::new(), " ".into())
                } else if QUOTE.is_match(line) {
                    Kind::Quote { prefix: line.to_owned() }
                } else if RULE.is_match(line) {
                    Kind::Rule { source: line.to_owned() }
                } else if let Some(found) = HEADING.captures(line) {
                    Kind::Heading { level: found[1].len(), space: found[2].to_owned() }
                } else {
                    return false;
                }
            }
            Kind::Item(Item { depth, indent, marker: Marker::List { marker, space } }) if matches!(marker.as_str(), "-" | "*" | "+") => {
                let Some(found) = BOX.captures(line) else { return false };
                let Kind::Item(mut item) = task(&found[1], indent.clone(), if space.is_empty() { " ".into() } else { space.clone() }) else { return false };
                item.depth = *depth;
                Kind::Item(item)
            }
            _ => return false,
        };
        self.record(Change::Other, pos(index, 0), at);
        let before = (self.blocks.clone(), self.selection);
        let marks = marks_at(&self.blocks[index].inline, at.at);
        let length = carried.len();
        self.edit(index).inline.replace(0..at.at, &Inline::styled(carried, marks));
        self.selection = Selection::caret(pos(index, length));
        if matches!(kind, Kind::Rule { .. }) {
            let rest = std::mem::take(&mut self.edit(index).inline);
            self.set_kind(index, kind);
            // The caret goes on the line after the rule.
            if !rest.is_empty() || index + 1 == self.blocks.len() || self.blocks[index + 1].is_rule() {
                self.blocks.insert(index + 1, Rc::new(Block::paragraph(rest)));
            }
            self.selection = Selection::caret(pos(index + 1, 0));
        } else {
            self.set_kind(index, kind);
        }
        self.changed(pos(index, 0), None, true);
        self.converted = Some(Box::new(Self::literal(before, at, text)));
        true
    }

    // Enter.

    pub fn enter(&mut self, shift: bool) -> Entered {
        if self.in_code() {
            self.code_enter();
            return Entered::Edited;
        }
        if self.open_code() {
            return Entered::Edited;
        }
        if !shift {
            return Entered::Send;
        }
        if !self.selection.is_empty() {
            let (from, to) = (self.selection.start(), self.selection.end());
            self.record(Change::Other, from, to);
            self.parse_all_source();
            let marks = self.typing_marks();
            self.remove_selection();
            self.stored = Some(marks);
            self.split(true);
            return Entered::Edited;
        }
        let block = self.block(self.selection.head.block);
        if block.item().is_none() && self.edit_list(|value, start, _| lists::enter(value, start)) {
            return Entered::Edited;
        }
        self.split(false);
        Entered::Edited
    }

    fn split(&mut self, recorded: bool) {
        let at = self.selection.head;
        let index = at.block;
        let block = self.blocks[index].clone();
        // A line that Enter has just emptied is not one the user left empty.
        let empty = block.inline.is_empty() && !recorded;
        if !recorded {
            // A new line is typed text; leaving a list or quote is a step of its own.
            let leaves = empty && !block.is_paragraph() || block.item().is_some();
            self.record(if leaves { Change::Other } else { Change::Insert }, at, at);
        }
        self.parse_source(index, true);
        let at = self.selection.head;
        let marks = self.stored.unwrap_or_else(|| if at.at == 0 { 0 } else { marks_at(&self.blocks[index].inline, at.at) });
        if let Some(item) = block.item().cloned() {
            self.split_item(index, at, &item, empty, recorded);
            self.changed(self.selection.head, None, true);
            return;
        }
        if empty && matches!(block.kind, Kind::Quote { .. }) {
            self.set_kind(index, Kind::Paragraph);
        } else if block.is_rule() {
            self.blocks.insert(index + 1, Rc::new(Block::paragraph(Inline::default())));
            self.selection = Selection::caret(pos(index + 1, 0));
        } else {
            let inline = &self.blocks[index].inline;
            let (head, tail) = (inline.slice(0..at.at), inline.slice(at.at..inline.len()));
            let heading = matches!(block.kind, Kind::Heading { .. });
            let kind = if heading && tail.is_empty() || block.is_code() { Kind::Paragraph } else { block.kind.clone() };
            if heading && head.is_empty() && !tail.is_empty() {
                self.set_kind(index, Kind::Paragraph);
            }
            self.edit(index).inline = head;
            self.blocks.insert(index + 1, Rc::new(Block { kind, inline: tail }));
            self.selection = Selection::caret(pos(index + 1, 0));
        }
        self.changed(at, Some(marks), true);
    }

    fn depth(&self, index: usize) -> Option<usize> {
        self.blocks.get(index)?.item().map(|item| item.depth)
    }

    /// The end of the lines nested under an item.
    fn nested_end(&self, index: usize) -> usize {
        let depth = self.depth(index).unwrap_or(0);
        (index + 1..self.blocks.len()).find(|at| self.depth(*at).is_none_or(|other| other <= depth)).unwrap_or(self.blocks.len())
    }

    /// The items of the same list below this one.
    fn following(&self, index: usize) -> Vec<usize> {
        let Some(item) = self.blocks[index].item() else { return vec![] };
        (self.nested_end(index)..self.blocks.len())
            .take_while(|at| self.depth(*at).is_some_and(|depth| depth >= item.depth))
            .filter(|at| self.depth(*at) == Some(item.depth))
            .take_while(|at| self.blocks[*at].item().is_some_and(|other| other.same_list(item)))
            .collect()
    }

    fn parent(&self, index: usize) -> Option<usize> {
        let depth = self.depth(index)?;
        (0..index).rev().take_while(|at| self.depth(*at).is_some()).find(|at| self.depth(*at).is_some_and(|other| other < depth))
    }

    fn split_item(&mut self, index: usize, at: Pos, item: &Item, empty: bool, keep: bool) {
        static BOX: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^\[[ xX]\](?:[ \t]+|$)").unwrap());
        let inline = &self.blocks[index].inline;
        // `* [ ]` and `1. [ ]` keep their checkbox as text.
        let checkbox = if item.is_task() { 0 } else { BOX.find(&inline.text).map_or(0, |found| found.len()) };
        let task = checkbox > 0 && at.at >= checkbox;
        let empty_task = task && checkbox == inline.len();
        let empty_task = empty_task && !keep;
        let children = self.nested_end(index) > index + 1;
        if (empty || empty_task) && !(empty && children) {
            if self.lift(index, true) && empty_task {
                self.edit(index).inline = Inline::default();
                self.selection = Selection::caret(pos(index, 0));
            }
            return;
        }
        let (head, tail) = (inline.slice(0..at.at), inline.slice(at.at..inline.len()));
        let mut next = item.clone();
        match &mut next.marker {
            Marker::Task { checked, .. } => *checked = false,
            Marker::List { space, .. } => *space = " ".into(),
        }
        self.edit(index).inline = head;
        self.blocks.insert(index + 1, Rc::new(Block { kind: Kind::Item(next), inline: tail }));
        self.selection = Selection::caret(pos(index + 1, 0));
        self.align(index + 1, index);
        if task && !empty_task {
            self.edit(index + 1).inline.replace(0..0, &Inline::plain("[ ] "));
            self.selection = Selection::caret(pos(index + 1, 4));
        }
    }

    /// Gives an item that has just joined a list the indent and marker its place in it asks for.
    fn align(&mut self, index: usize, sibling: usize) {
        let (Some(item), Some(like)) = (self.blocks[index].item().cloned(), self.blocks[sibling].item().cloned()) else { return };
        let marker = match (&item.marker, &like.marker) {
            (Marker::Task { checked, content_space, .. }, Marker::Task { marker_space, .. }) => Marker::Task { checked: *checked, marker_space: marker_space.clone(), content_space: content_space.clone() },
            (Marker::List { space, .. }, Marker::List { marker, .. }) => Marker::List { marker: like.number().map_or_else(|| marker.clone(), next_number), space: space.clone() },
            (own, _) => own.clone(),
        };
        let aligned = Item { depth: item.depth, indent: like.indent.clone(), marker };
        let end = self.nested_end(index);
        let nested = (index + 1..end).filter(|at| self.depth(*at) == Some(item.depth + 1)).filter_map(|at| self.blocks[at].item()).map(|child| indent_width(&child.indent, 0)).min();
        self.set_kind(index, Kind::Item(aligned.clone()));
        if let Some(shift) = nested.and_then(|nested| aligned.content_column().checked_sub(nested)).filter(|shift| *shift > 0) {
            self.shift_nested(index, &aligned.indent, shift as isize);
        }
        if let Some(number) = aligned.number() {
            self.renumber(self.following(index), number);
        }
    }

    fn renumber(&mut self, items: Vec<usize>, after: &str) {
        let mut number = after.to_owned();
        for index in items {
            number = next_number(&number);
            let Some(item) = self.blocks[index].item().cloned() else { continue };
            let Marker::List { marker, space } = &item.marker else { continue };
            if *marker == number {
                continue;
            }
            let next = Item { marker: Marker::List { marker: number.clone(), space: space.clone() }, ..item.clone() };
            let shift = next.content_column() as isize - item.content_column() as isize;
            self.set_kind(index, Kind::Item(next));
            // A narrower marker leaves nested items in place: they still nest.
            if shift > 0 {
                self.shift_nested(index, &item.indent, shift);
            }
        }
    }

    /// Moves the items nested under one by `shift` columns, keeping `prefix` as it is written.
    fn shift_nested(&mut self, index: usize, prefix: &str, shift: isize) {
        let depth = self.depth(index).unwrap_or(0) + 1;
        for child in (index + 1..self.nested_end(index)).filter(|at| self.depth(*at) == Some(depth)).collect::<Vec<_>>() {
            let Some(item) = self.blocks[child].item().cloned() else { continue };
            let padding = indent_width(&item.indent, 0) as isize + shift - indent_width(prefix, 0) as isize;
            let next = Item { indent: format!("{prefix}{}", " ".repeat(padding.max(0) as usize)), ..item.clone() };
            let moved = next.content_column() as isize - item.content_column() as isize;
            self.set_kind(child, Kind::Item(next));
            self.shift_nested(child, prefix, moved);
        }
    }

    /// Moves an item out one level, or out of the list. The items below it in its list become its own,
    /// numbered from 1 when `restart` says so.
    fn lift(&mut self, index: usize, restart: bool) -> bool {
        let Some(item) = self.blocks[index].item().cloned() else { return false };
        let end = self.nested_end(index);
        let Some(parent) = self.parent(index) else {
            for at in index + 1..end {
                if let Kind::Item(child) = &mut self.edit(at).kind {
                    child.depth -= 1;
                }
            }
            self.set_kind(index, Kind::Paragraph);
            return true;
        };
        let over = self.blocks[parent].item().cloned();
        if over.as_ref().is_some_and(|over| over.is_task() != item.is_task()) {
            // Backspace then joins the line above instead.
            if !restart {
                return false;
            }
            let kind = over.map(|over| Item { marker: if over.is_task() { Marker::Task { checked: false, marker_space: " ".into(), content_space: None } } else { over.marker }, ..item.clone() });
            self.set_kind(index, kind.map_or(Kind::Paragraph, Kind::Item));
        }
        let adopted = self.following(index);
        let own_numbers = (index + 1..end).rev().find(|at| self.depth(*at) == Some(item.depth + 1)).is_some_and(|at| self.blocks[at].item().is_some_and(|child| child.number().is_some()));
        for at in index..end {
            if let Kind::Item(child) = &mut self.edit(at).kind {
                child.depth -= 1;
            }
        }
        self.align(index, parent);
        if let (Some(number), false) = (item.number(), own_numbers || !restart) {
            let delimiter = &number[number.len() - 1..];
            self.renumber(adopted, &format!("0{delimiter}"));
        }
        true
    }

    // Code.

    /// Enter after an opening fence starts a code block.
    fn open_code(&mut self) -> bool {
        let at = self.selection.head;
        let block = &self.blocks[at.block];
        if !self.selection.is_empty() || !block.is_paragraph() || at.at != block.inline.len() {
            return false;
        }
        let line: String = delimited(&block.inline).into_iter().map(|(range, open, close, run)| format!("{open}{}{close}", run.chip.as_ref().map_or(&block.inline.text[range], |chip| &chip.source))).collect();
        let Some((fence, language)) = opening_fence(&line) else { return false };
        self.record(Change::Other, pos(at.block, 0), at);
        let close = format!("\n{fence}");
        self.blocks[at.block] = Rc::new(Block { kind: Kind::Code { language, fence, close }, inline: Inline::default() });
        self.selection = Selection::caret(pos(at.block, 0));
        self.changed(self.selection.head, None, true);
        true
    }

    fn code_enter(&mut self) {
        let (from, to) = (self.selection.start(), self.selection.end());
        let index = from.block;
        let block = self.blocks[index].clone();
        let Kind::Code { language, fence, close } = &block.kind else { return };
        let text = &block.inline.text;
        if from == to {
            let start = text[..from.at].rfind('\n').map_or(0, |at| at + 1);
            let end = text[from.at..].find('\n').map_or(text.len(), |at| from.at + at);
            if from.at == end && closes(&text[start..end], fence) {
                self.record(Change::Other, from, to);
                let kind = Kind::Code { language: language.clone(), fence: fence.clone(), close: format!("\n{}", &text[start..end]) };
                let closed = Block { kind, inline: Inline::plain(&text[..start.saturating_sub(1)]) };
                let rest = text.get(end + 1..).into_iter().flat_map(|rest| rest.split('\n'));
                let after = std::iter::once("").chain(rest).map(|line| Rc::new(Block::paragraph(Inline::plain(line))));
                let lines: Vec<_> = std::iter::once(Rc::new(closed)).chain(after).collect();
                self.blocks.splice(index..index + 1, lines);
                self.selection = Selection::caret(pos(index + 1, 0));
                return self.changed(self.selection.head, None, true);
            }
            static BLANK: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(\r?\n[ \t]*\r?\n[ \t]*)\r?$").unwrap());
            if let Some(blank) = BLANK.captures(text).filter(|_| from.at == text.len()) {
                self.record(Change::Other, from, to);
                let blank = blank.get(1).unwrap().range();
                let close = if close.is_empty() { format!("\n{fence}") } else { close.clone() };
                self.set_kind(index, Kind::Code { language: language.clone(), fence: fence.clone(), close });
                self.edit(index).inline.replace(blank, &Inline::default());
                self.blocks.insert(index + 1, Rc::new(Block::paragraph(Inline::default())));
                self.selection = Selection::caret(pos(index + 1, 0));
                return self.changed(self.selection.head, None, true);
            }
        }
        let line = &text[text[..from.at].rfind('\n').map_or(0, |at| at + 1)..from.at];
        let indent = &line[..line.len() - line.trim_start_matches([' ', '\t']).len()];
        self.record(if from == to { Change::Insert } else { Change::Other }, from, to);
        self.put(&Inline::plain(format!("\n{indent}")));
        self.changed(from, None, true);
    }

    /// Tab indents the code lines or list items the selection touches. False leaves the key to move on.
    pub fn tab(&mut self, back: bool) -> bool {
        if self.in_code() {
            self.indent_code(back);
            return true;
        }
        self.edit_list(if back { lists::outdent } else { lists::indent })
    }

    fn indent_code(&mut self, back: bool) {
        let (from, to) = (self.selection.start(), self.selection.end());
        if from == to && !back {
            return self.type_text("  ");
        }
        let text = self.blocks[from.block].inline.text.clone();
        let start = text[..from.at].rfind('\n').map_or(0, |at| at + 1);
        let search = from.at.max(to.at.saturating_sub(1));
        let end = text[search..].find('\n').map_or(text.len(), |at| search + at);
        let mut edits = vec![];
        let mut at = start;
        for line in text[start..end].split('\n') {
            let gone = if line.starts_with("  ") { 2 } else { usize::from(line.starts_with(['\t', ' '])) };
            if back && gone > 0 {
                edits.push((at, gone));
            } else if !back && !matches!(line, "" | "\r") {
                edits.push((at, 0));
            }
            at += line.len() + 1;
        }
        if edits.is_empty() {
            return;
        }
        self.record(Change::Other, from, to);
        let moved = |at: Pos| {
            let mut out = at.at;
            for (line, gone) in &edits {
                if back {
                    out -= at.at.saturating_sub(*line).min(*gone);
                } else if *line <= at.at {
                    out += 2;
                }
            }
            pos(at.block, out)
        };
        let selection = Selection { anchor: moved(self.selection.anchor), head: moved(self.selection.head) };
        for (at, gone) in edits.iter().rev() {
            self.edit(from.block).inline.replace(*at..at + gone, &Inline::plain(if back { "" } else { "  " }));
        }
        self.selection = selection;
        self.changed(from, None, true);
    }

    /// Edits the message as Markdown and reads it again, which is how the web nests list items.
    fn edit_list(&mut self, edit: impl Fn(&str, usize, usize) -> Option<lists::Edit>) -> bool {
        let (value, start, end) = self.markdown_selection();
        let Some(edit) = edit(&value, start, end) else { return false };
        self.replace_markdown(edit.range, &edit.text, edit.caret);
        true
    }

    /// Replaces part of the Markdown and puts the caret at an offset in the result.
    pub fn replace_markdown(&mut self, range: Range<usize>, text: &str, caret: usize) {
        let mut value = self.value();
        self.record(Change::Other, pos(0, 0), self.end());
        value.replace_range(range, text);
        self.blocks = open(&value);
        self.pending = None;
        self.selection = Selection::default();
        self.select_markdown(&value, caret, caret);
    }

    pub fn set_language(&mut self, index: usize, next: &str) {
        let Some(Kind::Code { language, fence, close }) = self.blocks.get(index).map(|block| block.kind.clone()) else { return };
        self.record(Change::Other, pos(index, 0), pos(index, 0));
        // The rest of the info line stays.
        let rest = language.trim_start().find(char::is_whitespace).map_or("", |at| &language.trim_start()[at..]);
        self.set_kind(index, Kind::Code { language: format!("{next}{rest}"), fence, close });
        self.selection = Selection::caret(pos(index, self.len(index)));
        self.changed(self.selection.head, None, true);
    }

    pub fn toggle_task(&mut self, index: usize) {
        self.record(Change::Other, pos(index, 0), pos(index, 0));
        if let Kind::Item(Item { marker: Marker::Task { checked, .. }, .. }) = &mut self.edit(index).kind {
            *checked = !*checked;
        }
    }

    // Deleting.

    /// `word` is Ctrl+Backspace, or Option on macOS; `to` is where such a key deletes to.
    pub fn backspace(&mut self, to: Option<Pos>) {
        if !self.selection.is_empty() {
            return self.delete_selection();
        }
        let at = self.selection.head;
        let index = at.block;
        if to.is_none() && let Some(state) = self.converted.take() {
            self.record(Change::Other, pos(index, 0), at);
            (self.blocks, self.selection) = *state;
            self.stored = None;
            self.history.touched = Some((self.selection.head, self.selection.head));
            return;
        }
        if at.at > 0 {
            let start = to.unwrap_or_else(|| pos(index, previous_grapheme(&self.blocks[index].inline.text, at.at)));
            return self.erase(start, at);
        }
        let block = self.blocks[index].clone();
        let before = index.checked_sub(1).map(|before| self.blocks[before].clone());
        match &block.kind {
            Kind::Rule { .. } => {
                self.record(Change::Delete, at, at);
                self.blocks.remove(index);
                if index == self.blocks.len() {
                    self.blocks.push(Rc::new(Block::paragraph(Inline::default())));
                }
            }
            Kind::Code { .. } => {
                self.record(Change::Other, at, at);
                let lines: Vec<_> = block.inline.text.split('\n').map(|line| Rc::new(Block::paragraph(Inline::plain(line)))).collect();
                self.blocks.splice(index..index + 1, lines);
                self.revision += 1;
            }
            Kind::Item(_) if to.is_none() => {
                self.record(Change::Other, at, at);
                if !self.lift(index, false) {
                    self.join(index);
                }
            }
            Kind::Quote { .. } => {
                self.record(Change::Other, at, at);
                self.set_kind(index, Kind::Paragraph);
            }
            Kind::Heading { .. } if before.is_none() && block.inline.is_empty() => {
                self.record(Change::Other, at, at);
                self.set_kind(index, Kind::Paragraph);
            }
            _ => match before {
                None => return,
                Some(before) if before.is_rule() => {
                    // The first press selects the rule, the next deletes it.
                    if block.inline.is_empty() && index + 1 < self.blocks.len() {
                        self.record(Change::Delete, at, at);
                        self.blocks.remove(index);
                    }
                    self.selection = Selection::caret(pos(index - 1, 0));
                    return;
                }
                Some(before) => {
                    self.record(Change::Delete, pos(index - 1, before.inline.len()), at);
                    if before.inline.is_empty() && !before.is_code() && before.item().is_none() && !matches!(before.kind, Kind::Quote { .. }) {
                        self.blocks.remove(index - 1);
                        self.selection = Selection::caret(pos(index - 1, 0));
                    } else {
                        self.join(index);
                    }
                }
            },
        }
        self.changed(self.selection.head, None, true);
    }

    /// Joins a line onto the one above it.
    fn join(&mut self, index: usize) {
        if index > 0 {
            self.remove(pos(index - 1, self.len(index - 1)), pos(index, 0));
        }
    }

    fn erase(&mut self, from: Pos, to: Pos) {
        self.record(Change::Delete, from, to);
        self.selection = Selection { anchor: from, head: to };
        // Text typed next looks like what was deleted, not like what is before it.
        self.stored = None;
        let marks = self.typing_marks();
        self.remove(from, to);
        self.changed(from, Some(marks), true);
    }

    pub fn delete(&mut self, to: Option<Pos>) {
        if !self.selection.is_empty() {
            return self.delete_selection();
        }
        let at = self.selection.head;
        let index = at.block;
        let block = self.blocks[index].clone();
        if block.is_rule() {
            return self.backspace(None);
        }
        if at.at < block.inline.len() {
            let end = to.unwrap_or_else(|| pos(index, next_grapheme(&block.inline.text, at.at)));
            return self.erase(at, end);
        }
        let Some(next) = self.blocks.get(index + 1).cloned() else { return };
        // Code would lose its fence by joining the line above it.
        if next.is_code() {
            return;
        }
        self.record(Change::Delete, at, pos(index + 1, 0));
        if next.is_rule() {
            self.blocks.remove(index + 1);
        } else if let (Kind::Quote { .. }, Kind::Paragraph) = (&block.kind, &next.kind) {
            self.set_kind(index + 1, block.kind.clone());
        } else if block.is_paragraph() && block.inline.is_empty() && matches!(next.kind, Kind::Quote { .. }) {
            self.blocks.remove(index);
        } else if let (Kind::Paragraph | Kind::Heading { .. }, Kind::Quote { .. }) = (&block.kind, &next.kind) {
            self.set_kind(index + 1, Kind::Paragraph);
        } else if block.inline.is_empty() && block.is_paragraph() && next.item().is_none() {
            self.blocks.remove(index);
        } else {
            self.join(index + 1);
        }
        self.changed(at, None, true);
    }

    // Styles.

    pub fn toggle(&mut self, mark: Marks) {
        let (from, to) = (self.selection.start(), self.selection.end());
        if self.blocks[from.block].is_code() && from.block == to.block {
            return;
        }
        if self.selection.is_empty() {
            let inline = &self.blocks[from.block].inline;
            // Turning a style off just inside its own delimiters would type into them.
            let inside = sources(inline).into_iter().any(|region| {
                let units = units(&inline.text[region.clone()]);
                let near = |at: Option<usize>| at.and_then(|at| units.get(at).copied());
                let offset = from.at.checked_sub(region.start);
                let (before, after) = (near(offset.and_then(|offset| offset.checked_sub(1))), near(offset));
                before == Some(None) && after.flatten().is_some_and(|marks| marks & mark != 0) || after == Some(None) && before.flatten().is_some_and(|marks| marks & mark != 0)
            });
            if inside {
                self.record(Change::Other, from, to);
                let marks = {
                    self.parse_all_source();
                    let head = self.selection.head;
                    self.stored.unwrap_or_else(|| marks_at(&self.blocks[head.block].inline, head.at))
                };
                self.changed(from, Some(marks ^ mark), true);
            } else {
                self.stored = Some(self.stored.unwrap_or_else(|| marks_at(inline, from.at)) ^ mark);
            }
            return;
        }
        self.record(Change::Other, from, to);
        if (from.block..=to.block).any(|index| sources(&self.blocks[index].inline).iter().any(|region| self.touches(index, region))) {
            self.parse_all_source();
        }
        let (from, to) = (self.selection.start(), self.selection.end());
        let parts: Vec<(usize, Range<usize>)> = (from.block..=to.block)
            .filter(|index| !self.blocks[*index].is_code())
            .map(|index| (index, if index == from.block { from.at } else { 0 }..if index == to.block { to.at } else { self.len(index) }))
            .collect();
        let active = parts.iter().all(|(index, range)| self.blocks[*index].inline.slice(range.clone()).runs.iter().all(|run| run.marks & mark != 0 || run.chip.is_some() && run.marks == 0))
            && parts.iter().any(|(_, range)| !range.is_empty());
        for (index, range) in parts {
            self.edit(index).inline.mark(range, |marks| if active { marks & !mark } else { marks | mark });
        }
        self.changed(from, None, true);
    }

    // The clipboard.

    /// The selection as Markdown. Part of one line is copied without its marker.
    pub fn copied(&self) -> String {
        let (from, to) = (self.selection.start(), self.selection.end());
        if self.blocks[from.block].is_rule() && from == to {
            return write(&vec![self.blocks[from.block].clone()]).value;
        }
        if from == to {
            return String::new();
        }
        if self.all {
            return self.value();
        }
        let part = |index: usize| {
            let start = if index == from.block { from.at } else { 0 };
            let end = if index == to.block { to.at } else { self.len(index) };
            self.blocks[index].inline.slice(start..end)
        };
        if from.block == to.block {
            let inline = part(from.block);
            return if self.blocks[from.block].is_code() { inline.text } else { write(&vec![Rc::new(Block::paragraph(inline))]).value };
        }
        write(&(from.block..=to.block).map(|index| Rc::new(Block { kind: self.blocks[index].kind.clone(), inline: part(index) })).collect()).value
    }

    pub fn cut(&mut self) {
        if !self.selection.is_empty() || self.blocks[self.selection.head.block].is_rule() {
            self.history.last = Some(Change::Other);
            if self.selection.is_empty() { self.backspace(None) } else { self.delete_selection() }
            self.history.last = Some(Change::Other);
        }
    }

    pub fn paste(&mut self, text: &str) {
        let text = text.strip_prefix('\u{feff}').unwrap_or(text).replace("\r\n", "\n").replace('\r', "\n");
        if text.is_empty() {
            return;
        }
        self.finish_composing();
        let (from, to) = (self.selection.start(), self.selection.end());
        let marks = self.typing_marks();
        let shown = self.blocks[from.block].inline.after(from.at).or(self.blocks[from.block].inline.before(from.at)).is_some_and(|run| run.marks & SOURCE != 0) && marks & SOURCE != 0;
        let mut text = text;
        let found = mentions(&format!("{text}\n"));
        self.record(Change::Other, from, to);
        if self.blocks[from.block].is_code() || shown && !text.contains('\n') && found.is_empty() {
            self.put(&Inline::styled(text, marks));
            return self.changed(from, None, false);
        }
        if found.last().is_some_and(|last| last.range.end == text.len()) {
            text.push(' ');
        }
        if found.first().is_some_and(|first| first.range.start == 0) {
            let (value, start, _) = self.markdown_selection();
            if value[..start].chars().next_back().is_some_and(|c| !is_space(c)) {
                text.insert(0, ' ');
            }
        }
        self.parse_all_source();
        let from = self.selection.start();
        let into = self.blocks[from.block].kind.clone();
        let nested = matches!(into, Kind::Item(_) | Kind::Quote { .. });
        if let Kind::Item(item) = &into
            && from.at == 0
            && let Some(items) = pasted_items(read(&text, false), item)
        {
            self.remove(from, self.selection.end());
            return self.paste_items(from.block, items);
        }
        let blocks = read(&text, nested);
        let marks = self.stored.unwrap_or_else(|| self.typing_marks());
        self.remove(from, self.selection.end());
        if let [only] = &blocks[..]
            && only.is_paragraph()
        {
            // Plain text takes the style around it.
            let mut inline = only.inline.clone();
            if inline.runs.iter().all(|run| run.marks == 0 && run.chip.is_none()) {
                inline.mark(0..inline.len(), |_| marks & !SOURCE);
            }
            self.put(&inline);
            let outside = inline.runs.last().map_or(0, |run| run.marks);
            return self.changed(from, Some(outside), false);
        }
        self.paste_blocks(from, blocks, &into);
    }

    fn paste_blocks(&mut self, from: Pos, blocks: Blocks, into: &Kind) {
        let index = from.block;
        let inline = &self.blocks[index].inline;
        let (head, tail) = (inline.slice(0..from.at), inline.slice(from.at..inline.len()));
        let mut lines: Blocks = vec![];
        let mut rest = blocks.into_iter();
        let mut first = rest.next();
        let mut start = Block { kind: into.clone(), inline: head };
        if let Some(line) = first.as_ref().filter(|line| line.is_paragraph()) {
            start.inline.append(&line.inline);
            first = None;
            lines.push(Rc::new(start));
        } else if !start.inline.is_empty() || matches!(into, Kind::Item(_) | Kind::Quote { .. }) {
            lines.push(Rc::new(start));
        }
        lines.extend(first.into_iter().chain(rest).map(|line| {
            let quoted = line.is_paragraph() && matches!(into, Kind::Quote { .. });
            if quoted { Rc::new(Block { kind: into.clone(), inline: line.inline.clone() }) } else { line }
        }));
        let last = lines.len() - 1;
        let open = lines[last].is_paragraph() || lines[last].kind == *into && matches!(into, Kind::Quote { .. });
        let mut caret = pos(index + last, lines[last].inline.len());
        if open {
            Rc::make_mut(&mut lines[last]).inline.append(&tail);
        } else if !tail.is_empty() || lines[last].is_rule() {
            let follows = tail.is_empty() && self.blocks.get(index + 1).is_some_and(|next| !next.is_rule());
            if !follows {
                let kind = if matches!(into, Kind::Heading { .. }) && !tail.is_empty() { into.clone() } else { Kind::Paragraph };
                lines.push(Rc::new(Block { kind, inline: tail }));
            }
            caret = pos(index + last + 1, 0);
        }
        self.blocks.splice(index..index + 1, lines);
        self.check_depths();
        self.selection = Selection::caret(caret);
        self.changed(from, None, false);
    }

    fn paste_items(&mut self, index: usize, items: Vec<(Item, Inline)>) {
        let Some(item) = self.blocks[index].item().cloned() else { return };
        let tail = std::mem::take(&mut self.edit(index).inline);
        let last = items.len() - 1;
        let mut lines: Blocks = vec![];
        let mut caret = pos(index + last, 0);
        for (at, (own, mut inline)) in items.into_iter().enumerate() {
            if at == last {
                caret.at = inline.len();
                inline.append(&tail);
            }
            // An empty item takes on the first one pasted.
            let own = if at == 0 && (!tail.is_empty() || item.number().is_some()) { item.clone() } else { Item { depth: own.depth + item.depth, indent: format!("{}{}", item.indent, own.indent), ..own } };
            lines.push(Rc::new(Block { kind: Kind::Item(own), inline }));
        }
        self.blocks.splice(index..index + 1, lines);
        if let Some(number) = item.number() {
            self.renumber(self.following(index), number);
        }
        self.selection = Selection::caret(caret);
        self.changed(pos(index, 0), None, false);
    }
}

/// Several lines pasted at the start of an item continue its list: a list of the same kind gives its
/// items, and plain lines become one item each.
fn pasted_items(blocks: Blocks, item: &Item) -> Option<Vec<(Item, Inline)>> {
    let first = blocks.first()?;
    let own = |index: usize| {
        let mut item = Item { depth: 0, indent: String::new(), ..item.clone() };
        if let (Marker::Task { checked, .. }, true) = (&mut item.marker, index > 0) {
            *checked = false;
        }
        item
    };
    let listed = first.item().is_some_and(|first| first.same_list(item));
    let lines = blocks.iter().skip_while(|block| listed && block.item().is_some());
    if !lines.clone().all(|block| block.is_paragraph() && (!listed || block.inline.is_empty())) {
        return None;
    }
    if listed && blocks.iter().any(|block| block.item().is_some_and(|other| other.depth == 0 && !other.same_list(item))) {
        return None;
    }
    let items: Vec<_> = blocks.iter().enumerate().map(|(index, block)| (block.item().cloned().unwrap_or_else(|| own(index)), block.inline.clone())).collect();
    (items.len() > 1).then_some(items)
}

pub fn previous_grapheme(text: &str, at: usize) -> usize {
    text[..at].grapheme_indices(true).next_back().map_or(0, |(start, _)| start)
}

pub fn next_grapheme(text: &str, at: usize) -> usize {
    text[at..].graphemes(true).next().map_or(text.len(), |grapheme| at + grapheme.len())
}

fn is_word(text: &str) -> bool {
    text.chars().any(char::is_alphanumeric)
}

/// The start of the word before `at`.
pub fn previous_word(text: &str, at: usize) -> usize {
    let mut words: Vec<_> = text.split_word_bound_indices().take_while(|(start, _)| *start < at).collect();
    while words.last().is_some_and(|(_, word)| spaces_only(word)) {
        words.pop();
    }
    words.last().map_or(0, |(start, _)| *start)
}

/// Where Ctrl+Right goes: the next word on Windows, the end of this one elsewhere.
pub fn next_word(text: &str, at: usize) -> usize {
    let mut words = text.split_word_bound_indices().filter(|(start, word)| start + word.len() > at);
    if cfg!(windows) {
        words.next();
        return words.find(|(_, word)| !spaces_only(word)).map_or(text.len(), |(start, _)| start);
    }
    words.find(|(_, word)| !spaces_only(word)).map_or(text.len(), |(start, word)| start + word.len())
}

/// The word a double click selects.
pub fn word_at(text: &str, at: usize) -> Range<usize> {
    let mut words = text.split_word_bound_indices().map(|(start, word)| start..start + word.len()).filter(|range| range.start <= at && at <= range.end);
    let first = words.next().unwrap_or(at..at);
    match words.next() {
        // Between two, the one that reads as a word.
        Some(second) if second.start == at && (is_word(&text[second.clone()]) || !is_word(&text[first.clone()])) => second,
        _ => first,
    }
}
