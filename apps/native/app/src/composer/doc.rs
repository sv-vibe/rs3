//! The message as blocks of styled text, read from and written to Markdown exactly as the web's
//! `richTextDoc.ts` does. Lists are flat: an item knows its depth, and its parent is the last
//! shallower item above it.
use super::inline::*;
use regex::Regex;
use std::{ops::Range, rc::Rc, sync::LazyLock};

#[derive(Clone, Debug, PartialEq)]
pub struct Chip {
    pub path: String,
    pub source: String,
}

impl Chip {
    /// A quote from a response, which leads back to it and can carry a comment.
    pub fn is_quote(&self) -> bool {
        self.source.starts_with("[Assistant quote](")
    }

    pub fn name(&self) -> &str {
        if self.is_quote() || self.source.contains("](rs3-context://") { &self.path } else { super::inline::file_name(&self.path) }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Run {
    pub len: usize,
    pub marks: Marks,
    pub chip: Option<Rc<Chip>>,
}

/// Text with marks. A chip is one `CHIP` character with a run of its own.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Inline {
    pub text: String,
    pub runs: Vec<Run>,
}

impl Inline {
    pub fn plain(text: impl Into<String>) -> Self {
        Self::styled(text, 0)
    }

    pub fn styled(text: impl Into<String>, marks: Marks) -> Self {
        let text = text.into();
        let runs = if text.is_empty() { vec![] } else { vec![Run { len: text.len(), marks, chip: None }] };
        Inline { text, runs }
    }

    pub fn len(&self) -> usize {
        self.text.len()
    }

    pub fn is_empty(&self) -> bool {
        self.text.is_empty()
    }

    pub fn push(&mut self, text: &str, run: Run) {
        if run.len == 0 {
            return;
        }
        self.text.push_str(text);
        match self.runs.last_mut() {
            Some(last) if last.marks == run.marks && last.chip.is_none() && run.chip.is_none() => last.len += run.len,
            _ => self.runs.push(run),
        }
    }

    pub fn append(&mut self, other: &Inline) {
        for (range, run) in other.spans() {
            self.push(&other.text[range], run.clone());
        }
    }

    pub fn spans(&self) -> impl Iterator<Item = (Range<usize>, &Run)> {
        let mut at = 0;
        self.runs.iter().map(move |run| {
            at += run.len;
            (at - run.len..at, run)
        })
    }

    pub fn slice(&self, part: Range<usize>) -> Inline {
        let mut out = Inline::default();
        for (range, run) in self.spans() {
            let cut = range.start.max(part.start)..range.end.min(part.end);
            if cut.start < cut.end {
                out.push(&self.text[cut.clone()], Run { len: cut.len(), ..run.clone() });
            }
        }
        out
    }

    pub fn replace(&mut self, range: Range<usize>, with: &Inline) {
        let tail = self.slice(range.end..self.len());
        *self = self.slice(0..range.start);
        self.append(with);
        self.append(&tail);
    }

    /// Rewrites the marks of part of the text.
    pub fn mark(&mut self, range: Range<usize>, change: impl Fn(Marks) -> Marks) {
        let mut part = self.slice(range.clone());
        for run in &mut part.runs {
            run.marks = change(run.marks);
        }
        self.replace(range, &part);
    }

    pub fn before(&self, at: usize) -> Option<&Run> {
        self.spans().find(|(range, _)| range.start < at && at <= range.end).map(|(_, run)| run)
    }

    pub fn after(&self, at: usize) -> Option<&Run> {
        self.spans().find(|(range, _)| range.start <= at && at < range.end).map(|(_, run)| run)
    }

    /// The text with each chip written out.
    pub fn source(&self) -> String {
        self.spans().map(|(range, run)| run.chip.as_ref().map_or(&self.text[range], |chip| chip.source.as_str())).collect()
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Marker {
    Task { checked: bool, marker_space: String, content_space: Option<String> },
    List { marker: String, space: String },
}

#[derive(Clone, Debug, PartialEq)]
pub struct Item {
    pub depth: usize,
    /// The white space in front of the marker, as the source has it.
    pub indent: String,
    pub marker: Marker,
}

impl Item {
    pub fn is_task(&self) -> bool {
        matches!(self.marker, Marker::Task { .. })
    }

    /// `3.` or `3)`.
    pub fn number(&self) -> Option<&str> {
        match &self.marker {
            Marker::List { marker, .. } if marker.ends_with(['.', ')']) => Some(marker),
            _ => None,
        }
    }

    pub fn same_list(&self, other: &Item) -> bool {
        self.is_task() == other.is_task() && self.number().map(|n| n.ends_with('.')) == other.number().map(|n| n.ends_with('.'))
    }

    pub fn prefix(&self, empty: bool) -> String {
        let fallback = if empty { "" } else { " " };
        let or_fallback = |space: &str| if space.is_empty() { fallback.to_owned() } else { space.to_owned() };
        match &self.marker {
            Marker::Task { checked, marker_space, content_space } => {
                let space = or_fallback(content_space.as_deref().unwrap_or(""));
                format!("{}-{marker_space}[{}]{space}", self.indent, if *checked { "x" } else { " " })
            }
            Marker::List { marker, space } => format!("{}{marker}{}", self.indent, or_fallback(space)),
        }
    }

    /// The column a nested item must reach.
    pub fn content_column(&self) -> usize {
        match &self.marker {
            Marker::Task { marker_space, .. } => content_column(&self.indent, 1, marker_space),
            Marker::List { marker, space } => content_column(&self.indent, marker.len(), space),
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Kind {
    Paragraph,
    Heading { level: usize, space: String },
    Quote { prefix: String },
    Item(Item),
    /// `close` is empty for a fence that was never closed.
    Code { language: String, fence: String, close: String },
    Rule { source: String },
}

#[derive(Clone, Debug, PartialEq)]
pub struct Block {
    pub kind: Kind,
    pub inline: Inline,
}

impl Block {
    pub fn paragraph(inline: Inline) -> Self {
        Block { kind: Kind::Paragraph, inline }
    }

    pub fn item(&self) -> Option<&Item> {
        match &self.kind {
            Kind::Item(item) => Some(item),
            _ => None,
        }
    }

    pub fn is_code(&self) -> bool {
        matches!(self.kind, Kind::Code { .. })
    }

    pub fn is_rule(&self) -> bool {
        matches!(self.kind, Kind::Rule { .. })
    }

    pub fn is_paragraph(&self) -> bool {
        self.kind == Kind::Paragraph
    }

    fn is_gap(&self) -> bool {
        self.is_paragraph() && self.inline.is_empty()
    }
}

pub type Blocks = Vec<Rc<Block>>;

// CommonMark tab stops and list columns, from `listContinuation.ts`.

pub fn indent_width(line: &str, from: usize) -> usize {
    let mut column = from;
    for c in line.chars() {
        match c {
            ' ' => column += 1,
            '\t' => column += 4 - column % 4,
            _ => break,
        }
    }
    column - from
}

pub fn content_column(indent: &str, marker: usize, padding: &str) -> usize {
    let end = indent_width(indent, 0) + marker;
    let space = indent_width(padding, end);
    end + if (1..=4).contains(&space) { space } else { 1 }
}

pub fn next_number(marker: &str) -> String {
    let (digits, delimiter) = marker.split_at(marker.len() - 1);
    let next = format!("{:0width$}", digits.parse::<u64>().unwrap_or(0) + 1, width = digits.len());
    format!("{}{delimiter}", if next.len() <= 9 { &next } else { digits })
}

// Writing.

/// A run of the document and where its Markdown is.
#[derive(Clone, Debug)]
pub struct Piece {
    pub block: usize,
    pub range: Range<usize>,
    /// Where the opening delimiters start.
    pub md: usize,
    pub open: String,
    pub md_len: usize,
    pub chip: bool,
    pub code: bool,
}

pub struct Written {
    pub value: String,
    pub pieces: Vec<Piece>,
    /// Where each block's text starts, and where the block ends, in `value`.
    pub starts: Vec<usize>,
    pub ends: Vec<usize>,
}

/// The opening and closing delimiters around each stretch of a line, with white space at the edges of a style left out of it.
pub fn delimited(inline: &Inline) -> Vec<(Range<usize>, String, String, Run)> {
    let mut parts: Vec<(Range<usize>, Run)> = vec![];
    for (range, run) in inline.spans() {
        if run.chip.is_some() || run.marks & CODE != 0 {
            parts.push((range, run.clone()));
            continue;
        }
        let text = &inline.text[range.clone()];
        let lead = text.len() - text.trim_start_matches(is_space).len();
        let end = lead.max(text.trim_end_matches(is_space).len());
        for (from, to) in [(0, lead), (lead, end), (end, text.len())] {
            if from < to {
                parts.push((range.start + from..range.start + to, run.clone()));
            }
        }
    }
    let blank: Vec<bool> = parts.iter().map(|(range, run)| run.chip.is_none() && run.marks & CODE == 0 && inline.text[range.clone()].chars().all(is_space)).collect();
    for mark in [STRIKE, BOLD, ITALIC] {
        for backward in [false, true] {
            let mut content = false;
            for step in 0..parts.len() {
                let index = if backward { parts.len() - 1 - step } else { step };
                if parts[index].1.marks & mark == 0 {
                    content = false;
                } else if !blank[index] {
                    content = true;
                } else if !content {
                    parts[index].1.marks &= !mark;
                }
            }
        }
    }
    let mut ends: [Option<usize>; 4] = [None; 4];
    let mut nested: Vec<Vec<usize>> = vec![vec![]; parts.len()];
    for index in (0..parts.len()).rev() {
        for (order, mark) in NESTING.iter().enumerate() {
            if parts[index].1.marks & mark == 0 {
                ends[order] = None;
            } else {
                ends[order].get_or_insert(index);
                nested[index].push(order);
            }
        }
        nested[index].sort_by_key(|order| (std::cmp::Reverse(ends[*order]), *order));
    }
    for index in 1..nested.len() {
        let mut kept: Vec<usize> = nested[index - 1].iter().copied().take_while(|order| nested[index].contains(order)).collect();
        kept.extend(nested[index].iter().copied().filter(|order| !kept.contains(order)).collect::<Vec<_>>());
        nested[index] = kept;
    }
    let shared = |a: &[usize], b: Option<&Vec<usize>>| b.map_or(0, |b| a.iter().zip(b).take_while(|(a, b)| a == b).count());
    let text = |orders: &[usize]| orders.iter().map(|order| delimiter(NESTING[*order])).collect::<String>();
    (0..parts.len())
        .map(|index| {
            let marks = &nested[index];
            let open = text(&marks[shared(marks, index.checked_sub(1).map(|index| &nested[index]))..]);
            let mut closing = marks[shared(marks, nested.get(index + 1))..].to_vec();
            closing.reverse();
            (parts[index].0.clone(), open, text(&closing), parts[index].1.clone())
        })
        .collect()
}

fn dash_rule(source: &str) -> bool {
    let line = source.trim_end_matches(['\r', '\t', ' ']);
    !line.is_empty() && line.bytes().all(|byte| byte == b'-')
}

fn blank_line_before(blocks: &Blocks, index: usize) -> bool {
    let (previous, block) = (&blocks[index - 1], &blocks[index]);
    let next = || blocks[index..].iter().find(|block| !block.is_gap());
    match &previous.kind {
        Kind::Item(_) => block.item().is_none() && next().is_some_and(|next| next.is_paragraph()),
        Kind::Quote { .. } => block.is_paragraph() && !block.inline.is_empty(),
        Kind::Paragraph if !previous.inline.is_empty() => {
            // Markdown reads a numbered item that does not start at 1 straight after a line as more of that line.
            next().and_then(|next| next.item()).and_then(|item| item.number()).is_some_and(|number| number[..number.len() - 1].parse() != Ok(1))
                || matches!(&block.kind, Kind::Rule { source } if dash_rule(source))
        }
        _ => false,
    }
}

fn is_closing_fence(line: &str, fence: &str) -> bool {
    let line = line.trim_end_matches('\r').trim_end_matches([' ', '\t']);
    let mark = fence.as_bytes()[0];
    line.len() >= fence.len().max(3) && line.bytes().all(|byte| byte == mark)
}

/// Opening and closing lines, made longer than any fence inside the code.
fn fences(language: &str, fence: &str, close: &str, code: &str, followed: bool) -> (String, String) {
    let inside = code.split('\n').map(|line| {
        let spaces = line.bytes().take_while(|byte| *byte == b' ').count();
        if (1..=3).contains(&spaces) { &line[spaces..] } else { line }
    });
    let longest = inside.filter(|line| is_closing_fence(line, fence)).map(|line| line.bytes().take_while(|byte| *byte == fence.as_bytes()[0]).count()).max();
    let (mut fence, mut close) = (fence.to_owned(), close.to_owned());
    if let Some(longest) = longest {
        fence = fence[..1].repeat(longest + 1);
        if !close.is_empty() {
            close = format!("\n{fence}");
        }
    }
    if close.is_empty() && followed {
        close = format!("\n{fence}");
    }
    (format!("{fence}{language}{}", if code.is_empty() { "" } else { "\n" }), close)
}

pub fn write(blocks: &Blocks) -> Written {
    let mut out = Written { value: String::new(), pieces: vec![], starts: vec![], ends: vec![] };
    for (index, block) in blocks.iter().enumerate() {
        let last = index + 1 == blocks.len();
        // The line a rule keeps after it, for the caret, is not part of the message.
        let caret_line = last && index > 0 && block.is_gap() && blocks[index - 1].is_rule();
        if index > 0 && !caret_line {
            out.value.push('\n');
        }
        if index > 0 && blank_line_before(blocks, index) {
            out.value.push('\n');
        }
        match &block.kind {
            Kind::Paragraph => {}
            Kind::Heading { level, space } => {
                out.value.push_str(&"#".repeat(*level));
                out.value.push_str(space);
            }
            Kind::Quote { prefix } => out.value.push_str(prefix),
            Kind::Item(item) => out.value.push_str(&item.prefix(block.inline.is_empty())),
            Kind::Rule { source } => out.value.push_str(if source.is_empty() { "---" } else { source }),
            Kind::Code { language, fence, close } => {
                let code = &block.inline.text;
                let (open, close) = fences(language, fence, close, code, !last);
                let md = out.value.len();
                out.value.extend([&open, code, &close].map(String::as_str));
                out.starts.push(md + open.len());
                out.ends.push(out.value.len());
                out.pieces.push(Piece { block: index, range: 0..code.len(), md, md_len: out.value.len() - md, open, chip: false, code: true });
                continue;
            }
        }
        out.starts.push(out.value.len());
        for (range, open, close, run) in delimited(&block.inline) {
            let md = out.value.len();
            let source = run.chip.as_ref().map_or(&block.inline.text[range.clone()], |chip| &chip.source);
            out.value.extend([&open, source, &close]);
            out.pieces.push(Piece { block: index, range, md, md_len: out.value.len() - md, open, chip: run.chip.is_some(), code: false });
        }
        out.ends.push(out.value.len());
    }
    out
}

/// A place in the document: a block, and a byte offset in its text.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
pub struct Pos {
    pub block: usize,
    pub at: usize,
}

impl Written {
    pub fn offset(&self, pos: Pos) -> usize {
        // The end of a style is outside it; the end of code is before its closing fence.
        let first = self.pieces.partition_point(|piece| piece.block < pos.block);
        let mut pieces = self.pieces[first..].iter().take_while(|piece| piece.block == pos.block);
        let piece = pieces.find(|piece| piece.range.contains(&pos.at) || piece.code && pos.at == piece.range.end);
        piece.map_or(self.ends[pos.block], |piece| piece.md + piece.open.len() + pos.at - piece.range.start)
    }

    pub fn position(&self, offset: usize) -> Pos {
        if let Some(piece) = self.pieces.iter().find(|piece| piece.md <= offset && offset < piece.md + piece.md_len) {
            let within = (offset - piece.md).saturating_sub(piece.open.len());
            let at = if piece.chip && within > 0 { piece.range.end } else { (piece.range.start + within).min(piece.range.end) };
            return Pos { block: piece.block, at };
        }
        // In a prefix or a line break: the next text, unless the offset is a block's own end.
        let block = self.ends.partition_point(|end| *end < offset).min(self.ends.len() - 1);
        let at = if offset < self.ends[block] { 0 } else { self.pieces.iter().filter(|piece| piece.block == block).map(|piece| piece.range.end).max().unwrap_or(0) };
        Pos { block, at }
    }
}

/// Moves an offset in `value` past the blank lines that writing it again added.
pub fn moved_offset(value: &str, written: &str, offset: usize) -> usize {
    if value == written {
        return offset;
    }
    let (value, written) = (value.as_bytes(), written.as_bytes());
    let (mut index, mut mapped, mut target) = (0, 0, None);
    while index < value.len() && mapped < written.len() {
        if index == offset {
            target.get_or_insert(mapped);
        }
        if value[index] == written[mapped] || written[mapped] != b'\n' {
            index += 1;
        }
        mapped += 1;
    }
    if index != value.len() || mapped != written.len() { offset } else { target.unwrap_or(mapped + offset.saturating_sub(index)) }
}

// Reading.

pub fn opening_fence(line: &str) -> Option<(String, String)> {
    let mark = line.bytes().next().filter(|byte| matches!(byte, b'`' | b'~'))?;
    let length = line.bytes().take_while(|byte| *byte == mark).count();
    let language = &line[length..];
    (length >= 3 && !(mark == b'`' && language.contains('`'))).then(|| (line[..length].to_owned(), language.to_owned()))
}

pub fn closes(line: &str, fence: &str) -> bool {
    is_closing_fence(line, fence)
}

/// A list marker at the start of a line, and its length. The item's depth is not known here.
pub fn list_prefix(line: &str) -> Option<(Item, usize)> {
    static TASK: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^([ \t]*)-([ \t]+)\[([ xX])\]([ \t]*)").unwrap());
    static MARK: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^([ \t]*)([0-9]{1,9}[.)]|[-*+])([ \t]*)").unwrap());
    if let Some(found) = TASK.captures(line) {
        let end = found[0].len();
        if end == line.len() || !found[4].is_empty() {
            let marker = Marker::Task { checked: &found[3] != " ", marker_space: found[2].to_owned(), content_space: Some(found[4].to_owned()) };
            return Some((Item { depth: 0, indent: found[1].to_owned(), marker }, end));
        }
    }
    let found = MARK.captures(line)?;
    let end = found[0].len();
    (end == line.len() || !found[3].is_empty())
        .then(|| (Item { depth: 0, indent: found[1].to_owned(), marker: Marker::List { marker: found[2].to_owned(), space: found[3].to_owned() } }, end))
}

fn rule_line(line: &str) -> bool {
    let marks = line.strip_suffix('\r').unwrap_or(line);
    let Some(mark) = marks.chars().next().filter(|c| matches!(c, '-' | '*' | '_')) else { return false };
    marks.chars().all(|c| c == mark || c == ' ' || c == '\t') && marks.matches(mark).count() >= 3
}

fn heading_line(line: &str) -> Option<(usize, usize)> {
    let level = line.bytes().take_while(|byte| *byte == b'#').count();
    let space = line[level..].bytes().take_while(|byte| matches!(byte, b' ' | b'\t')).count();
    ((1..=6).contains(&level) && space > 0).then_some((level, space))
}

struct Reader {
    chips: std::vec::IntoIter<Rc<Chip>>,
    stand_in: char,
}

impl Reader {
    fn inline(&mut self, text: &str) -> Inline {
        let units = units(text);
        let mut out = Inline::default();
        for (range, marks) in unit_runs(&units) {
            let Some(marks) = marks else { continue };
            for (index, part) in text[range].split(self.stand_in).enumerate() {
                if index > 0 {
                    let mut own = [0; 4];
                    out.push(CHIP.encode_utf8(&mut own), Run { len: CHIP.len_utf8(), marks, chip: self.chips.next() });
                }
                out.push(part, Run { len: part.len(), marks, chip: None });
            }
        }
        out
    }

    fn literal(&mut self, text: &str) -> String {
        let mut out = String::new();
        for (index, part) in text.split(self.stand_in).enumerate() {
            if index > 0 {
                out.push_str(&self.chips.next().map(|chip| chip.source.clone()).unwrap_or_default());
            }
            out.push_str(part);
        }
        out
    }
}

/// `nested` text, going into a list item or a quote, keeps block markers as text.
pub fn read(value: &str, nested: bool) -> Blocks {
    let stand_in = std::iter::once(CHIP).chain('\u{e000}'..).find(|c| !value.contains(*c)).unwrap_or(CHIP);
    let (mut text, mut chips, mut end) = (String::with_capacity(value.len()), vec![], 0);
    for mention in mentions(value) {
        text.push_str(&value[end..mention.range.start]);
        text.push(stand_in);
        end = mention.range.end;
        chips.push(Rc::new(Chip { path: mention.path, source: value[mention.range].to_owned() }));
    }
    text.push_str(&value[end..]);
    let mut reader = Reader { chips: chips.into_iter(), stand_in };
    let lines: Vec<&str> = text.split('\n').collect();
    let mut entries: Vec<Block> = vec![];
    let mut index = 0;
    while index < lines.len() {
        let line = lines[index];
        index += 1;
        if nested {
            entries.push(Block::paragraph(reader.inline(line)));
        } else if let Some((fence, language)) = opening_fence(line) {
            let language = reader.literal(&language);
            let (mut code, mut close) = (vec![], String::new());
            while index < lines.len() {
                index += 1;
                if is_closing_fence(lines[index - 1], &fence) {
                    close = format!("\n{}", lines[index - 1]);
                    break;
                }
                code.push(reader.literal(lines[index - 1]));
            }
            entries.push(Block { kind: Kind::Code { language, fence, close }, inline: Inline::plain(code.join("\n")) });
        } else if rule_line(line) {
            entries.push(Block { kind: Kind::Rule { source: line.to_owned() }, inline: Inline::default() });
        } else if let Some((level, space)) = heading_line(line) {
            let kind = Kind::Heading { level, space: line[level..level + space].to_owned() };
            entries.push(Block { kind, inline: reader.inline(&line[level + space..]) });
        } else if let Some(rest) = line.strip_prefix('>') {
            let prefix = 1 + rest.len() - rest.trim_start_matches([' ', '\t']).len();
            entries.push(Block { kind: Kind::Quote { prefix: line[..prefix].to_owned() }, inline: reader.inline(&line[prefix..]) });
        } else if let Some((item, prefix)) = list_prefix(line) {
            entries.push(Block { kind: Kind::Item(item), inline: reader.inline(&line[prefix..]) });
        } else {
            entries.push(Block::paragraph(reader.inline(line)));
        }
    }

    let mut blocks: Blocks = vec![];
    let mut indents: Vec<String> = vec![];
    // A blank line that is only a separator leaves the list or quote before it open.
    let (mut in_list, mut in_quote) = (false, false);
    for index in 0..entries.len() {
        let prose = |at: usize| entries.get(at).is_some_and(|entry| entry.is_paragraph() && !entry.inline.is_empty());
        let gap = entries[index].is_gap();
        let after_prose = index > 0 && prose(index - 1) && gap;
        let next = if gap && (after_prose || in_list && !in_quote) { (index + 1..entries.len()).find(|at| !entries[*at].is_gap()).unwrap_or(entries.len()) } else { index + 1 };
        let separates = (in_quote || in_list) && gap && prose(next);
        let before_number = after_prose
            && entries.get(next).and_then(|entry| entry.item()).and_then(Item::number).is_some_and(|number| number[..number.len() - 1].parse() != Ok(1));
        let mut block = entries[index].clone();
        in_quote = matches!(block.kind, Kind::Quote { .. });
        in_list = false;
        if separates || before_number {
            indents.clear();
            continue;
        }
        if let Kind::Item(item) = &mut block.kind {
            in_list = true;
            loop {
                match indents.last() {
                    Some(top) if *top == item.indent => {}
                    Some(top) if !top.is_empty() && !item.indent.starts_with(top.as_str()) => {
                        if indents.len() > 1 {
                            indents.pop();
                            continue;
                        }
                        indents[0] = item.indent.clone();
                    }
                    _ => indents.push(item.indent.clone()),
                }
                break;
            }
            item.depth = indents.len() - 1;
        } else {
            indents.clear();
        }
        blocks.push(Rc::new(block));
    }
    blocks
}

/// A document that always has a line for the caret.
pub fn open(value: &str) -> Blocks {
    let mut blocks = read(value, false);
    if blocks.last().is_none_or(|block| block.is_rule()) {
        blocks.push(Rc::new(Block::paragraph(Inline::default())));
    }
    blocks
}

/// The message the web sends for this text: `trimMessageText`.
pub fn trimmed(value: &str) -> &str {
    static SLASH: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^/[^\s/]+(?:\s|$)").unwrap());
    let lead = &value[..value.len() - value.trim_start_matches(is_space).len()];
    let kept = lead.rfind('\n').map_or(0, |at| at + 1);
    let trimmed = value[kept..].trim_end_matches(is_space);
    let body = trimmed.trim_start_matches(is_space);
    if trimmed.contains('\n') && !SLASH.is_match(body) { trimmed } else { body }
}
