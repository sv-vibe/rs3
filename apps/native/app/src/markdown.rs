//! Splits markdown into rows, so the list can virtualize inside long messages.
use crate::timeline::{item::{Picture, Source}, math::Formula};
use gpui_kit::SharedString;
use pulldown_cmark::{Alignment, CodeBlockKind, Event, HeadingLevel, Options, Parser, Tag, TagEnd};
use std::{borrow::Cow, cell::{Cell, RefCell}, ops::Range, rc::Rc};

/// Lines of code, or of tool output, that share one row.
pub const CHUNK: usize = 40;
const BLOCK_GAP: f32 = 10.4;
/// A longer line would take the window seconds to lay out. Copying the block still gives all of it.
const LONG_LINE: usize = 8_000;

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Style {
    pub bold: bool,
    pub italic: bool,
    pub strike: bool,
    pub code: bool,
    pub link: bool,
    /// A mention or a file, drawn on a background of its own.
    pub chip: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Container {
    Quote,
    /// The marker is only on the item's first row.
    Item { marker: Option<SharedString>, checked: Option<bool>, wide: bool },
}

#[derive(Debug)]
pub struct Code {
    pub language: SharedString,
    pub text: SharedString,
    pub styles: RefCell<crate::highlight::Styles>,
    /// Whether long lines go on below, and how far the others are scrolled to the side.
    pub wraps: Cell<Option<bool>>,
    pub scrolled: Cell<f32>,
    /// The longest line and the room for it, as last drawn.
    pub width: Cell<(f32, f32)>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Columns {
    pub widths: Vec<f32>,
    /// The width of each column's longest word, below which it would break words.
    pub words: Vec<f32>,
    pub right: Vec<bool>,
}

#[derive(Clone, Debug)]
pub enum Kind {
    Text,
    Heading(u8),
    Code { code: Rc<Code>, start: usize, first: bool, last: bool },
    Table { columns: Rc<Columns>, header: bool },
    Rule,
    Formula(Rc<Formula>),
    Image(Rc<Picture>),
    /// A response that a sent message quotes or replies to.
    Card(Rc<crate::timeline::Card>),
    /// A line drawn from its item: a step, a fold, a divider. It has no text to select.
    Line(Part),
    /// The name above an input of a tool call or a file.
    Name,
}

/// Which line of its item a `Kind::Line` is.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Part {
    Main,
    /// Who sent a message that is not the user's.
    Author,
    Attachments,
    /// Buttons, state and time under a message.
    Meta,
}

#[derive(Clone, Debug)]
pub struct Row {
    pub kind: Kind,
    pub text: SharedString,
    /// Table cells; a single range for everything else.
    pub cells: Vec<Range<usize>>,
    pub spans: Vec<(Range<usize>, Style)>,
    pub links: Vec<(Range<usize>, SharedString)>,
    /// Formulas within the text, each in place of spaces.
    pub formulas: Vec<(Range<usize>, Rc<Formula>)>,
    /// What a link within the message can lead to.
    pub anchor: Option<SharedString>,
    pub containers: Vec<Container>,
    /// Space above the row, inside the first `shared` containers.
    pub gap: f32,
    pub shared: usize,
    /// Follows the row before it without a blank line when copied.
    pub tight: bool,
}

impl PartialEq for Row {
    fn eq(&self, other: &Self) -> bool {
        let kind = match (&self.kind, &other.kind) {
            (Kind::Code { code, start, first, last }, Kind::Code { code: code2, start: start2, first: first2, last: last2 }) => {
                (&code.language, start, first, last) == (&code2.language, start2, first2, last2)
            }
            (Kind::Table { columns, header }, Kind::Table { columns: columns2, header: header2 }) => columns == columns2 && header == header2,
            (Kind::Heading(level), Kind::Heading(level2)) => level == level2,
            (Kind::Line(part), Kind::Line(other)) => part == other,
            (Kind::Formula(formula), Kind::Formula(other)) => formula.source == other.source,
            (Kind::Image(picture), Kind::Image(other)) => picture == other,
            (Kind::Card(card), Kind::Card(other)) => card == other,
            (a, b) => std::mem::discriminant(a) == std::mem::discriminant(b),
        };
        kind && self.text == other.text
            && self.cells == other.cells
            && self.spans == other.spans
            && self.links == other.links
            && self.anchor == other.anchor
            && self.formulas.len() == other.formulas.len()
            && self.formulas.iter().zip(&other.formulas).all(|(a, b)| a.0 == b.0 && a.1.source == b.1.source)
            && self.containers == other.containers
            && self.gap == other.gap
            && self.shared == other.shared
            && self.tight == other.tight
    }
}

impl Row {
    pub fn plain(kind: Kind, text: impl Into<SharedString>) -> Self {
        let text = text.into();
        Row { kind, cells: vec![0..text.len()], text, spans: vec![], links: vec![], formulas: vec![], anchor: None, containers: vec![], gap: 0., shared: 0, tight: false }
    }

    /// A one-line preview, keeping the same byte offsets for drawing and copying.
    pub fn summary(kind: Kind, prefix: &str, source: &str) -> Self {
        let mut text = prefix.to_owned();
        let mut spans = Vec::new();
        for row in parse(source, true).rows {
            if row.text.is_empty() {
                continue;
            }
            if !text.is_empty() {
                text.push(' ');
            }
            let start = text.len();
            text.push_str(&row.text.replace(['\r', '\n', '\t'], " "));
            spans.extend(row.spans.into_iter().map(|(range, style)| (start + range.start..start + range.end, style)));
        }
        Self { spans, ..Self::plain(kind, text) }
    }

    /// The row with only its first `len` bytes, for text that is still being revealed.
    pub fn truncated(&self, len: usize) -> Row {
        let len = self.text.floor_char_boundary(len);
        let mut row = self.clone();
        row.text = self.text[..len].to_owned().into();
        row.cells.iter_mut().for_each(|cell| *cell = cell.start.min(len)..cell.end.min(len));
        row.spans.retain_mut(|(range, _)| clip(range, len));
        row.links.retain_mut(|(range, _)| clip(range, len));
        row.formulas.retain_mut(|(range, _)| clip(range, len));
        row
    }
}

fn cut(line: &str) -> Cow<'_, str> {
    if line.len() <= LONG_LINE {
        return line.into();
    }
    let end = line.floor_char_boundary(LONG_LINE);
    format!("{}… ({} more characters)", &line[..end], line[end..].chars().count()).into()
}

/// The rows of one block of code.
pub fn code(language: &str, text: &str) -> Vec<Row> {
    let mut b = Builder::default();
    b.code(language.to_owned().into(), text.to_owned().into());
    b.rows
}

fn clip(range: &mut Range<usize>, len: usize) -> bool {
    range.end = range.end.min(len);
    range.start < range.end
}

/// Cuts text into row-sized runs of lines, as byte ranges without the newline between them.
pub fn chunks(text: &str) -> Vec<Range<usize>> {
    let mut ranges = Vec::new();
    let mut start = 0;
    for (count, (at, _)) in text.match_indices('\n').enumerate() {
        if (count + 1) % CHUNK == 0 {
            ranges.push(start..at);
            start = at + 1;
        }
    }
    ranges.push(start..text.len());
    ranges
}

pub struct Parsed {
    pub rows: Vec<Row>,
    /// Where the last top-level block starts, in the source and in `rows`. Text appended later cannot
    /// change anything before it, except through link definitions.
    pub tail: (usize, usize),
}

#[derive(Default)]
struct Builder {
    rows: Vec<Row>,
    text: String,
    spans: Vec<(Range<usize>, Style)>,
    links: Vec<(Range<usize>, SharedString)>,
    formulas: Vec<(Range<usize>, Rc<Formula>)>,
    anchor: Option<SharedString>,
    /// Inline tags that are open, and where each started.
    open: Vec<(Tag<'static>, usize)>,
    containers: Vec<Container>,
    /// The next number of each open list, and whether numbers need a wider gutter.
    lists: Vec<(Option<u64>, bool)>,
    /// The first row of the outermost open list.
    list_start: usize,
    below: f32,
    shared: usize,
    paragraph: bool,
}

/// Marks `\(x\)` and `\[x\]` as formulas for the parser, which knows only dollars. Lengths stay, so
/// places in the result are places in the source.
fn with_dollars(source: &str) -> Cow<'_, str> {
    if !source.contains("\\(") && !source.contains("\\[") {
        return source.into();
    }
    let mut text = source.to_owned().into_bytes();
    let (mut at, mut fence, mut ticks, mut open) = (0, false, 0, None);
    while at < text.len() {
        let is_line_start = at == 0 || text[at - 1] == b'\n';
        if is_line_start && source[at..].trim_start_matches([' ', '\t']).starts_with("```") {
            fence ^= true;
            at += source[at..].find('\n').unwrap_or(source.len() - at);
            continue;
        }
        match text[at] {
            _ if fence => {}
            b'`' => {
                let run = text[at..].iter().take_while(|byte| **byte == b'`').count();
                ticks = if ticks == 0 { run } else if ticks == run { 0 } else { ticks };
                at += run;
                continue;
            }
            b'\n' if text.get(at + 1) == Some(&b'\n') => (ticks, open) = (0, None),
            b'\\' if ticks == 0 && at + 1 < text.len() => {
                match (text[at + 1], open) {
                    (b'(' | b'[', None) => open = Some((at, text[at + 1])),
                    (b')', Some((start, b'('))) | (b']', Some((start, b'['))) => {
                        text[start..start + 2].copy_from_slice(b"$$");
                        text[at..at + 2].copy_from_slice(b"$$");
                        open = None;
                    }
                    _ => {}
                }
                at += 2;
                continue;
            }
            _ => {}
        }
        at += 1;
    }
    String::from_utf8(text).map_or(source.into(), Cow::Owned)
}

/// What an image or a link in a message leads to.
pub enum Target {
    /// A mention or another context of a message, shown by its name alone.
    Chip,
    Web,
    /// `<environment>/<thread>`; the environment is empty for the one the message is in.
    Thread(String),
    File(String),
    /// Within the message.
    Anchor(String),
    Unknown,
}

pub fn target(url: &str) -> Target {
    if url.starts_with("rs3-context:") {
        return Target::Chip;
    }
    if let Some(rest) = url.strip_prefix("rs3-thread://v2/").or(url.strip_prefix("rs3://threads/")) {
        return if rest.contains('/') { Target::Thread(decoded(rest)) } else { Target::Unknown };
    }
    if let Some(rest) = url.strip_prefix("rs3-thread://v1/") {
        return Target::Thread(format!("/{}", decoded(rest)));
    }
    if let Some(anchor) = url.strip_prefix('#') {
        return Target::Anchor(anchor.to_owned());
    }
    if ["https://", "http://", "mailto:"].iter().any(|scheme| url.get(..scheme.len()).is_some_and(|start| start.eq_ignore_ascii_case(scheme))) {
        return Target::Web;
    }
    let path = url.strip_prefix("file://").unwrap_or(url);
    let is_drive = path.as_bytes().get(1) == Some(&b':') && path.as_bytes()[0].is_ascii_alphabetic();
    if path.is_empty() || !is_drive && path.split(['/', '?', '#']).next().is_some_and(|start| start.contains(':') && !start.contains('.')) {
        return Target::Unknown;
    }
    Target::File(decoded(path))
}

/// The HTML file a link leads to, without the place in it. A link to a line means the source instead.
pub fn page(url: &str) -> Option<String> {
    let Target::File(path) = target(url.split(['?', '#']).next()?) else { return None };
    let is_drive = path.starts_with('/') && path.as_bytes().get(2) == Some(&b':') && path.as_bytes()[1].is_ascii_alphabetic();
    let path = if is_drive { path[1..].to_owned() } else { path };
    // `target` takes `javascript:a.html` for a file, because of its dot.
    let has_scheme = path.split_once(':').is_some_and(|(scheme, _)| scheme.len() > 1 && scheme.bytes().all(|c| c.is_ascii_alphanumeric() || b"+-.".contains(&c)));
    let is_page = !has_scheme && !url.contains("#L") && rs3_core::files::kind(&path) == rs3_core::files::Kind::Html;
    is_page.then_some(path)
}

/// Undoes `%20` and the like.
fn decoded(text: &str) -> String {
    let mut bytes = Vec::with_capacity(text.len());
    let mut rest = text.as_bytes();
    while let [first, after @ ..] = rest {
        let hex = (*first == b'%').then(|| after.get(..2).and_then(|hex| u8::from_str_radix(std::str::from_utf8(hex).ok()?, 16).ok())).flatten();
        bytes.push(hex.unwrap_or(*first));
        rest = if hex.is_some() { &after[2..] } else { after };
    }
    String::from_utf8(bytes).unwrap_or_else(|_| text.to_owned())
}

pub fn parse(source: &str, keep_breaks: bool) -> Parsed {
    let options = Options::ENABLE_TABLES | Options::ENABLE_STRIKETHROUGH | Options::ENABLE_TASKLISTS | Options::ENABLE_MATH | Options::ENABLE_FOOTNOTES;
    let original = source;
    let source = &*with_dollars(source);
    // Footnotes in the order they are first named, and their text for the end of the message.
    let mut notes: Vec<String> = Vec::new();
    let mut note_rows: Vec<(String, Vec<Row>)> = Vec::new();
    let mut note_start = 0;
    let mut b = Builder::default();
    let mut tail = (0, 0);
    let mut depth = 0;
    let mut heading = 0;
    let mut code: Option<(SharedString, String)> = None;
    // The document's own builder, while `b` collects one table cell.
    let mut document = None;
    let mut table_rows: Vec<Vec<Builder>> = Vec::new();
    let mut aligns: Vec<Alignment> = Vec::new();
    for (event, range) in Parser::new_ext(source, options).into_offset_iter() {
        if depth == 0 && !matches!(event, Event::End(_)) {
            b.flush(Kind::Text, 0.);
            tail = (range.start, b.rows.len());
        }
        match &event {
            Event::Start(_) => depth += 1,
            Event::End(_) => depth -= 1,
            _ => {}
        }
        match event {
            Event::Start(tag) => match tag {
                Tag::Paragraph => {
                    b.flush(Kind::Text, 0.);
                    b.above(BLOCK_GAP);
                    b.paragraph = true;
                }
                Tag::Heading { level, .. } => {
                    b.flush(Kind::Text, 0.);
                    b.above(20.);
                    heading = match level {
                        HeadingLevel::H1 => 1,
                        HeadingLevel::H2 => 2,
                        HeadingLevel::H3 => 3,
                        HeadingLevel::H4 => 4,
                        HeadingLevel::H5 => 5,
                        HeadingLevel::H6 => 6,
                    };
                }
                Tag::BlockQuote(_) => {
                    b.flush(Kind::Text, 0.);
                    b.above(BLOCK_GAP);
                    b.containers.push(Container::Quote);
                }
                Tag::CodeBlock(kind) => {
                    b.flush(Kind::Text, 0.);
                    b.above(BLOCK_GAP);
                    let language = match kind {
                        CodeBlockKind::Fenced(info) => info.split([' ', ',', '{']).next().unwrap_or("").to_lowercase(),
                        CodeBlockKind::Indented => String::new(),
                    };
                    code = Some((language.into(), String::new()));
                }
                Tag::List(first) => {
                    b.flush(Kind::Text, 0.);
                    b.above(BLOCK_GAP);
                    if b.lists.is_empty() {
                        b.list_start = b.rows.len();
                    }
                    b.lists.push((first, first.is_some_and(|first| first > 90)));
                }
                Tag::Item => {
                    b.flush(Kind::Text, 0.);
                    b.above(4.);
                    let level = b.lists.len();
                    let marker = match b.lists.last_mut() {
                        Some((Some(number), _)) => {
                            *number += 1;
                            format!("{}.", *number - 1)
                        }
                        _ => ["•", "◦", "▪"][(level.max(1) - 1).min(2)].to_owned(),
                    };
                    let wide = b.lists.last().is_some_and(|list| list.1);
                    b.containers.push(Container::Item { marker: Some(marker.into()), checked: None, wide });
                }
                Tag::Table(alignments) => {
                    b.flush(Kind::Text, 0.);
                    b.above(BLOCK_GAP);
                    aligns = alignments;
                    table_rows.clear();
                }
                Tag::HtmlBlock => {
                    b.flush(Kind::Text, 0.);
                    b.above(BLOCK_GAP);
                }
                Tag::TableCell => document = Some(std::mem::take(&mut b)),
                Tag::FootnoteDefinition(label) => {
                    b.flush(Kind::Text, 0.);
                    note_start = b.rows.len();
                    note_rows.push((label.to_string(), vec![]));
                }
                Tag::Link { ref dest_url, .. } | Tag::Image { ref dest_url, .. } => {
                    let chip = match target(dest_url) {
                        Target::Chip => true,
                        Target::File(_) | Target::Thread(_) => matches!(tag, Tag::Link { .. }),
                        _ => false,
                    };
                    b.open.push((tag.into_static(), b.text.len()));
                    if chip {
                        b.push(CHIP_SPACE, false);
                    }
                }
                Tag::Emphasis | Tag::Strong | Tag::Strikethrough => b.open.push((tag.into_static(), b.text.len())),
                _ => {}
            },
            Event::End(tag) => match tag {
                TagEnd::Paragraph | TagEnd::HtmlBlock => {
                    b.flush(Kind::Text, BLOCK_GAP);
                    b.paragraph = false;
                }
                TagEnd::Heading(_) => b.flush(Kind::Heading(heading), 8.),
                TagEnd::BlockQuote(_) => {
                    b.flush(Kind::Text, 0.);
                    b.close_container();
                    b.above(BLOCK_GAP);
                }
                TagEnd::Item => {
                    b.flush(Kind::Text, 0.);
                    // An item with nothing in it still shows its marker.
                    if matches!(b.containers.last(), Some(Container::Item { marker: Some(_), .. })) {
                        b.emit(Row::plain(Kind::Text, ""), 0.);
                    }
                    b.close_container();
                }
                TagEnd::List(_) => {
                    b.lists.pop();
                    b.above(BLOCK_GAP);
                }
                TagEnd::CodeBlock => {
                    let Some((language, mut text)) = code.take() else { continue };
                    if text.ends_with('\n') {
                        text.pop();
                    }
                    if language == "math" {
                        let formula = Formula::new(&text, &format!("```math\n{text}\n```"), true);
                        if formula.is_drawn() {
                            b.formula_row(formula);
                            continue;
                        }
                    }
                    b.code(language, text.into());
                }
                TagEnd::TableCell => {
                    let cell = std::mem::replace(&mut b, document.take().unwrap_or_default());
                    match table_rows.last_mut() {
                        Some(row) => row.push(cell),
                        None => table_rows.push(vec![cell]),
                    }
                }
                TagEnd::TableHead | TagEnd::TableRow => table_rows.push(vec![]),
                TagEnd::Table => {
                    table_rows.pop();
                    b.table(std::mem::take(&mut table_rows), &aligns);
                }
                TagEnd::Emphasis | TagEnd::Strong | TagEnd::Strikethrough => drop(b.open.pop()),
                TagEnd::FootnoteDefinition => {
                    b.flush(Kind::Text, 0.);
                    if let Some((_, rows)) = note_rows.last_mut() {
                        *rows = b.rows.split_off(note_start);
                    }
                }
                TagEnd::Image if document.is_none() && !matches!(b.open.last(), Some((Tag::Image { dest_url, .. }, _)) if dest_url.starts_with("rs3-context:")) => {
                    let Some((Tag::Image { dest_url, .. }, start)) = b.open.pop() else { continue };
                    let name = b.text.split_off(start.min(b.text.len()));
                    b.spans.retain_mut(|(range, _)| clip(range, start));
                    b.flush(Kind::Text, BLOCK_GAP);
                    b.above(BLOCK_GAP);
                    b.emit(Row::plain(Kind::Image(Rc::new(picture(&dest_url, &name))), ""), BLOCK_GAP);
                }
                TagEnd::Link | TagEnd::Image => {
                    if let Some((Tag::Link { dest_url, .. } | Tag::Image { dest_url, .. }, start)) = b.open.pop()
                        && start < b.text.len()
                    {
                        b.links.push((start..b.text.len(), dest_url.to_string().into()));
                    }
                }
                _ => {}
            },
            Event::Text(text) => match &mut code {
                Some((_, code)) => code.push_str(&text),
                None => b.push(&text, false),
            },
            Event::Code(text) => b.push(&text, true),
            Event::InlineMath(tex) => b.formula(&tex, &original[range], false),
            Event::DisplayMath(tex) => {
                let written = &original[range];
                let is_inline = written.starts_with("\\(");
                let formula = Formula::new(&tex, written, !is_inline);
                if is_inline || document.is_some() || !formula.is_drawn() {
                    b.formula(&tex, written, !is_inline);
                } else {
                    b.flush(Kind::Text, BLOCK_GAP);
                    b.formula_row(formula);
                }
            }
            Event::FootnoteReference(label) => {
                let number = notes.iter().position(|note| **note == *label).unwrap_or_else(|| {
                    notes.push(label.to_string());
                    notes.len() - 1
                }) + 1;
                let start = b.text.len();
                b.text.extend(number.to_string().bytes().map(|digit| ['⁰', '¹', '²', '³', '⁴', '⁵', '⁶', '⁷', '⁸', '⁹'][(digit - b'0') as usize]));
                b.spans.push((start..b.text.len(), Style { link: true, ..Default::default() }));
                b.links.push((start..b.text.len(), format!("#fn-{number}").into()));
                b.anchor.get_or_insert_with(|| format!("fnref-{number}").into());
            }
            Event::InlineHtml(html) if html.starts_with("<br") => b.push("\n", false),
            Event::Html(html) | Event::InlineHtml(html) => b.push(&html, false),
            Event::SoftBreak => b.push(if keep_breaks { "\n" } else { " " }, false),
            Event::HardBreak => b.push("\n", false),
            Event::Rule => {
                b.above(BLOCK_GAP);
                b.emit(Row::plain(Kind::Rule, ""), BLOCK_GAP);
            }
            Event::TaskListMarker(done) => {
                if let Some(Container::Item { checked, .. }) = b.containers.last_mut() {
                    *checked = Some(done);
                }
            }
        }
    }
    b.flush(Kind::Text, 0.);
    if !note_rows.is_empty() {
        b.above(20.);
        for (index, label) in notes.iter().enumerate() {
            let Some((_, rows)) = note_rows.iter_mut().find(|(known, _)| known == label) else { continue };
            let marker = Container::Item { marker: Some(format!("{}.", index + 1).into()), checked: None, wide: false };
            let mut rows = std::mem::take(rows);
            let last = rows.len().saturating_sub(1);
            for (at, row) in rows.iter_mut().enumerate() {
                if at == last && matches!(row.kind, Kind::Text) {
                    let start = row.text.len() + 1;
                    row.text = format!("{} ↩", row.text).into();
                    row.cells = vec![0..row.text.len()];
                    row.spans.push((start..row.text.len(), Style { link: true, ..Default::default() }));
                    row.links.push((start..row.text.len(), format!("#fnref-{}", index + 1).into()));
                }
                row.anchor = (at == 0).then(|| format!("fn-{}", index + 1).into());
                row.containers.insert(0, if at == 0 { marker.clone() } else { Container::Item { marker: None, checked: None, wide: false } });
                row.gap = if index == 0 && at == 0 { 20. } else { 4. };
                row.shared = 0;
            }
            b.rows.append(&mut rows);
        }
        // Text that comes later may belong to a note, or name one.
        tail = (0, 0);
    }
    Parsed { rows: b.rows, tail }
}

fn picture(url: &str, name: &str) -> Picture {
    let name = name.trim();
    let source = match target(url) {
        Target::Web => Source::Web(url.to_owned().into()),
        // Which thread it belongs to is known when it is drawn.
        Target::File(path) => Source::File { thread: "".into(), path: path.into() },
        _ => Source::Unavailable,
    };
    Picture { source, name: if name.is_empty() { "image".into() } else { name.to_owned().into() }, size: None, pending: false }
}

/// Reserve one em for a chip icon without breaking the link across two text layouts.
pub const CHIP_SPACE: &str = "\u{2003}";

/// Mentions and files are drawn as chips.
fn chip(spans: &mut [(Range<usize>, Style)], links: &[(Range<usize>, SharedString)]) {
    for (range, _) in links.iter().filter(|(_, url)| matches!(target(url), Target::Chip | Target::File(_) | Target::Thread(_))) {
        spans.iter_mut().filter(|(span, _)| range.start <= span.start && span.end <= range.end).for_each(|(_, style)| style.chip = true);
    }
}

impl Code {
    pub fn wrapped(&self, cx: &gpui_kit::App) -> bool {
        self.wraps.get().unwrap_or_else(|| crate::preferences::word_wrap(cx))
    }

    pub fn new(language: SharedString, text: SharedString) -> Self {
        Self { language, text, styles: Default::default(), wraps: Cell::new(None), scrolled: Cell::new(0.), width: Cell::new((0., 0.)) }
    }
}

impl Builder {
    fn above(&mut self, gap: f32) {
        self.below = self.below.max(gap);
    }

    fn close_container(&mut self) {
        self.containers.pop();
        self.shared = self.shared.min(self.containers.len());
    }

    fn push(&mut self, text: &str, code: bool) {
        let start = self.text.len();
        self.text.push_str(text);
        let mut style = Style { code, ..Default::default() };
        for (tag, _) in &self.open {
            match tag {
                Tag::Strong => style.bold = true,
                Tag::Emphasis => style.italic = true,
                Tag::Strikethrough => style.strike = true,
                _ => style.link = true,
            }
        }
        if style != Style::default() && start < self.text.len() {
            match self.spans.last_mut() {
                Some((range, last)) if range.end == start && *last == style => range.end = self.text.len(),
                _ => self.spans.push((start..self.text.len(), style)),
            }
        }
    }

    /// A formula in a line, or its source when it cannot be read.
    fn formula(&mut self, tex: &str, source: &str, display: bool) {
        let formula = Formula::new(tex, source, display);
        match formula.placeholder() {
            Some(spaces) => {
                let start = self.text.len();
                self.text.push_str(&spaces);
                self.formulas.push((start..self.text.len(), formula));
            }
            None => self.push(source, true),
        }
    }

    fn formula_row(&mut self, formula: Rc<Formula>) {
        self.above(BLOCK_GAP);
        self.emit(Row::plain(Kind::Formula(formula), ""), BLOCK_GAP);
    }

    fn flush(&mut self, kind: Kind, below: f32) {
        let text = std::mem::take(&mut self.text);
        let (mut spans, mut links) = (std::mem::take(&mut self.spans), std::mem::take(&mut self.links));
        let (formulas, anchor) = (std::mem::take(&mut self.formulas), self.anchor.take());
        if text.trim().is_empty() && formulas.is_empty() {
            return;
        }
        link_urls(&text, &mut spans, &mut links);
        let tight = !self.paragraph && !self.lists.is_empty() && self.rows.len() > self.list_start;
        chip(&mut spans, &links);
        let text = text.trim_end_matches([' ', '\n', '\t', '\r']).to_owned();
        spans.retain_mut(|(range, _)| clip(range, text.len()));
        links.retain_mut(|(range, _)| clip(range, text.len()));
        self.emit(Row { spans, links, formulas, anchor, tight, ..Row::plain(kind, text) }, below);
    }

    fn emit(&mut self, mut row: Row, below: f32) {
        row.gap = self.below;
        row.shared = self.shared.min(self.containers.len());
        row.containers = self.containers.clone();
        for container in &mut self.containers {
            if let Container::Item { marker, checked, .. } = container {
                *marker = None;
                *checked = None;
            }
        }
        self.shared = self.containers.len();
        self.below = below;
        self.rows.push(row);
    }

    fn code(&mut self, language: SharedString, text: SharedString) {
        let is_long = text.lines().any(|line| line.len() > LONG_LINE);
        let code = Rc::new(Code::new(if is_long { "text".into() } else { language }, text));
        let ranges = chunks(&code.text);
        let count = ranges.len();
        for (index, range) in ranges.into_iter().enumerate() {
            let last = index + 1 == count;
            let kind = Kind::Code { code: code.clone(), start: range.start, first: index == 0, last };
            let part = &code.text[range];
            let shown = if is_long { part.split('\n').map(cut).collect::<Vec<Cow<str>>>().join("\n") } else { part.to_owned() };
            self.emit(Row { tight: index > 0, ..Row::plain(kind, shown) }, if last { BLOCK_GAP } else { 0. });
        }
    }

    fn table(&mut self, rows: Vec<Vec<Builder>>, aligns: &[Alignment]) {
        let widths = (0..aligns.len())
            .map(|column| {
                let longest = rows.iter().filter_map(|row| row.get(column)).map(|cell| cell.text.chars().count()).max();
                // Roughly the text's width at 14px, capped like the web's 24rem.
                (longest.unwrap_or(0) as f32 * 7.4).clamp(24., 384.)
            })
            .collect();
        let words = (0..aligns.len())
            .map(|column| {
                let cells = rows.iter().filter_map(|row| row.get(column));
                let longest = cells.flat_map(|cell| cell.text.split_whitespace()).map(|word| word.chars().count()).max();
                (longest.unwrap_or(0) as f32 * 8.6).clamp(12., 180.)
            })
            .collect();
        let columns = Rc::new(Columns { widths, words, right: aligns.iter().map(|align| *align == Alignment::Right).collect() });
        let count = rows.len();
        for (index, cells) in rows.into_iter().enumerate() {
            let mut row = Row::plain(Kind::Table { columns: columns.clone(), header: index == 0 }, "");
            let mut text = String::new();
            row.cells.clear();
            for mut cell in cells {
                if !row.cells.is_empty() {
                    text.push('\t');
                }
                let at = text.len();
                link_urls(&cell.text, &mut cell.spans, &mut cell.links);
                chip(&mut cell.spans, &cell.links);
                row.formulas.extend(cell.formulas.into_iter().map(|(range, formula)| (range.start + at..range.end + at, formula)));
                text.push_str(&cell.text);
                row.cells.push(at..text.len());
                row.spans.extend(cell.spans.into_iter().map(|(range, style)| (range.start + at..range.end + at, style)));
                row.links.extend(cell.links.into_iter().map(|(range, url)| (range.start + at..range.end + at, url)));
            }
            row.text = text.into();
            row.tight = index > 0;
            self.emit(row, if index + 1 == count { BLOCK_GAP } else { 0. });
        }
    }
}

/// Links bare web addresses that are not already inside code or a link.
fn link_urls(text: &str, spans: &mut Vec<(Range<usize>, Style)>, links: &mut Vec<(Range<usize>, SharedString)>) {
    let mut from = 0;
    while let Some(at) = text[from..].find("http").map(|at| at + from) {
        let rest = &text[at..];
        let len = rest.find(|c: char| c.is_whitespace() || "<>\"`".contains(c)).unwrap_or(rest.len());
        let url = rest[..len].trim_end_matches(|c: char| ".,;:!?)'*_".contains(c));
        from = at + url.len().max(4);
        let host = url.strip_prefix("https://").or(url.strip_prefix("http://"));
        let range = at..at + url.len();
        let taken = spans.iter().any(|(span, style)| (style.code || style.link) && span.start < range.end && range.start < span.end);
        if host.is_none_or(str::is_empty) || taken {
            continue;
        }
        links.push((range.clone(), url.to_owned().into()));
        let mut split = Vec::with_capacity(spans.len() + 1);
        let mut covered = range.start;
        for (span, style) in spans.drain(..) {
            if span.end <= range.start || span.start >= range.end {
                split.push((span, style));
                continue;
            }
            if span.start < range.start {
                split.push((span.start..range.start, style));
            }
            let inside = span.start.max(range.start)..span.end.min(range.end);
            if covered < inside.start {
                split.push((covered..inside.start, Style { link: true, ..Default::default() }));
            }
            covered = inside.end;
            split.push((inside, Style { link: true, ..style }));
            if span.end > range.end {
                split.push((range.end..span.end, style));
            }
        }
        if covered < range.end {
            split.push((covered..range.end, Style { link: true, ..Default::default() }));
        }
        split.sort_by_key(|(span, _)| span.start);
        *spans = split;
    }
}

/// The part of a growing message whose meaning is settled, with markup closed that has only been opened.
/// Without this a half-received `**bold` or list marker would draw as something else for a moment.
pub fn settled(source: &str) -> String {
    let line = source.rfind('\n').map_or(0, |at| at + 1);
    let fences = source.lines().filter(|line| line.trim_start().starts_with("```")).count();
    if fences % 2 == 1 {
        // The opening line is held until its language is whole, and a closing fence until it is.
        let last = source[line..].trim_start();
        let hold = last.starts_with("```") || !last.is_empty() && last.chars().all(|c| c == '`');
        return source[..if hold { line } else { source.len() }].to_owned();
    }
    // A formula of its own is shown once it is whole.
    let opens = |mark: &str, close: &str| source.rfind(mark).filter(|at| source[..*at].trim_end_matches([' ', '\t']).ends_with(['\n']) || *at == 0).filter(|at| !source[at + mark.len()..].contains(close));
    let is_formula = source.lines().filter(|line| line.trim_start().starts_with("$$") || line.trim_end().ends_with("$$")).count() % 2 == 1;
    if let Some(at) = opens("\\[", "\\]").or_else(|| opens("$$", "$$").filter(|_| is_formula)) {
        return source[..at].to_owned();
    }
    let last = &source[line..];
    let marker = last.chars().all(|c| c.is_ascii_digit() || " \t-=*#>`|+~_:.[]xX".contains(c));
    let mut end = if marker { line } else { source.len() };
    // A table is only a table once its second line is complete.
    let block = source[..end].rfind("\n\n").map_or(0, |at| at + 2);
    if source[block..end].starts_with('|') && source[block..].matches('\n').count() < 2 {
        end = block;
    }
    let mut text = source[..end].to_owned();
    let tail = &text[text.rfind('\n').map_or(0, |at| at + 1)..];
    if let Some(at) = tail.rfind('[').filter(|at| !tail[*at..].contains(')') && (tail[*at..].contains("](") || !tail[*at..].contains(']'))) {
        let cut = text.len() - tail.len() + at;
        text.truncate(cut);
        return text;
    }
    if tail.matches('`').count() % 2 == 1 {
        match text.strip_suffix('`') {
            Some(before) => text = before.to_owned(),
            None => text.push('`'),
        }
        return text;
    }
    // Delimiters at the very end may still grow, so close what came before them instead.
    text.truncate(text.trim_end_matches(['*', '~', ' ']).len());
    let tail = &text[text.rfind('\n').map_or(0, |at| at + 1)..];
    let strong = tail.matches("**").count() % 2 == 1;
    let strike = tail.matches("~~").count() % 2 == 1;
    let singles = tail.replace("**", "\0\0");
    let mut emphasis = false;
    for (at, _) in singles.match_indices('*') {
        let before = singles[..at].chars().next_back().is_none_or(|c| !c.is_alphanumeric());
        let after = singles[at + 1..].chars().next().is_some_and(|c| !c.is_whitespace());
        emphasis = if emphasis { singles[..at].ends_with(char::is_whitespace) } else { before && after };
    }
    for (open, mark) in [(emphasis, "*"), (strong, "**"), (strike, "~~")] {
        if open {
            text.push_str(mark);
        }
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_link_to_an_html_file_leads_to_its_page() {
        let leads = |url: &str| page(url);
        assert_eq!(leads("out/My%20report.html#part").as_deref(), Some("out/My report.html"));
        assert_eq!(leads("file:///C:/work/a.htm").as_deref(), Some("C:/work/a.htm"));
        assert_eq!(leads("/home/me/a.HTML").as_deref(), Some("/home/me/a.HTML"));
        for other in ["a.html#L10", "a.html:10", "a.md", "https://one.com/a.html", "javascript:a.html", "#a.html"] {
            assert_eq!(leads(other), None, "{other}");
        }
    }
}
