//! Where everything in the document is drawn. Each block is laid out by itself and kept until it changes.
use super::{doc::*, inline::*};
use crate::markdown::Code;
use gpui_kit::*;
use std::{ops::Range, rc::Rc};
use unicode_segmentation::UnicodeSegmentation as _;

const TEXT: Pixels = px(14.);
const LINE: Pixels = px(22.75);
const CODE_TEXT: Pixels = px(13.);
const CODE_LINE: Pixels = px(19.5);
const GAP: Pixels = px(10.4);
/// From the top of a code card to its first line, and from its last line to its bottom.
const CODE_TOP: Pixels = px(38.);
const CODE_BOTTOM: Pixels = px(9.);
pub const CODE_SIDE: Pixels = px(13.);
pub const CHECKBOX: Pixels = px(15.2);

#[derive(Clone, PartialEq)]
pub struct Look {
    /// Of the sizes here, which are for the default prompt font size.
    pub scale: f32,
    pub width: Pixels,
    pub sans: SharedString,
    pub mono: SharedString,
    pub text: Hsla,
    pub muted: Hsla,
    pub chip: Hsla,
}

/// A stretch of one line of source that is drawn in one style.
#[derive(Clone, PartialEq)]
struct Span {
    range: Range<usize>,
    marks: Marks,
    /// A delimiter that is shown because the caret is beside it.
    marker: bool,
    chip: Option<Rc<Chip>>,
    color: Option<Hsla>,
}

pub struct Piece {
    pub range: Range<usize>,
    pub x: Pixels,
    pub width: Pixels,
    pub pad: Pixels,
    pub shape: ShapedLine,
    pub chip: Option<Rc<Chip>>,
    pub code: bool,
}

struct Line {
    range: Range<usize>,
    pieces: Vec<Piece>,
    width: Pixels,
}

/// A line of the source and the lines it wraps to.
struct Hard {
    text: String,
    spans: Vec<Span>,
    lines: Vec<Line>,
}

/// One drawn line.
pub struct Row {
    hard: Rc<Hard>,
    index: usize,
    /// Where the source line starts in the block's text.
    base: usize,
    /// Relative to the block.
    pub top: Pixels,
}

impl Row {
    fn line(&self) -> &Line {
        &self.hard.lines[self.index]
    }

    pub fn range(&self) -> Range<usize> {
        let line = &self.line().range;
        self.base + line.start..self.base + line.end
    }

    pub fn pieces(&self) -> &[Piece] {
        &self.line().pieces
    }

    pub fn width(&self) -> Pixels {
        self.line().width
    }

    /// Whether the source line goes on in the next row.
    pub fn wraps(&self) -> bool {
        self.index + 1 < self.hard.lines.len()
    }

    pub fn x(&self, at: usize) -> Pixels {
        let at = at - self.base;
        match self.pieces().iter().find(|piece| at < piece.range.end) {
            None => self.width(),
            Some(piece) if at <= piece.range.start => piece.x,
            Some(piece) if piece.chip.is_some() => piece.x + piece.width,
            Some(piece) => piece.x + piece.pad + piece.shape.x_for_index(at - piece.range.start),
        }
    }

    /// The place nearest to `x`, always between characters.
    fn at(&self, x: Pixels) -> usize {
        let text = &self.hard.text;
        let mut best = (self.line().range.start, px(f32::MAX));
        let Some(piece) = self.pieces().iter().find(|piece| x < piece.x + piece.width).or(self.pieces().last()) else { return self.base + best.0 };
        for at in text[piece.range.clone()].grapheme_indices(true).map(|(at, _)| piece.range.start + at).chain([piece.range.end]) {
            let away = (self.x(self.base + at) - x).abs();
            if away < best.1 {
                best = (at, away);
            }
        }
        self.base + best.0
    }
}

/// What is drawn beside or around a block's text.
#[derive(Clone, PartialEq)]
pub enum Frame {
    None,
    Bullet { level: usize },
    Number(SharedString),
    Task { checked: bool },
    Quote,
    Card { language: SharedString },
    Rule,
}

pub struct Laid {
    block: Rc<Block>,
    pub left: Pixels,
    pub frame: Frame,
    pub rows: Vec<Row>,
    pub line_height: Pixels,
    pub size: Pixels,
    pub height: Pixels,
    pub colors: Rc<[(Range<usize>, Hsla)]>,
}

pub struct Placed {
    pub top: Pixels,
    pub laid: Rc<Laid>,
    /// The colours are for an older version of the code.
    stale: bool,
}

/// A row by its block and its place in it.
pub type At = (usize, usize);

#[derive(Default)]
pub struct Layout {
    look: Option<Look>,
    pub blocks: Vec<Placed>,
    pub height: Pixels,
    /// Counts the times code was laid out that has no colours of its own yet.
    pub changes: usize,
}

fn font(look: &Look, mono: bool, marks: Marks, weight: FontWeight) -> Font {
    Font {
        family: if mono { look.mono.clone() } else { look.sans.clone() },
        weight: if marks & BOLD != 0 { FontWeight::SEMIBOLD } else { weight },
        style: if marks & ITALIC != 0 { FontStyle::Italic } else { FontStyle::Normal },
        ..Default::default()
    }
}

pub fn shape(text: &str, font: Font, size: Pixels, color: Hsla, strike: bool, window: &Window) -> ShapedLine {
    let run = TextRun { len: text.len(), font, color, background_color: None, underline: None, strikethrough: strike.then_some(StrikethroughStyle { thickness: px(1.), color: None }) };
    window.text_system().shape_line(text.to_owned().into(), size, &[run], None)
}

fn code(kind: &Kind) -> bool {
    matches!(kind, Kind::Code { .. })
}

/// The styles of a block's text, with the source that is shown taken apart.
fn spans(block: &Block, colors: &[(Range<usize>, Hsla)]) -> Vec<Span> {
    if code(&block.kind) {
        let (mut out, mut at) = (vec![], 0);
        let mut push = |range: Range<usize>, color: Option<Hsla>| {
            if !range.is_empty() {
                out.push(Span { range, marks: CODE, marker: false, chip: None, color });
            }
        };
        for (range, color) in colors {
            push(at..range.start, None);
            push(range.clone(), Some(*color));
            at = range.end;
        }
        push(at..block.inline.len(), None);
        return out;
    }
    let mut out: Vec<Span> = vec![];
    let mut source: Option<(usize, Inline)> = None;
    let finish = |source: &mut Option<(usize, Inline)>, out: &mut Vec<Span>| {
        let Some((from, inline)) = source.take() else { return };
        for (range, marks) in unit_runs(&units(&inline.text)) {
            let part = inline.slice(range.clone());
            for (within, run) in part.spans() {
                let start = from + range.start + within.start;
                out.push(Span { range: start..start + within.len(), marks: marks.unwrap_or(0) | run.marks & !SOURCE, marker: marks.is_none(), chip: run.chip.clone(), color: None });
            }
        }
    };
    for (range, run) in block.inline.spans() {
        if run.marks & SOURCE != 0 {
            source.get_or_insert_with(|| (range.start, Inline::default())).1.push(&block.inline.text[range], run.clone());
        } else {
            finish(&mut source, &mut out);
            out.push(Span { range, marks: run.marks, marker: false, chip: run.chip.clone(), color: None });
        }
    }
    finish(&mut source, &mut out);
    out
}

struct Shaper<'a> {
    look: &'a Look,
    window: &'a Window,
    size: Pixels,
    weight: FontWeight,
    color: Hsla,
    /// A code card, whose text needs no background of its own.
    card: bool,
    width: Pixels,
}

impl Shaper<'_> {
    fn piece(&self, text: &str, span: &Span, range: Range<usize>, x: Pixels) -> Piece {
        let mono = span.marks & CODE != 0;
        let part = &text[range.clone()];
        if let Some(chip) = &span.chip {
            let shape = shape(chip.name(), font(self.look, false, span.marks, FontWeight::MEDIUM), self.size, self.look.chip, span.marks & STRIKE != 0, self.window);
            let pad = self.size * 1.2;
            let pencil = if chip.is_quote() { pad } else { px(0.) };
            return Piece { range, x, width: shape.width() + pad + pencil, pad, shape, chip: Some(chip.clone()), code: false };
        }
        let size = if mono && !self.card { self.size * 0.92 } else { self.size };
        let color = if span.marker { self.look.muted.opacity(0.75) } else { span.color.unwrap_or(self.color) };
        let weight = if span.marker { FontWeight::NORMAL } else { self.weight };
        if part == "\t" {
            let shape = shape("    ", font(self.look, mono, 0, weight), size, color, false, self.window);
            return Piece { range, x, width: shape.width(), pad: px(0.), shape, chip: None, code: mono && !self.card };
        }
        let inline_code = mono && !self.card;
        let pad = |edge: bool| if inline_code && edge { size * 0.25 } else { px(0.) };
        let (before, after) = (pad(range.start == span.range.start), pad(range.end == span.range.end));
        let shape = shape(part, font(self.look, mono, span.marks, weight), size, color, span.marks & STRIKE != 0, self.window);
        Piece { x, width: before + shape.width() + after, pad: before, shape, chip: None, code: inline_code, range }
    }

    fn hard(&self, text: String, spans: Vec<Span>) -> Hard {
        let mut all: Vec<Piece> = vec![];
        // Where each byte starts, to find the breaks.
        let mut xs = vec![px(0.); text.len() + 1];
        let mut x = px(0.);
        for span in &spans {
            let piece = self.piece(&text, span, span.range.clone(), x);
            for index in piece.range.clone() {
                xs[index] = x;
            }
            if piece.chip.is_none() && piece.shape.len() == piece.range.len() {
                for run in &piece.shape.runs {
                    for glyph in run.glyphs.iter().filter(|glyph| glyph.index > 0) {
                        xs[piece.range.start + glyph.index] = x + piece.pad + glyph.position.x;
                    }
                }
                for index in piece.range.start + 1..piece.range.end {
                    xs[index] = xs[index].max(xs[index - 1]);
                }
            }
            x += piece.width;
            all.push(piece);
        }
        xs[text.len()] = x;
        if x <= self.width {
            return Hard { lines: vec![Line { range: 0..text.len(), pieces: all, width: x }], text, spans };
        }
        let lines = self.wrap(&text, &xs).into_iter().map(|range| {
            let (mut pieces, mut x) = (vec![], px(0.));
            for span in &spans {
                let part = span.range.start.max(range.start)..span.range.end.min(range.end);
                if part.start < part.end {
                    let piece = self.piece(&text, span, part, x);
                    x += piece.width;
                    pieces.push(piece);
                }
            }
            Line { range, pieces, width: x }
        });
        Hard { lines: lines.collect(), text, spans }
    }

    fn wrap(&self, text: &str, xs: &[Pixels]) -> Vec<Range<usize>> {
        let (mut lines, mut start, mut last) = (vec![], 0, None);
        let fits = |start: usize, end: usize| {
            let end = start + text[start..end].trim_end_matches([' ', '\t']).len();
            xs[end] - xs[start] <= self.width
        };
        for (at, _) in unicode_linebreak::linebreaks(text) {
            while !fits(start, at) {
                let cut = match last.take() {
                    Some(cut) => cut,
                    // A word wider than the box breaks anywhere.
                    None => {
                        let mut ends = text[start..at].grapheme_indices(true).map(|(from, grapheme)| start + from + grapheme.len());
                        let first = ends.next().unwrap_or(at);
                        let cut = ends.take_while(|end| fits(start, *end)).last().unwrap_or(first);
                        if cut >= at {
                            break;
                        }
                        cut
                    }
                };
                lines.push(start..cut);
                start = cut;
            }
            last = Some(at).filter(|at| *at > start);
        }
        if start < text.len() || lines.is_empty() {
            lines.push(start..text.len());
        }
        lines
    }
}

fn text_size(kind: &Kind, scale: f32) -> (Pixels, Pixels) {
    let (size, line_height) = match kind {
        Kind::Heading { level, .. } => {
            let size = px([20., 18., 16., 14., 14., 14.][(level - 1).min(5)]);
            (size, size * 1.3)
        }
        Kind::Code { .. } => (CODE_TEXT, CODE_LINE),
        _ => (TEXT, LINE),
    };
    (size * scale, line_height * scale)
}

fn lay(block: &Rc<Block>, left: Pixels, frame: Frame, colors: Rc<[(Range<usize>, Hsla)]>, old: Option<&Laid>, look: &Look, window: &Window) -> Laid {
    let (size, line_height) = text_size(&block.kind, look.scale);
    let card = code(&block.kind);
    let shaper = Shaper {
        look,
        window,
        size,
        weight: if matches!(block.kind, Kind::Heading { .. }) { FontWeight::SEMIBOLD } else { FontWeight::NORMAL },
        color: if matches!(block.kind, Kind::Heading { level: 6, .. }) { look.muted } else { look.text },
        card,
        width: (look.width - left - if card { CODE_SIDE } else { px(0.) }).max(px(40.)),
    };
    let text = &block.inline.text;
    let spans = spans(block, &colors);
    // The lines before and after an edit keep their layout.
    let mut kept: Vec<Rc<Hard>> = vec![];
    for row in old.filter(|old| old.left == left && old.size == size && code(&old.block.kind) == card && matches!(old.block.kind, Kind::Heading { .. }) == matches!(block.kind, Kind::Heading { .. })).map_or(&[][..], |old| &old.rows) {
        if row.index == 0 {
            kept.push(row.hard.clone());
        }
    }
    let count = text.split('\n').count();
    let (mut rows, mut base, mut first) = (vec![], 0, 0);
    let mut top = if card { CODE_TOP } else { px(0.) };
    for (number, line) in text.split('\n').enumerate() {
        while spans.get(first).is_some_and(|span| span.range.end <= base) {
            first += 1;
        }
        let end = base + line.len();
        let mut own: Vec<Span> = vec![];
        for span in spans[first..].iter().take_while(|span| span.range.start < end) {
            let mut from = span.range.start.max(base) - base;
            let to = span.range.end.min(end) - base;
            for (tab, _) in line[from..to].match_indices('\t') {
                let tab = span.range.start.max(base) - base + tab;
                own.push(Span { range: from..tab, ..span.clone() });
                own.push(Span { range: tab..tab + 1, ..span.clone() });
                from = tab + 1;
            }
            own.push(Span { range: from..to, ..span.clone() });
        }
        own.retain(|span| !span.range.is_empty());
        let same = |hard: &&Rc<Hard>| hard.text == line && hard.spans == own;
        let from_end = (kept.len() + number).checked_sub(count);
        let hard = kept.get(number).filter(same).or_else(|| kept.get(from_end?).filter(same)).cloned();
        let hard = hard.unwrap_or_else(|| Rc::new(shaper.hard(line.to_owned(), own)));
        for index in 0..hard.lines.len() {
            rows.push(Row { hard: hard.clone(), index, base, top });
            top += line_height;
        }
        base = end + 1;
    }
    let height = if block.is_rule() { px(1.) } else if card { top + CODE_BOTTOM } else { top };
    Laid { block: block.clone(), left, frame, rows, line_height, size, height, colors }
}

/// Colours for code that has just been edited, until its own are ready.
fn moved(colors: &[(Range<usize>, Hsla)], old: &str, new: &str) -> Rc<[(Range<usize>, Hsla)]> {
    let same = |pairs: &mut dyn Iterator<Item = (u8, u8)>| pairs.take_while(|(a, b)| a == b).count();
    let mut start = same(&mut old.bytes().zip(new.bytes()));
    while !new.is_char_boundary(start) || !old.is_char_boundary(start) {
        start -= 1;
    }
    let mut end = same(&mut old.bytes().rev().zip(new.bytes().rev())).min(old.len().min(new.len()) - start);
    while !new.is_char_boundary(new.len() - end) || !old.is_char_boundary(old.len() - end) {
        end -= 1;
    }
    let shift = |at: usize| at + new.len() - old.len();
    let before = colors.iter().filter(|(range, _)| range.start < start).map(|(range, color)| (range.start..range.end.min(start), *color));
    let after = colors.iter().filter(|(range, _)| range.end > old.len() - end && range.end > start).map(|(range, color)| (shift(range.start.max(old.len() - end)).max(start)..shift(range.end), *color));
    before.chain(after).filter(|(range, _)| !range.is_empty()).collect()
}

/// How far in a block starts and what stands beside it, from the lists around it.
fn frames(blocks: &Blocks, look: &Look, window: &Window) -> Vec<(Pixels, Frame)> {
    let digit = |count: f32| shape("0", font(look, false, 0, FontWeight::NORMAL), TEXT * look.scale, look.text, false, window).width() * count;
    struct List {
        text: Pixels,
        ordered: bool,
        task: bool,
    }
    let mut lists: Vec<List> = vec![];
    let mut out = Vec::with_capacity(blocks.len());
    for (index, block) in blocks.iter().enumerate() {
        let Kind::Item(item) = &block.kind else {
            lists.clear();
            out.push(match &block.kind {
                Kind::Quote { .. } => (px(14.8), Frame::Quote),
                Kind::Code { language, .. } => (CODE_SIDE, Frame::Card { language: language.clone().into() }),
                Kind::Rule { .. } => (px(0.), Frame::Rule),
                _ => (px(0.), Frame::None),
            });
            continue;
        };
        let starts = lists.len() <= item.depth || !blocks[..index].iter().rev().map_while(|block| block.item()).find(|above| above.depth <= item.depth).is_some_and(|above| above.depth == item.depth && above.same_list(item));
        if starts {
            lists.truncate(item.depth);
            let outer = lists.last().map_or(px(0.), |list| list.text);
            let indent = if item.is_task() {
                let nested = lists.iter().any(|list| list.task);
                CHECKBOX + px(8.) + if nested { px(22.) } else { px(0.) }
            } else if item.number().is_some() {
                let widest = blocks[index..].iter().map_while(|block| block.item()).take_while(|next| next.depth >= item.depth).filter(|next| next.depth == item.depth).map_while(|next| next.number()).map(str::len).max().unwrap_or(2);
                digit(widest.max(2) as f32 + 1.).max(px(20.))
            } else {
                px(20.)
            };
            lists.push(List { text: outer + indent, ordered: item.number().is_some(), task: item.is_task() });
        }
        lists.truncate(item.depth + 1);
        let frame = match (&item.marker, item.number()) {
            (Marker::Task { checked, .. }, _) => Frame::Task { checked: *checked },
            (_, Some(number)) => Frame::Number(number.to_owned().into()),
            _ => Frame::Bullet { level: lists.iter().filter(|list| !list.ordered).count().min(3) - 1 },
        };
        out.push((lists.last().map_or(px(0.), |list| list.text), frame));
    }
    out
}

fn list_gap(item: &Item) -> Pixels {
    if item.is_task() { px(0.) } else { GAP }
}

/// The white space between two blocks, where the larger margin wins.
fn space(above: &Block, below: &Block) -> Pixels {
    match (&above.kind, &below.kind) {
        (Kind::Item(above), Kind::Item(below)) if above.depth != below.depth => list_gap(if above.depth > below.depth { above } else { below }),
        (Kind::Item(above), Kind::Item(below)) if above.same_list(below) => px(0.),
        (Kind::Quote { .. }, Kind::Quote { .. }) => px(0.),
        (above, below) => {
            let margin = |kind: &Kind, before: bool| match kind {
                Kind::Paragraph => px(0.),
                Kind::Heading { .. } => if before { px(20.) } else { px(8.) },
                Kind::Item(item) => list_gap(item),
                _ => GAP,
            };
            margin(above, false).max(margin(below, true))
        }
    }
}

impl Layout {
    pub fn update(&mut self, blocks: &Blocks, look: Look, window: &Window) {
        if self.look.as_ref() != Some(&look) {
            self.blocks.clear();
        }
        let old = std::mem::take(&mut self.blocks);
        let is = |old: Option<&Placed>, block: &Rc<Block>| old.is_some_and(|old| Rc::ptr_eq(&old.laid.block, block) || old.laid.block == *block);
        let start = blocks.iter().enumerate().take_while(|(index, block)| is(old.get(*index), block)).count();
        let shift = old.len() as isize - blocks.len() as isize;
        let below = |index: usize| index.checked_add_signed(shift).filter(|at| *at >= start);
        let end = (start..blocks.len()).rev().take_while(|index| below(*index).is_some_and(|at| is(old.get(at), &blocks[*index]))).count();
        let (mut top, mut above): (Pixels, Option<&Block>) = (px(0.), None);
        for (index, (left, frame)) in frames(blocks, &look, window).into_iter().enumerate() {
            let block = &blocks[index];
            top += above.map_or(px(0.), |above| space(above, block));
            let before = if index < start { old.get(index) } else if index >= blocks.len() - end { below(index).and_then(|at| old.get(at)) } else { old.get(index) };
            let same = index < start || index >= blocks.len() - end;
            let placed = match before {
                Some(old) if same && old.laid.left == left && old.laid.frame == frame => Placed { top, laid: old.laid.clone(), stale: old.stale },
                Some(old) if code(&block.kind) && code(&old.laid.block.kind) => {
                    let colors = moved(&old.laid.colors, &old.laid.block.inline.text, &block.inline.text);
                    Placed { top, laid: Rc::new(lay(block, left, frame, colors, Some(&old.laid), &look, window)), stale: true }
                }
                old => Placed { top, laid: Rc::new(lay(block, left, frame, Rc::from([]), old.map(|old| &*old.laid), &look, window)), stale: code(&block.kind) },
            };
            top += placed.laid.height;
            self.changes += (placed.stale && !same) as usize;
            above = Some(block);
            self.blocks.push(placed);
        }
        self.height = top;
        self.look = Some(look);
    }

    /// Code whose colours have to be worked out.
    pub fn uncolored(&self) -> Vec<Code> {
        let code = |placed: &Placed| match &placed.laid.block.kind {
            Kind::Code { language, .. } if placed.stale => {
                let name = language.split_whitespace().next().unwrap_or("").to_lowercase();
                Some(Code::new(name.into(), placed.laid.block.inline.text.clone().into()))
            }
            _ => None,
        };
        self.blocks.iter().filter_map(code).collect()
    }

    pub fn color(&mut self, text: &str, colors: Rc<[(Range<usize>, Hsla)]>, window: &Window) {
        let Some(look) = &self.look else { return };
        for placed in self.blocks.iter_mut().filter(|placed| placed.stale && placed.laid.block.inline.text == text) {
            let old = &placed.laid;
            placed.laid = Rc::new(lay(&old.block, old.left, old.frame.clone(), colors.clone(), Some(old), look, window));
            placed.stale = false;
        }
    }

    pub fn chip_color(&self) -> Hsla {
        self.look.as_ref().map_or(transparent_black(), |look| look.chip)
    }

    pub fn row(&self, (block, row): At) -> &Row {
        &self.blocks[block].laid.rows[row]
    }

    fn row_top(&self, at: At) -> Pixels {
        self.blocks[at.0].top + self.row(at).top
    }

    /// The row that holds a place. Between two rows of one line, `upstream` means the end of the first.
    pub fn find(&self, pos: Pos, upstream: bool) -> At {
        let rows = &self.blocks[pos.block].laid.rows;
        let index = rows.partition_point(|row| row.range().start <= pos.at).max(1) - 1;
        let back = upstream && rows[index].index > 0 && rows[index].range().start == pos.at;
        (pos.block, index - back as usize)
    }

    pub fn caret(&self, pos: Pos, upstream: bool) -> Bounds<Pixels> {
        let at = self.find(pos, upstream);
        let laid = &self.blocks[at.0].laid;
        Bounds::new(point(laid.left + self.row(at).x(pos.at).min(self.look.as_ref().map_or(px(0.), |look| look.width) - laid.left), self.row_top(at)), size(px(1.), laid.line_height))
    }

    /// Where `x` falls in a row, and whether that is the end of a row its line wraps after.
    pub fn in_row(&self, at: At, x: Pixels) -> (Pos, bool) {
        let row = self.row(at);
        let mut place = row.at(x - self.blocks[at.0].laid.left);
        let range = row.range();
        let wrapped = row.wraps() && place == range.end;
        if wrapped && row.hard.text[..place - row.base].ends_with(' ') {
            // White space at a wrap hangs past the edge; the caret stays before it.
            place -= 1;
        }
        (Pos { block: at.0, at: place }, wrapped && place == range.end)
    }

    /// The quote at a point, and whether that is on its pencil.
    pub fn quote_at(&self, at: Point<Pixels>) -> Option<(Rc<Chip>, bool)> {
        let placed = self.blocks.iter().rfind(|placed| placed.top <= at.y)?;
        let row = placed.laid.rows.iter().rfind(|row| placed.top + row.top <= at.y).filter(|row| at.y < placed.top + row.top + placed.laid.line_height)?;
        let x = at.x - placed.laid.left;
        let piece = row.pieces().iter().find(|piece| piece.x <= x && x < piece.x + piece.width)?;
        let chip = piece.chip.clone().filter(|chip| chip.is_quote())?;
        Some((chip, x >= piece.x + piece.width - piece.pad))
    }

    pub fn hit(&self, at: Point<Pixels>) -> (Pos, bool) {
        let mut block = self.blocks.partition_point(|placed| placed.top <= at.y).max(1) - 1;
        if let Some(below) = self.blocks.get(block + 1) {
            let above = &self.blocks[block];
            if at.y - above.top - above.laid.height > below.top - at.y {
                block += 1;
            }
        }
        let placed = &self.blocks[block];
        let row = placed.laid.rows.partition_point(|row| placed.top + row.top <= at.y).max(1) - 1;
        self.in_row((block, row), at.x)
    }

    /// The row above or below.
    pub fn beside(&self, (block, row): At, down: bool) -> Option<At> {
        if down {
            if row + 1 < self.blocks[block].laid.rows.len() { Some((block, row + 1)) } else { (block + 1 < self.blocks.len()).then_some((block + 1, 0)) }
        } else if row > 0 {
            Some((block, row - 1))
        } else {
            block.checked_sub(1).map(|block| (block, self.blocks[block].laid.rows.len() - 1))
        }
    }

    /// The parts of the rows between two places, for the selection and for a composition.
    pub fn areas(&self, start: Pos, end: Pos, line_ends: bool) -> Vec<Bounds<Pixels>> {
        let mut out = vec![];
        let mut at = self.find(start, false);
        loop {
            let (placed, row) = (&self.blocks[at.0], self.row(at));
            let range = row.range();
            let from = if at.0 == start.block { start.at.clamp(range.start, range.end) } else { range.start };
            let last = at.0 == end.block && end.at <= range.end;
            let to = if last { end.at } else { range.end };
            let (left, mut right) = (row.x(from), row.x(to));
            if line_ends && !last && !row.wraps() {
                right += px(4.);
            }
            if right > left {
                out.push(Bounds::new(point(placed.laid.left + left, placed.top + row.top), size(right - left, placed.laid.line_height)));
            }
            match self.beside(at, true) {
                Some(next) if !last => at = next,
                _ => return out,
            }
        }
    }
}
