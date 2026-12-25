//! The message field: keys, pointer, input methods and what a screen reader gets.
use super::{doc::*, draft::*, inline::*, layout::*};
use gpui_kit::{
    accesskit::{ActionData, NodeId},
    component::{ActiveTheme as _, scroll::ScrollbarHandle},
    *,
};
use std::{cell::RefCell, collections::HashMap, ops::Range, rc::Rc, time::{Duration, Instant}};

pub const PLACEHOLDER: &str = "Ask anything. @ files, $ skills, / commands";
pub const PADDING: Pixels = px(4.);
const MIN_HEIGHT: Pixels = px(54.);
const MAX_HEIGHT: Pixels = px(208.);
const BLINK: Duration = Duration::from_millis(500);
/// The caret stops blinking after this long without a key, so that nothing is drawn any more.
const REST: Duration = Duration::from_secs(15);

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Motion {
    Left,
    Right,
    WordLeft,
    WordRight,
    Up,
    Down,
    PageUp,
    PageDown,
    Home,
    End,
    Top,
    Bottom,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Key {
    Move(Motion, bool),
    Backspace,
    Delete,
    BackspaceTo(Motion),
    DeleteTo(Motion),
    Enter,
    /// Ctrl with Enter, where no command takes it.
    Send,
    Newline,
    Tab,
    BackTab,
    Undo,
    Redo,
    Style(Marks),
    SelectAll,
    Copy,
    Cut,
    Paste,
    PasteAsText,
    Escape,
}

#[derive(Action, Clone, Debug, PartialEq)]
#[action(namespace = composer, no_json)]
pub struct Press(pub Key);

#[derive(Action, Clone, Debug, PartialEq)]
#[action(namespace = composer, no_json)]
pub struct Language(pub usize, pub SharedString);

pub fn init(cx: &mut App) {
    let bind = |keys: &'static str, key: Key| KeyBinding::new(keys, Press(key), Some("MessageBox"));
    let mut bindings = vec![
        bind("enter", Key::Enter),
        bind("ctrl-enter", Key::Send),
        bind("shift-enter", Key::Newline),
        bind("tab", Key::Tab),
        bind("shift-tab", Key::BackTab),
        bind("escape", Key::Escape),
        bind("backspace", Key::Backspace),
        bind("shift-backspace", Key::Backspace),
        bind("delete", Key::Delete),
        bind("ctrl-backspace", Key::BackspaceTo(Motion::WordLeft)),
        bind("ctrl-delete", Key::DeleteTo(Motion::WordRight)),
        bind("ctrl-z", Key::Undo),
        bind("ctrl-shift-z", Key::Redo),
        // The sidebar's shortcut leaves the key to this while text is selected.
        bind("ctrl-b", Key::Style(BOLD)),
        bind("ctrl-i", Key::Style(ITALIC)),
        bind("ctrl-e", Key::Style(CODE)),
        bind("ctrl-shift-s", Key::Style(STRIKE)),
        bind("ctrl-a", Key::SelectAll),
        bind("ctrl-c", Key::Copy),
        bind("ctrl-x", Key::Cut),
        bind("ctrl-v", Key::Paste),
        bind("ctrl-shift-v", Key::PasteAsText),
    ];
    // Each key moves the caret, and selects with Shift.
    macro_rules! moves {
        ($($keys:literal $motion:ident),*) => {
            bindings.extend([$(bind($keys, Key::Move(Motion::$motion, false)), bind(concat!("shift-", $keys), Key::Move(Motion::$motion, true))),*])
        };
    }
    moves!("left" Left, "right" Right, "up" Up, "down" Down, "home" Home, "end" End, "pageup" PageUp, "pagedown" PageDown);
    moves!("ctrl-left" WordLeft, "ctrl-right" WordRight, "ctrl-home" Top, "ctrl-end" Bottom);
    bindings.extend([bind("ctrl-y", Key::Redo), bind("ctrl-insert", Key::Copy), bind("shift-insert", Key::Paste), bind("shift-delete", Key::Cut)]);
    cx.bind_keys(bindings);
}

pub enum Event {
    /// The text or the caret changed.
    Changed,
    Send,
    /// A quote was clicked: its Markdown, and whether on its pencil.
    Quote(String, bool),
    Blur,
}

/// What a drag selects by, and the part the press selected.
struct Drag {
    count: usize,
    from: (Pos, Pos),
    /// The quote that was pressed, while nothing is selected from there.
    quote: Option<(String, bool)>,
    moved: Task<()>,
}

/// The scroll position, shared with the scrollbar.
#[derive(Clone, Default)]
pub struct Scroll(Rc<RefCell<(Bounds<Pixels>, Pixels, Pixels)>>);

impl Scroll {
    fn top(&self) -> Pixels {
        self.0.borrow().1
    }

    fn set(&self, bounds: Bounds<Pixels>, content: Pixels, top: Pixels) {
        *self.0.borrow_mut() = (bounds, top.min(content - bounds.size.height).max(px(0.)), content);
    }
}

impl ScrollbarHandle for Scroll {
    fn viewport_bounds(&self) -> Bounds<Pixels> {
        self.0.borrow().0
    }

    fn offset(&self) -> Point<Pixels> {
        point(px(0.), -self.top())
    }

    fn set_offset(&self, offset: Point<Pixels>) {
        let (bounds, _, content) = *self.0.borrow();
        self.set(bounds, content, -offset.y);
    }

    fn content_size(&self) -> Size<Pixels> {
        let (bounds, _, content) = *self.0.borrow();
        size(bounds.size.width, content)
    }
}

/// The text runs given to a screen reader: the block and row of each, and the places between its characters.
pub type Runs = Rc<RefCell<HashMap<NodeId, (usize, Vec<usize>)>>>;

pub struct Editor {
    pub draft: Draft,
    pub focus: FocusHandle,
    pub layout: Layout,
    pub scroll: Scroll,
    pub runs: Runs,
    /// The caret is at the end of a wrapped row rather than the start of the next.
    upstream: bool,
    /// Where moving up and down aims.
    goal: Option<Pixels>,
    reveal: bool,
    drag: Option<Drag>,
    caret_on: bool,
    blink: Option<Task<()>>,
    coloring: Option<Task<()>>,
    colored: usize,
    active: bool,
    started: Instant,
    _subscriptions: [Subscription; 3],
}

impl EventEmitter<Event> for Editor {}

impl Editor {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let focus = cx.focus_handle().tab_stop(true);
        let subscriptions = [
            cx.on_focus(&focus, window, |this, _, cx| this.wake(cx)),
            cx.on_blur(&focus, window, |this, _, cx| {
                this.blink = None;
                this.draft.finish_composing();
                cx.emit(Event::Blur);
                cx.notify();
            }),
            cx.observe_window_activation(window, |this, window, cx| {
                this.active = window.is_window_active();
                if this.active && this.focus.is_focused(window) {
                    this.wake(cx);
                } else {
                    this.blink = None;
                }
                cx.notify();
            }),
        ];
        Editor {
            draft: Draft::new(""),
            focus,
            layout: Layout::default(),
            scroll: Scroll::default(),
            runs: Runs::default(),
            upstream: false,
            goal: None,
            reveal: true,
            drag: None,
            caret_on: true,
            blink: None,
            coloring: None,
            colored: 0,
            active: window.is_window_active(),
            started: cx.background_executor().now(),
            _subscriptions: subscriptions,
        }
    }

    pub fn focus(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.focus.focus(window, cx);
    }

    /// The draft as Markdown.
    #[cfg(test)]
    pub fn value(&self) -> String {
        self.draft.value()
    }

    /// The paths of the mentioned files.
    #[cfg(test)]
    pub fn tokens(&self) -> Vec<String> {
        self.draft.blocks.iter().flat_map(|block| block.inline.runs.iter().filter_map(|run| run.chip.as_ref().map(|chip| chip.path.clone()))).collect()
    }

    /// Shows another draft and returns the one that was open.
    pub fn swap(&mut self, draft: Draft, cx: &mut Context<Self>) -> Draft {
        self.draft.finish_composing();
        let old = std::mem::replace(&mut self.draft, draft);
        (self.upstream, self.goal, self.reveal, self.drag) = (false, None, true, None);
        cx.notify();
        old
    }

    fn wake(&mut self, cx: &mut Context<Self>) {
        self.caret_on = true;
        let blinks = REST.as_millis() / BLINK.as_millis();
        self.blink = Some(cx.spawn(async move |this, cx| {
            for step in 1..=blinks {
                cx.background_executor().timer(BLINK).await;
                let shown = this.update(cx, |this, cx| {
                    this.caret_on = step % 2 == 0 || step == blinks;
                    cx.notify();
                });
                if shown.is_err() {
                    return;
                }
            }
        }));
    }

    pub fn act<R>(&mut self, cx: &mut Context<Self>, change: impl FnOnce(&mut Draft) -> R) -> R {
        self.draft.now = (cx.background_executor().now() - self.started).as_millis() as u64;
        let result = change(&mut self.draft);
        (self.upstream, self.goal, self.reveal) = (false, None, true);
        self.wake(cx);
        cx.emit(Event::Changed);
        cx.notify();
        result
    }

    fn target(&mut self, motion: Motion) -> (Pos, bool) {
        let at = self.draft.selection.head;
        let text = &self.draft.blocks[at.block].inline.text;
        let back = |to: usize| if at.at > 0 { Pos { at: to, ..at } } else { at.block.checked_sub(1).map_or(at, |block| Pos { block, at: self.draft.blocks[block].inline.len() }) };
        let on = |to: usize| if at.at < text.len() { Pos { at: to, ..at } } else if at.block + 1 < self.draft.blocks.len() { Pos { block: at.block + 1, at: 0 } } else { at };
        let caret = self.layout.caret(at, self.upstream);
        let row = self.layout.find(at, self.upstream);
        match motion {
            Motion::Left => (back(previous_grapheme(text, at.at)), false),
            Motion::Right => (on(next_grapheme(text, at.at)), false),
            Motion::WordLeft => (back(previous_word(text, at.at)), false),
            Motion::WordRight => (on(next_word(text, at.at)), false),
            Motion::Home => (Pos { at: self.layout.row(row).range().start, ..at }, false),
            Motion::End => self.layout.in_row(row, px(1e6)),
            Motion::Top => (Pos { block: 0, at: 0 }, false),
            Motion::Bottom => (self.draft.end(), false),
            Motion::Up | Motion::Down => {
                let x = *self.goal.get_or_insert(caret.left());
                match self.layout.beside(row, motion == Motion::Down) {
                    Some(row) => self.layout.in_row(row, x),
                    None if motion == Motion::Down => (self.draft.end(), false),
                    None => (at, self.upstream),
                }
            }
            Motion::PageUp | Motion::PageDown => {
                let x = *self.goal.get_or_insert(caret.left());
                let page = self.scroll.viewport_bounds().size.height - caret.size.height;
                self.layout.hit(point(x, caret.center().y + if motion == Motion::PageUp { -page } else { page }))
            }
        }
    }

    fn go(&mut self, motion: Motion, select: bool, cx: &mut Context<Self>) {
        let old = self.draft.selection;
        if !select && !old.is_empty() && matches!(motion, Motion::Left | Motion::Right) {
            let to = if motion == Motion::Left { old.start() } else { old.end() };
            return self.act(cx, |draft| draft.select(Selection::caret(to)));
        }
        if !select && matches!(motion, Motion::Left | Motion::Right) && self.draft.cross_edge(motion == Motion::Right) {
            return self.act(cx, |_| ());
        }
        let (head, upstream) = self.target(motion);
        let goal = self.goal;
        let next = Selection { anchor: if select { old.anchor } else { head }, head };
        self.act(cx, |draft| if next != old { draft.select(next) });
        self.upstream = upstream && self.draft.selection == next;
        if matches!(motion, Motion::Up | Motion::Down | Motion::PageUp | Motion::PageDown) {
            self.goal = goal;
        }
    }

    pub fn press(&mut self, Press(key): &Press, window: &mut Window, cx: &mut Context<Self>) {
        match *key {
            Key::Move(motion, select) => self.go(motion, select, cx),
            Key::Backspace => self.act(cx, |draft| draft.backspace(None)),
            Key::Delete => self.act(cx, |draft| draft.delete(None)),
            Key::BackspaceTo(motion) => {
                let to = self.target(motion).0;
                let at = self.draft.selection.head;
                self.act(cx, |draft| draft.backspace(Some(if to.block == at.block { to } else { at })));
            }
            Key::DeleteTo(motion) => {
                let to = self.target(motion).0;
                let at = self.draft.selection.head;
                self.act(cx, |draft| draft.delete(Some(if to.block == at.block { to } else { at })));
            }
            Key::Enter => {
                let adds_line = crate::preferences::needs_modifier(&self.draft.value(), cx);
                if let Entered::Send = self.act(cx, |draft| draft.enter(adds_line)) {
                    cx.emit(Event::Send);
                }
            }
            Key::Send => cx.emit(Event::Send),
            Key::Newline => drop(self.act(cx, |draft| draft.enter(true))),
            Key::Tab | Key::BackTab => {
                let back = *key == Key::BackTab;
                if !self.act(cx, |draft| draft.tab(back)) {
                    if back { window.focus_prev(cx) } else { window.focus_next(cx) }
                }
            }
            Key::Undo => drop(self.act(cx, Draft::undo)),
            Key::Redo => drop(self.act(cx, Draft::redo)),
            Key::Style(mark) => self.act(cx, |draft| draft.toggle(mark)),
            Key::SelectAll => {
                self.act(cx, Draft::select_all);
                self.reveal = false;
            }
            Key::Escape => cx.propagate(),
            Key::Copy => self.copy(cx),
            Key::Cut => {
                self.copy(cx);
                self.act(cx, Draft::cut);
            }
            Key::Paste | Key::PasteAsText => {
                if let Some(text) = cx.read_from_clipboard().and_then(|item| item.text()) {
                    self.act(cx, |draft| draft.paste(&text));
                }
            }
        }
    }

    fn copy(&self, cx: &mut Context<Self>) {
        let text = self.draft.copied();
        if !text.is_empty() {
            cx.write_to_clipboard(ClipboardItem::new_string(text));
        }
    }

    // The pointer.

    fn part(&self, at: Pos, count: usize) -> (Pos, Pos) {
        let text = &self.draft.blocks[at.block].inline.text;
        let range = match count {
            1 => at.at..at.at,
            2 => word_at(text, at.at),
            _ if self.draft.blocks[at.block].is_code() => text[..at.at].rfind('\n').map_or(0, |line| line + 1)..text[at.at..].find('\n').map_or(text.len(), |line| at.at + line),
            _ => 0..text.len(),
        };
        (Pos { at: range.start, ..at }, Pos { at: range.end, ..at })
    }

    /// A place in the window as one in the document.
    fn inside(&self, at: Point<Pixels>) -> Point<Pixels> {
        let bounds = self.scroll.viewport_bounds();
        at - bounds.origin - point(PADDING, PADDING - self.scroll.top())
    }

    pub fn mouse_down(&mut self, event: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        self.focus.focus(window, cx);
        window.prevent_default();
        self.draft.finish_composing();
        let count = (event.click_count.max(1) - 1) % 3 + 1;
        let quote = self.layout.quote_at(self.inside(event.position)).filter(|_| count == 1 && !event.modifiers.shift).map(|(chip, edits)| (chip.source.clone(), edits));
        // The first click may have shown delimiters and moved the text from under the pointer.
        let (at, upstream) = if count > 1 { (self.draft.selection.start(), false) } else { self.layout.hit(self.inside(event.position)) };
        let (start, end) = self.part(at, count);
        let anchor = if event.modifiers.shift { self.draft.selection.anchor } else { start };
        self.act(cx, |draft| draft.drag(Selection { anchor, head: end }));
        (self.upstream, self.reveal) = (upstream && count == 1, false);
        self.drag = Some(Drag { count, from: if event.modifiers.shift { (anchor, anchor) } else { (start, end) }, quote, moved: Task::ready(()) });
    }

    /// Selects up to the pointer. Outside the field it scrolls, and goes on while the pointer rests there.
    pub fn mouse_move(&mut self, position: Point<Pixels>, cx: &mut Context<Self>) {
        let Some(Drag { count, from, .. }) = self.drag else { return };
        let bounds = self.scroll.viewport_bounds();
        let beyond = if position.y < bounds.top() { position.y - bounds.top() } else { (position.y - bounds.bottom()).max(px(0.)) };
        if beyond != px(0.) {
            self.scroll.set_offset(point(px(0.), -self.scroll.top() - beyond.clamp(px(-20.), px(20.))));
        }
        let near = point(position.x, position.y.clamp(bounds.top() + px(1.), bounds.bottom() - px(1.)));
        let (at, upstream) = self.layout.hit(self.inside(near));
        let (start, end) = self.part(at, count);
        let selection = if start < from.0 { Selection { anchor: from.1, head: start } } else { Selection { anchor: from.0, head: end.max(from.1) } };
        self.draft.drag(selection);
        self.upstream = upstream;
        let again = if beyond == px(0.) { Task::ready(()) } else {
            cx.spawn(async move |this, cx| {
                cx.background_executor().timer(Duration::from_millis(50)).await;
                let _ = this.update(cx, |this, cx| this.mouse_move(position, cx));
            })
        };
        if let Some(drag) = &mut self.drag {
            drag.moved = again;
        }
        cx.notify();
    }

    pub fn mouse_up(&mut self, cx: &mut Context<Self>) {
        if let Some(drag) = self.drag.take() {
            if let Some((source, edits)) = drag.quote.filter(|_| self.draft.selection.is_empty()) {
                cx.emit(Event::Quote(source, edits));
            }
            let (selection, upstream) = (self.draft.selection, self.upstream);
            self.act(cx, |draft| draft.select(selection));
            (self.upstream, self.reveal) = (upstream && self.draft.selection == selection, false);
        }
    }

    pub fn dragging(&self) -> bool {
        self.drag.is_some()
    }

    pub fn wheel(&mut self, event: &ScrollEvent, cx: &mut Context<Self>) {
        let old = self.scroll.top();
        self.scroll.set_offset(point(px(0.), event.delta.pixel_delta(px(22.75)).y - old));
        if self.scroll.top() != old {
            cx.stop_propagation();
            cx.notify();
        }
    }

    // Drawing.

    /// Lays out the draft for a width and returns the height the field wants.
    pub fn measure(&mut self, width: Pixels, window: &mut Window, cx: &mut Context<Self>) -> Pixels {
        let theme = cx.theme();
        let look = Look {
            scale: crate::preferences::prompt_scale(cx),
            width: width - PADDING * 2.,
            sans: theme.font_family.clone(),
            mono: theme.mono_font_family.clone(),
            text: theme.foreground,
            muted: theme.muted_foreground,
            chip: if theme.is_dark() { rgb(0x59c2d4) } else { rgb(0x006d80) }.into(),
        };
        self.layout.update(&self.draft.blocks, look, window);
        if self.layout.changes != self.colored {
            self.color(window, cx);
        }
        (self.layout.height + PADDING * 2.).clamp(MIN_HEIGHT, MAX_HEIGHT).ceil()
    }

    fn color(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.colored = self.layout.changes;
        let codes = self.layout.uncolored();
        self.coloring = (!codes.is_empty()).then(|| {
            cx.spawn_in(window, async move |this, cx| {
                // Typing goes on for a moment before the whole block is worth reading again.
                cx.background_executor().timer(Duration::from_millis(40)).await;
                for code in codes {
                    let Ok(Some(task)) = this.update(cx, |_, cx| code.ask(cx)) else { return };
                    let colors: Rc<[_]> = task.await.into_iter().filter_map(|(range, style)| Some((range, style.color?))).collect();
                    let _ = this.update_in(cx, |this, window, cx| {
                        this.layout.color(&code.text, colors, window);
                        cx.notify();
                    });
                }
            })
        });
    }

    /// Keeps the scroll position within the text and the caret in view.
    pub fn place(&mut self, bounds: Bounds<Pixels>) {
        let mut top = self.scroll.top();
        if std::mem::take(&mut self.reveal) {
            let caret = self.caret();
            // The last line of code brings the end of its card.
            let block = &self.layout.blocks[self.draft.selection.head.block];
            let end = block.top + block.laid.height;
            let bottom = if end - caret.bottom() < px(12.) { end.max(caret.bottom()) } else { caret.bottom() };
            top = top.min(caret.top()).max(bottom + PADDING * 2. - bounds.size.height);
        }
        self.scroll.set(bounds, self.layout.height + PADDING * 2., top);
    }

    /// Where the document starts in the window.
    pub fn origin(&self) -> Point<Pixels> {
        self.scroll.viewport_bounds().origin + point(PADDING, PADDING - self.scroll.top())
    }

    pub fn caret(&self) -> Bounds<Pixels> {
        self.layout.caret(self.draft.selection.head, self.upstream)
    }

    pub fn caret_shown(&self, window: &Window) -> bool {
        self.caret_on && self.active && self.focus.is_focused(window) && self.draft.selection.is_empty()
    }

    // Accessibility.

    /// The characters of a row as they are read out, and where each is in the text. The first ones may be a list marker, whose count comes first.
    pub fn characters(&self, at: At) -> (usize, Vec<(usize, &str)>) {
        let (placed, row) = (&self.layout.blocks[at.0], self.layout.row(at));
        let (range, text) = (row.range(), &self.draft.blocks[at.0].inline);
        let mut out = vec![];
        if at.1 == 0 {
            match &placed.laid.frame {
                Frame::Bullet { .. } => out.extend(["•", " "].map(|part| (range.start, part))),
                Frame::Number(number) => out.extend(number.graphemes().chain([" "]).map(|part| (range.start, part))),
                Frame::Rule => out.push((range.start, "―")),
                _ => {}
            }
        }
        let marker = out.len();
        for (span, run) in text.spans().filter(|(span, _)| span.start < range.end && span.end > range.start) {
            match &run.chip {
                Some(chip) => out.extend(chip.name().graphemes().map(|part| (span.start, part))),
                None => {
                    let part = span.start.max(range.start)..span.end.min(range.end);
                    out.extend(text.text[part.clone()].graphemes_at(part.start));
                }
            }
        }
        if !row.wraps() && self.layout.beside(at, true).is_some() {
            out.push((range.end, "\n"));
        }
        (marker, out)
    }

    pub fn accessible_value(&self) -> String {
        let mut rows = vec![];
        let mut at = Some((0, 0));
        while let Some(row) = at {
            rows.extend(self.characters(row).1.into_iter().map(|(_, part)| part));
            at = self.layout.beside(row, true);
        }
        rows.concat()
    }

    pub fn set_accessible(&mut self, data: Option<&ActionData>, cx: &mut Context<Self>) {
        match data {
            Some(ActionData::Value(value)) => self.act(cx, |draft| {
                let length = draft.value().len();
                draft.replace_markdown(0..length, value, value.len());
            }),
            Some(ActionData::SetTextSelection(selection)) => {
                let runs = self.runs.borrow();
                let place = |at: &gpui_kit::accesskit::TextPosition| {
                    let (block, places) = runs.get(&at.node)?;
                    Some(Pos { block: *block, at: *places.get(at.character_index).or(places.last())? })
                };
                let (Some(anchor), Some(head)) = (place(&selection.anchor), place(&selection.focus)) else { return };
                drop(runs);
                self.act(cx, |draft| draft.select(Selection { anchor, head }));
            }
            _ => {}
        }
    }

    // The text as input methods see it: one string, a character for each mention, offsets in UTF-16.

    fn flat(&self) -> String {
        self.draft.blocks.iter().map(|block| block.inline.text.as_str()).collect::<Vec<_>>().join("\n")
    }

    fn to_flat(&self, pos: Pos) -> usize {
        let units = |text: &str| text.encode_utf16().count();
        self.draft.blocks[..pos.block].iter().map(|block| units(&block.inline.text) + 1).sum::<usize>() + units(&self.draft.blocks[pos.block].inline.text[..pos.at])
    }

    fn from_flat(&self, mut offset: usize) -> Pos {
        for (index, block) in self.draft.blocks.iter().enumerate() {
            for (at, c) in block.inline.text.char_indices() {
                if offset == 0 {
                    return Pos { block: index, at };
                }
                offset = offset.saturating_sub(c.len_utf16());
            }
            if offset == 0 {
                return Pos { block: index, at: block.inline.len() };
            }
            offset -= 1;
        }
        self.draft.end()
    }

    fn select_flat(&mut self, range: Option<Range<usize>>) {
        // A composition replaces itself.
        if let Some(range) = range.filter(|_| self.draft.composing.is_none()) {
            self.draft.drag(Selection { anchor: self.from_flat(range.start), head: self.from_flat(range.end) });
        }
    }
}

trait Graphemes {
    fn graphemes(&self) -> impl Iterator<Item = &str>;
    fn graphemes_at(&self, start: usize) -> impl Iterator<Item = (usize, &str)>;
}

impl Graphemes for str {
    fn graphemes(&self) -> impl Iterator<Item = &str> {
        unicode_segmentation::UnicodeSegmentation::graphemes(self, true)
    }

    fn graphemes_at(&self, start: usize) -> impl Iterator<Item = (usize, &str)> {
        unicode_segmentation::UnicodeSegmentation::grapheme_indices(self, true).map(move |(at, part)| (start + at, part))
    }
}

impl Focusable for Editor {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl EntityInputHandler for Editor {
    fn text_for_range(&mut self, range: Range<usize>, adjusted: &mut Option<Range<usize>>, _: &mut Window, _: &mut Context<Self>) -> Option<String> {
        let units: Vec<u16> = self.flat().encode_utf16().collect();
        let range = range.start.min(units.len())..range.end.min(units.len());
        *adjusted = Some(range.clone());
        Some(String::from_utf16_lossy(&units[range]))
    }

    fn selected_text_range(&mut self, _: bool, _: &mut Window, _: &mut Context<Self>) -> Option<UTF16Selection> {
        let selection = self.draft.selection;
        Some(UTF16Selection { range: self.to_flat(selection.start())..self.to_flat(selection.end()), reversed: selection.head < selection.anchor })
    }

    fn marked_text_range(&self, _: &mut Window, _: &mut Context<Self>) -> Option<Range<usize>> {
        let (from, len) = self.draft.composing?;
        Some(self.to_flat(from)..self.to_flat(Pos { at: from.at + len, ..from }))
    }

    fn unmark_text(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        if self.draft.composing.is_some() {
            self.act(cx, Draft::finish_composing);
        }
    }

    fn replace_text_in_range(&mut self, range: Option<Range<usize>>, text: &str, _: &mut Window, cx: &mut Context<Self>) {
        self.select_flat(range);
        self.act(cx, |draft| {
            if draft.composing.is_some() {
                draft.commit(text);
            } else if text.is_empty() {
                let (from, to) = (draft.selection.start(), draft.selection.end());
                if from != to {
                    draft.delete_range(from, to);
                }
            } else if text.contains(['\n', '\r']) {
                draft.paste(text);
            } else {
                draft.type_text(text);
            }
        });
    }

    fn replace_and_mark_text_in_range(&mut self, range: Option<Range<usize>>, text: &str, selected: Option<Range<usize>>, window: &mut Window, cx: &mut Context<Self>) {
        self.select_flat(range);
        self.act(cx, |draft| {
            if text.is_empty() {
                if draft.composing.is_some() {
                    draft.commit("");
                }
                return;
            }
            draft.compose(text);
            if let (Some(selected), Some((from, _))) = (selected, draft.composing) {
                let bytes = |units: usize| text.char_indices().scan(0, |at, (byte, c)| {
                    let here = *at;
                    *at += c.len_utf16();
                    Some((here, byte))
                }).find(|(here, _)| *here >= units).map_or(text.len(), |(_, byte)| byte);
                let place = |units: usize| Pos { at: from.at + bytes(units), ..from };
                draft.selection = Selection { anchor: place(selected.start), head: place(selected.end) };
            }
        });
        window.invalidate_character_coordinates();
    }

    fn bounds_for_range(&mut self, range: Range<usize>, _: Bounds<Pixels>, window: &mut Window, cx: &mut Context<Self>) -> Option<Bounds<Pixels>> {
        let (start, end) = (self.from_flat(range.start), self.from_flat(range.end));
        let bounds = if start == end { self.layout.caret(start, false) } else { *self.layout.areas(start, end, false).first()? };
        let mut bounds = bounds + self.origin();
        if cfg!(windows) {
            // GPUI hands Windows only the middle of this box, and the list of candidates touches that point:
            // from above when there is no room below. So the middle has to be the edge of the line.
            let bottom = window.display(cx).map_or(px(0.), |display| display.bounds().bottom());
            let above = bottom - window.bounds().top() - bounds.bottom() < px(280.);
            bounds.origin.y += if above { -bounds.size.height / 2. } else { bounds.size.height / 2. };
        }
        Some(bounds)
    }

    fn character_index_for_point(&mut self, at: Point<Pixels>, _: &mut Window, _: &mut Context<Self>) -> Option<usize> {
        Some(self.to_flat(self.layout.hit(self.inside(at)).0))
    }

    fn set_selected_text_range(&mut self, range: Range<usize>, _: &mut Window, cx: &mut Context<Self>) {
        let selection = Selection { anchor: self.from_flat(range.start), head: self.from_flat(range.end) };
        self.act(cx, |draft| draft.select(selection));
    }

    fn text_length_utf16(&mut self, _: &mut Window, _: &mut Context<Self>) -> Option<usize> {
        Some(self.to_flat(self.draft.end()))
    }

    fn accepts_text_input(&self, window: &mut Window, _: &mut Context<Self>) -> bool {
        self.focus.is_focused(window)
    }
}

impl Render for Editor {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        super::element::field(self.scroll.clone(), cx)
    }
}
