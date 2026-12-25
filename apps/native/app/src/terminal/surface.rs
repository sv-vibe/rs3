//! One terminal on screen: its keys, pointer, selection, links and search.
use super::{
    find::{self, Match},
    keys,
    paint::{Metrics, Row},
    session::{Kind, News, Session},
};
use crate::live::{Live, terminal::{self as server, Place}};
use futures::StreamExt as _;
use gpui_kit::{
    assets::IconName,
    component::{
        ActiveTheme as _, Disableable as _, Sizable as _,
        button::{Button, ButtonVariants as _},
        h_flex,
        input::{Input, InputEvent, InputState},
        menu::ContextMenuExt as _,
    },
    *,
};
use rs3_core::terminal::links;
use rs3_ghostty::{Button as Pressed, Colors, Cursor, Frame, Mouse, MouseAction, Point as At, Press};
use rs3_wire::{
    generated::{EditorId, FilesystemGetMetadataInput, LaunchEditorInput},
    methods::{FilesystemGetMetadata, ShellOpenInEditor},
};
use std::{
    collections::{HashMap, HashSet},
    ops::Range,
    rc::Rc,
    sync::Arc,
    time::{Duration, Instant},
};

actions!(terminal, [Copy, Paste, SelectAll, JumpToLatest, AddToChat, FindInTerminal, CloseFind]);

const BLINK: Duration = Duration::from_millis(500);
/// The cursor stops blinking after this many changes without news, so that nothing is drawn any more.
const BLINKS: usize = 30;
/// How long a program may keep a half-drawn screen to itself.
const UPDATE_LIMIT: Duration = Duration::from_millis(150);
pub const PADDING: Pixels = px(4.);
const DRAG_START: f32 = 4.;
const AUTOSCROLL: Duration = Duration::from_millis(80);
const SCROLLBAR: Pixels = px(10.);
const LEAST_THUMB: f32 = 18.;

pub enum Event {
    /// The program is gone.
    Ended,
    AddToChat(SharedString, Option<serde_json::Value>),
}

#[derive(Clone, Copy, PartialEq)]
enum By {
    Cell,
    Word,
    Line,
}

enum Pointer {
    Select { by: By, base: Option<(At, At)>, anchor: At, last: At, moved: bool, at: Point<Pixels>, scroll: isize },
    /// Pressed on a link: a click opens it, a drag selects.
    Link { link: Hover, from: Point<Pixels>, clicks: usize },
    Report(Pressed),
    /// Holds the scrollbar's thumb this far from its top.
    Thumb(Pixels),
}

#[derive(Clone, Debug, PartialEq)]
pub struct Hover {
    pub text: String,
    is_url: bool,
    /// First and last cell in the view.
    pub from: At,
    pub to: At,
}

struct Find {
    input: Entity<InputState>,
    query: String,
    matches: Vec<Match>,
    active: Option<usize>,
    _changes: Subscription,
}

#[derive(Clone, Copy, PartialEq)]
enum Wheel {
    View,
    Mouse,
    Arrows,
}

pub struct Surface {
    pub id: String,
    pub label: SharedString,
    pub session: Session,
    pub focus: FocusHandle,
    /// The terminal and its find bar.
    pub area: FocusHandle,
    thread: SharedString,
    live: Entity<Live>,
    place: Place,
    pub(super) frame: Frame,
    pub(super) metrics: Metrics,
    pub(super) bounds: Bounds<Pixels>,
    pub(super) rows: Vec<Option<(Arc<rs3_ghostty::Line>, Rc<Row>)>>,
    colors: Colors,
    held_back: Option<Instant>,
    pub(super) cursor_on: bool,
    blink: Option<Task<()>>,
    pub(super) is_active: bool,
    pub(super) marked: String,
    pointer: Option<Pointer>,
    autoscroll: Option<Task<()>>,
    wheel: (Wheel, f32),
    pub(super) hover: Option<Hover>,
    hover_at: Option<Point<Pixels>>,
    /// Whether a path in the output exists on the server. None while it is asked.
    known: HashMap<String, Option<bool>>,
    held: HashSet<String>,
    find: Option<Find>,
    #[cfg(feature = "bench")]
    draws: usize,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<Event> for Surface {}

impl Focusable for Surface {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Surface {
    pub fn new(live: Entity<Live>, thread: SharedString, place: Place, id: String, label: SharedString, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let colors = super::paint::colors(cx);
        let (news, mut told) = futures::channel::mpsc::unbounded();
        let session = Session::new(live.read(cx).handle(), place.clone(), &id, &colors, news);
        cx.spawn(async move |this, cx| {
            while let Some(news) = told.next().await {
                let heard = this.update(cx, |this, cx| match news {
                    News::Changed => this.changed(cx),
                    News::Ended => cx.emit(Event::Ended),
                });
                if heard.is_err() {
                    return;
                }
            }
        })
        .detach();
        let focus = cx.focus_handle().tab_stop(true);
        let subscriptions = vec![
            cx.on_focus(&focus, window, |this, _, cx| this.focused(true, cx)),
            cx.on_blur(&focus, window, |this, _, cx| this.focused(false, cx)),
            cx.observe_window_activation(window, |this, window, cx| {
                this.is_active = window.is_window_active();
                if this.focus.is_focused(window) {
                    this.focused(this.is_active, cx);
                }
            }),
        ];
        Self {
            id,
            label,
            session,
            focus,
            area: cx.focus_handle(),
            thread,
            live,
            place,
            frame: Frame::default(),
            metrics: Metrics::default(),
            bounds: Bounds::default(),
            rows: vec![],
            colors,
            held_back: None,
            cursor_on: true,
            blink: None,
            is_active: window.is_window_active(),
            marked: String::new(),
            pointer: None,
            autoscroll: None,
            wheel: (Wheel::View, 0.),
            hover: None,
            hover_at: None,
            known: HashMap::new(),
            held: HashSet::new(),
            find: None,
            #[cfg(feature = "bench")]
            draws: 0,
            _subscriptions: subscriptions,
        }
    }

    pub fn may_type(&self, cx: &App) -> bool {
        self.live.read(cx).may(&self.thread, server::OPERATE)
    }

    fn changed(&mut self, cx: &mut Context<Self>) {
        // It shows while there is output, as while typing.
        self.cursor_on = true;
        cx.notify();
    }

    fn focused(&mut self, focused: bool, cx: &mut Context<Self>) {
        let report = self.session.shared.engine.lock().encode_focus(focused);
        self.session.send_bytes(report);
        if !focused {
            self.held.clear();
            self.marked.clear();
        }
        self.wake(focused, cx);
    }

    fn wake(&mut self, blinks: bool, cx: &mut Context<Self>) {
        self.cursor_on = true;
        self.blink = blinks.then(|| {
            cx.spawn(async move |this, cx| {
                for step in 1..=BLINKS {
                    cx.background_executor().timer(BLINK).await;
                    let shown = this.update(cx, |this, cx| {
                        if this.frame.cursor.is_some_and(|cursor| cursor.blinks) {
                            this.cursor_on = step % 2 == 0;
                            cx.notify();
                        }
                    });
                    if shown.is_err() {
                        return;
                    }
                }
            })
        });
        cx.notify();
    }

    /// Fits the grid to the space it has and reads what there is to draw.
    pub(super) fn lay_out(&mut self, bounds: Bounds<Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        #[cfg(feature = "bench")]
        {
            self.draws += 1;
        }
        let metrics = Metrics::read(window, cx);
        let colors = super::paint::colors(cx);
        let is_new_font = metrics != self.metrics;
        if is_new_font || colors != self.colors {
            self.rows.clear();
        }
        (self.metrics, self.bounds) = (metrics, bounds);
        let count = |space: Pixels, cell: Pixels| ((f32::from(space - PADDING * 2.) / f32::from(cell)).floor().max(1.)) as usize;
        let measured = (count(bounds.size.width, self.metrics.width), count(bounds.size.height, self.metrics.height));
        self.session.resize(measured.0, measured.1);
        let shared = self.session.shared.clone();
        shared.seen();
        let mut engine = shared.engine.lock();
        // Other viewers of this terminal may have less space.
        let grid = shared.grid().map_or(measured, |grid| (grid.0.min(measured.0), grid.1.min(measured.1)));
        if colors != self.colors {
            engine.set_colors(&colors);
            self.colors = colors;
        }
        if engine.size() != grid || is_new_font {
            engine.resize(grid.0, grid.1, (self.metrics.width.into(), self.metrics.height.into()));
        } else if engine.is_updating() && !self.frame.lines.is_empty() {
            let since = *self.held_back.get_or_insert_with(|| {
                cx.spawn(async move |this, cx| {
                    cx.background_executor().timer(UPDATE_LIMIT).await;
                    let _ = this.update(cx, |_, cx| cx.notify());
                })
                .detach();
                Instant::now()
            });
            if since.elapsed() < UPDATE_LIMIT {
                return;
            }
            engine.end_update();
        }
        self.held_back = None;
        let frame = engine.frame();
        drop(engine);
        let is_same = frame.lines.len() == self.frame.lines.len() && frame.lines.iter().zip(&self.frame.lines).all(|(new, old)| Arc::ptr_eq(new, old));
        self.frame = frame;
        self.rows.resize_with(self.frame.lines.len(), || None);
        if !is_same {
            self.refresh_hover(cx);
            if window.is_a11y_active() {
                // A screen reader gets the rows before they are read here, so it needs another look.
                cx.on_next_frame(window, |_, _, cx| cx.notify());
            }
        }
    }

    /// Where the first cell is drawn. Once there is a history the newest row stays at the bottom edge.
    pub(super) fn origin(&self) -> Point<Pixels> {
        let spare = self.bounds.size.height - PADDING * 2. - self.metrics.height * self.frame.lines.len() as f32;
        let down = if self.frame.scroll.total > self.frame.scroll.rows { spare.max(px(0.)) } else { px(0.) };
        self.bounds.origin + point(PADDING, PADDING + down)
    }

    fn cell_at(&self, at: Point<Pixels>) -> At {
        let inside = at - self.origin();
        let index = |offset: Pixels, cell: Pixels, count: usize| ((f32::from(offset) / f32::from(cell)).max(0.) as usize).min(count.saturating_sub(1));
        At { x: index(inside.x, self.metrics.width, self.frame.cols), y: index(inside.y, self.metrics.height, self.frame.lines.len()) }
    }

    pub(super) fn cell_bounds(&self, at: At, cells: usize) -> Bounds<Pixels> {
        let origin = self.origin() + point(self.metrics.width * at.x as f32, self.metrics.height * at.y as f32);
        Bounds::new(origin, size(self.metrics.width * cells as f32, self.metrics.height))
    }

    // Keys

    /// Whether the terminal used the key.
    pub(super) fn key(&mut self, event: &KeystrokeEvent, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let (stroke, held) = (&event.keystroke, event.keystroke.modifiers);
        if stroke.is_modifier_key() || event.input_preference == InputPreference::CharacterInput {
            return false;
        }
        let bindings = cx.key_bindings();
        let (bound, _) = bindings.borrow().bindings_for_input(std::slice::from_ref(stroke), &event.context_stack);
        if bound.first().is_some_and(|binding| binding.action().name() == "menu::ShowContextMenu") {
            return false;
        }
        let engine = self.session.shared.clone();
        let mut engine = engine.engine.lock();
        let only = |wanted: Modifiers| held == wanted;
        let word = if !engine.is_alternate_screen() { stroke.key.as_str() } else { "" };
        let moves = match word {
            "left" if only(Modifiers::alt()) => "\x1bb",
            "right" if only(Modifiers::alt()) => "\x1bf",
            "l" if only(Modifiers::control()) => "\x0c",
            _ => "",
        };
        if !moves.is_empty() {
            drop(engine);
            self.type_text(moves, cx);
            return true;
        }
        // What the user composes or types goes through the system's input method.
        if stroke.key_char.is_some() && !held.control && !held.alt && !held.platform && !engine.reports_all_keys() {
            return false;
        }
        let press = if self.held.contains(&stroke.key) { Press::Repeat } else { Press::Down };
        let bytes = keys::with(stroke, press, |key| engine.encode_key(key));
        if bytes.is_empty() {
            return false;
        }
        engine.scroll_to_end();
        drop(engine);
        self.held.insert(stroke.key.clone());
        self.session.send_bytes(bytes);
        self.wake(self.focus.is_focused(window), cx);
        true
    }

    pub(super) fn key_up(&mut self, stroke: &Keystroke) {
        if self.held.remove(&stroke.key) {
            let bytes = keys::with(stroke, Press::Up, |key| self.session.shared.engine.lock().encode_key(key));
            self.session.send_bytes(bytes);
        }
    }

    fn type_text(&mut self, text: &str, cx: &mut Context<Self>) {
        self.session.shared.engine.lock().scroll_to_end();
        self.session.send(text, Kind::Text);
        self.wake(true, cx);
    }

    #[cfg(feature = "bench")]
    pub fn describe(&self, window: &Window) -> serde_json::Value {
        let (origin, cell) = (self.origin(), &self.metrics);
        serde_json::json!({
            "id": self.id, "text": self.text(), "cols": self.frame.cols, "rows": self.frame.lines.len(), "focused": self.focus.is_focused(window),
            "origin": [f32::from(origin.x), f32::from(origin.y)], "cell": [f32::from(cell.width), f32::from(cell.height)], "draws": self.draws,
            "scroll": [self.frame.scroll.total, self.frame.scroll.offset, self.frame.scroll.rows], "selection": self.selection(),
            "cursor": self.frame.cursor.map(|cursor| (cursor.at.x, cursor.at.y, format!("{:?}", cursor.shape))), "hover": self.hover.as_ref().map(|hover| &hover.text),
            "marked": self.marked, "find": self.find.as_ref().map(|find| (find.active, find.matches.len())),
        })
    }

    /// Types what a tool or test wants typed.
    #[cfg(feature = "bench")]
    pub fn enter(&mut self, text: &str, cx: &mut Context<Self>) {
        self.type_text(text, cx);
    }

    fn paste_text(&mut self, text: &str, cx: &mut Context<Self>) {
        let bytes = self.session.shared.engine.lock().encode_paste(text);
        self.type_text(&String::from_utf8_lossy(&bytes), cx);
    }

    fn paste(&mut self, _: &Paste, _: &mut Window, cx: &mut Context<Self>) {
        if let Some(text) = cx.read_from_clipboard().and_then(|item| item.text()) {
            self.paste_text(&text, cx);
        }
    }

    // Selection

    pub fn selection(&self) -> String {
        self.session.shared.engine.lock().selection_text(true)
    }

    fn deselect(&mut self, cx: &mut Context<Self>) {
        self.session.shared.engine.lock().deselect();
        cx.notify();
    }

    fn copy(&mut self, _: &Copy, _: &mut Window, cx: &mut Context<Self>) {
        let text = self.selection();
        if text.is_empty() {
            // Ctrl+C is only bound while something is selected, so nothing is lost here.
            return;
        }
        cx.write_to_clipboard(ClipboardItem::new_string(text));
        // The next Ctrl+C interrupts the program.
        self.deselect(cx);
    }

    fn select_all(&mut self, _: &SelectAll, _: &mut Window, cx: &mut Context<Self>) {
        self.session.shared.engine.lock().select_all();
        cx.notify();
    }

    fn jump_to_latest(&mut self, _: &JumpToLatest, _: &mut Window, cx: &mut Context<Self>) {
        self.session.shared.engine.lock().scroll_to_end();
        cx.notify();
    }

    fn add_to_chat(&mut self, _: &AddToChat, _: &mut Window, cx: &mut Context<Self>) {
        let (text, from) = {
            let engine = self.session.shared.engine.lock();
            (engine.selection_text(false), engine.selection().map_or(0, |(from, to)| from.y.min(to.y)))
        };
        let blank = text.lines().take_while(|line| line.is_empty()).count();
        let text = text.trim_matches('\n');
        if text.is_empty() {
            return;
        }
        let (first, last) = (from + blank + 1, from + blank + text.lines().count());
        let place = if first == last { format!("line {first}") } else { format!("lines {first}-{last}") };
        let fence = "`".repeat(3.max(text.split(|character| character != '`').map(str::len).max().unwrap_or(0) + 1));
        let record = (text.encode_utf16().count() <= 64_000).then(|| serde_json::json!({
            "version": 1, "kind": "terminal", "terminalId": self.id, "terminalLabel": self.label.as_ref(),
            "lineStart": first, "lineEnd": last, "text": text,
        }));
        let label = if record.is_some() { format!("{} {place}", self.label) } else { format!("{} {place}:\n{fence}\n{text}\n{fence}\n", self.label) };
        cx.emit(Event::AddToChat(label.into(), record));
        self.deselect(cx);
    }

    fn has_selection(&self) -> bool {
        self.frame.lines.iter().any(|line| line.selected.is_some()) || self.session.shared.engine.lock().selection().is_some()
    }

    fn select(&mut self, at: Point<Pixels>, clicks: usize) {
        let cell = self.cell_at(at);
        let mut engine = self.session.shared.engine.lock();
        let by = match clicks {
            1 => By::Cell,
            2 => By::Word,
            _ => By::Line,
        };
        engine.deselect();
        let base = match by {
            By::Cell => None,
            By::Word => engine.select_word(cell),
            By::Line => engine.select_line(cell),
        };
        let Some(place) = engine.in_history(cell) else { return };
        if base.is_none() {
            engine.select(place, place);
        }
        self.pointer = Some(Pointer::Select { by, base, anchor: base.map_or(place, |base| base.0), last: cell, moved: false, at, scroll: 0 });
    }

    fn extend(&mut self, to: Point<Pixels>, cx: &mut Context<Self>) {
        let cell = self.cell_at(to);
        let shared = self.session.shared.clone();
        let Some(Pointer::Select { by, base, anchor, last, moved, at, .. }) = &mut self.pointer else { return };
        *at = to;
        (*last, *moved) = (cell, true);
        let mut engine = shared.engine.lock();
        // Output moves the selection up with its rows; the drag stays on them.
        let Some((held, _)) = engine.selection() else { return };
        let moved_by = held.y as isize - anchor.y as isize;
        if let Some((start, end)) = base {
            start.y = start.y.saturating_add_signed(moved_by);
            end.y = end.y.saturating_add_signed(moved_by);
        }
        let range = match by {
            By::Cell => None,
            By::Word => engine.select_word(cell),
            By::Line => engine.select_line(cell),
        };
        let Some(place) = engine.in_history(cell) else { return };
        let is_before = base.is_some_and(|(start, _)| place.is_before(start));
        *anchor = base.map_or(held, |(start, end)| if is_before { end } else { start });
        let end = range.map_or(place, |(start, end)| if is_before { start } else { end });
        engine.select(*anchor, end);
        drop(engine);
        cx.notify();
    }

    fn scroll_selection(&mut self, rows: isize, cx: &mut Context<Self>) {
        let Some(Pointer::Select { scroll, .. }) = &mut self.pointer else { return };
        *scroll = rows;
        if rows == 0 {
            self.autoscroll = None;
        } else if self.autoscroll.is_none() {
            self.autoscroll = Some(cx.spawn(async move |this, cx| {
                loop {
                    cx.background_executor().timer(AUTOSCROLL).await;
                    let goes_on = this.update(cx, |this, cx| {
                        let Some(Pointer::Select { scroll, at, .. }) = &this.pointer else { return false };
                        let (scroll, at) = (*scroll, *at);
                        this.session.shared.engine.lock().scroll_by(scroll);
                        this.extend(at, cx);
                        true
                    });
                    if !goes_on.unwrap_or(false) {
                        return;
                    }
                }
            }));
        }
    }

    // Pointer

    fn reports(&self, held: Modifiers) -> bool {
        !held.shift && !held.control && !held.platform && self.session.shared.engine.lock().is_tracking_mouse()
    }

    fn report(&self, action: MouseAction, button: Option<Pressed>, any_pressed: bool, at: Point<Pixels>, held: Modifiers) -> Vec<u8> {
        let inside = at - self.origin();
        let cell = (self.metrics.width.into(), self.metrics.height.into());
        self.session.shared.engine.lock().encode_mouse(&Mouse { action, button, modifiers: keys::modifiers(held), any_pressed, x: inside.x.into(), y: inside.y.into(), cell })
    }

    pub(super) fn mouse_down(&mut self, event: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        self.focus.focus(window, cx);
        if event.button == MouseButton::Left && self.press_scrollbar(event.position, cx) {
            return cx.stop_propagation();
        }
        let button = match event.button {
            MouseButton::Left => Pressed::Left,
            MouseButton::Middle => Pressed::Middle,
            MouseButton::Right => Pressed::Right,
            MouseButton::Navigate(NavigationDirection::Back) => Pressed::Back,
            MouseButton::Navigate(NavigationDirection::Forward) => Pressed::Forward,
        };
        if self.reports(event.modifiers) {
            let bytes = self.report(MouseAction::Press, Some(button), true, event.position, event.modifiers);
            self.session.send_bytes(bytes);
            self.pointer = Some(Pointer::Report(button));
            self.hover = None;
            window.prevent_default();
            cx.stop_propagation();
            return;
        }
        match event.button {
            MouseButton::Left => {
                self.hover_at = Some(event.position);
                self.refresh_hover(cx);
                match self.hover.clone() {
                    Some(link) => self.pointer = Some(Pointer::Link { link, from: event.position, clicks: event.click_count }),
                    None => self.select(event.position, event.click_count),
                }
                cx.notify();
            }
            #[cfg(any(target_os = "linux", target_os = "freebsd"))]
            MouseButton::Middle => {
                if let Some(text) = cx.read_from_primary().and_then(|item| item.text()) {
                    self.paste_text(&text, cx);
                }
            }
            _ => {}
        }
    }

    pub(super) fn mouse_move(&mut self, event: &MouseMoveEvent, is_over: bool, cx: &mut Context<Self>) {
        let at = event.position;
        match &self.pointer {
            Some(Pointer::Thumb(grip)) => {
                let grip = *grip;
                self.scroll_to_pointer(at.y - grip, cx);
            }
            Some(Pointer::Report(button)) => {
                let bytes = self.report(MouseAction::Motion, Some(*button), true, at, event.modifiers);
                self.session.send_bytes(bytes);
            }
            Some(Pointer::Link { from, clicks, .. }) => {
                let (from, clicks) = (*from, *clicks);
                if (at - from).magnitude() > f64::from(DRAG_START) {
                    self.select(from, clicks);
                    self.hover = None;
                    self.extend(at, cx);
                }
            }
            Some(Pointer::Select { last, .. }) => {
                let last = *last;
                let (top, bottom) = (self.bounds.top() + PADDING, self.bounds.bottom() - PADDING);
                let past = if at.y < top { at.y - top } else if at.y > bottom { at.y - bottom } else { px(0.) };
                let ramp = (f32::from(past) / 50.).clamp(-1., 1.);
                self.scroll_selection(if ramp == 0. { 0 } else { (ramp.signum() + (ramp * 14.).round()) as isize }, cx);
                if self.cell_at(at) != last {
                    self.extend(at, cx);
                }
            }
            None if is_over && self.reports(event.modifiers) && self.session.shared.engine.lock().is_tracking_hover() => {
                self.set_hover(None, cx);
                let bytes = self.report(MouseAction::Motion, None, false, at, event.modifiers);
                self.session.send_bytes(bytes);
            }
            None => {
                self.hover_at = is_over.then_some(at);
                self.refresh_hover(cx);
            }
        }
    }

    /// Whether it wants moves that happen elsewhere.
    pub(super) fn is_watched(&self) -> bool {
        self.pointer.is_some() || self.hover_at.is_some()
    }

    pub(super) fn is_pressed(&self) -> bool {
        self.pointer.is_some()
    }

    pub(super) fn mouse_up(&mut self, event: &MouseUpEvent, cx: &mut Context<Self>) {
        self.autoscroll = None;
        match self.pointer.take() {
            Some(Pointer::Report(button)) => {
                let bytes = self.report(MouseAction::Release, Some(button), false, event.position, event.modifiers);
                self.session.send_bytes(bytes);
                self.hover_at = Some(event.position);
            }
            Some(Pointer::Link { link, .. }) => {
                self.hover_at = Some(event.position);
                self.refresh_hover(cx);
                if self.hover.as_ref() == Some(&link) {
                    self.open_link(&link, cx);
                }
            }
            Some(Pointer::Select { by: By::Cell, moved: false, .. }) => self.deselect(cx),
            #[cfg(any(target_os = "linux", target_os = "freebsd"))]
            Some(Pointer::Select { .. }) => {
                let text = self.selection();
                if !text.is_empty() {
                    cx.write_to_primary(ClipboardItem::new_string(text));
                }
            }
            _ => {}
        }
        cx.notify();
    }

    pub(super) fn wheel(&mut self, event: &ScrollEvent, cx: &mut Context<Self>) {
        let delta = -event.delta.pixel_delta(self.metrics.height).y;
        if delta == px(0.) {
            return;
        }
        let target = if self.reports(event.modifiers) {
            Wheel::Mouse
        } else if self.session.shared.engine.lock().is_alternate_screen() {
            Wheel::Arrows
        } else {
            Wheel::View
        };
        let rest = if self.wheel.0 == target { self.wheel.1 } else { 0. };
        let total = rest + f32::from(delta) / f32::from(self.metrics.height);
        let rows = total.trunc() as isize;
        self.wheel = (target, total.fract());
        if rows == 0 {
            return;
        }
        match target {
            Wheel::Mouse => {
                let button = if rows < 0 { Pressed::WheelUp } else { Pressed::WheelDown };
                let bytes = self.report(MouseAction::Press, Some(button), false, event.position, event.modifiers);
                self.session.send_bytes(bytes.repeat(rows.unsigned_abs()));
            }
            Wheel::Arrows => {
                let is_application = self.session.shared.engine.lock().mode(1);
                let arrow = match (rows < 0, is_application) {
                    (true, true) => "\x1bOA",
                    (true, false) => "\x1b[A",
                    (false, true) => "\x1bOB",
                    (false, false) => "\x1b[B",
                };
                self.session.send(arrow.repeat(rows.unsigned_abs()), Kind::Text);
            }
            Wheel::View => {
                self.session.shared.engine.lock().scroll_by(rows);
                cx.notify();
            }
        }
    }

    /// The scrollbar's thumb, while there is more than fits.
    pub(super) fn thumb(&self) -> Option<Bounds<Pixels>> {
        let scroll = self.frame.scroll;
        let track = f32::from(self.bounds.size.height);
        if scroll.total <= scroll.rows || track <= 0. {
            return None;
        }
        let height = (track * scroll.rows as f32 / scroll.total as f32).max(LEAST_THUMB).min(track);
        let top = (track - height) * (scroll.offset as f32 / (scroll.total - scroll.rows) as f32).min(1.);
        Some(Bounds::new(point(self.bounds.right() - SCROLLBAR, self.bounds.top() + px(top)), size(SCROLLBAR, px(height))))
    }

    fn press_scrollbar(&mut self, at: Point<Pixels>, cx: &mut Context<Self>) -> bool {
        let Some(thumb) = self.thumb().filter(|thumb| at.x >= thumb.left()) else { return false };
        let grip = if thumb.contains(&at) { at.y - thumb.top() } else { thumb.size.height / 2. };
        self.pointer = Some(Pointer::Thumb(grip));
        self.scroll_to_pointer(at.y - grip, cx);
        true
    }

    fn scroll_to_pointer(&mut self, top: Pixels, cx: &mut Context<Self>) {
        let Some(thumb) = self.thumb() else { return };
        let travel = self.bounds.size.height - thumb.size.height;
        let share = if travel > px(0.) { ((top - self.bounds.top()) / travel).clamp(0., 1.) } else { 0. };
        let scroll = self.frame.scroll;
        self.session.shared.engine.lock().scroll_to((share * (scroll.total - scroll.rows) as f32).round() as usize);
        cx.notify();
    }

    fn page(&mut self, pages: isize, cx: &mut Context<Self>) {
        let mut engine = self.session.shared.engine.lock();
        let rows = engine.scroll().rows.max(1) as isize;
        engine.scroll_by(rows.saturating_mul(pages));
        drop(engine);
        cx.notify();
    }

    // Links

    /// The line around a row as it was before it wrapped, and the cell of each of its bytes.
    fn unwrapped(&self, row: usize) -> (String, Vec<At>, bool, bool) {
        let lines = &self.frame.lines;
        let (mut first, mut last) = (row, row);
        while first > 0 && lines[first].continues {
            first -= 1;
        }
        while last + 1 < lines.len() && lines[last].wraps {
            last += 1;
        }
        let (mut text, mut cells) = (String::new(), vec![]);
        for (y, line) in lines.iter().enumerate().take(last + 1).skip(first) {
            for (x, cell) in line.cells.iter().enumerate() {
                cell.push_text(&mut text);
                cells.resize(text.len(), At { x, y });
            }
        }
        (text, cells, lines[first].continues, lines[last].wraps)
    }

    fn refresh_hover(&mut self, cx: &mut Context<Self>) {
        let found = self.hover_at.and_then(|at| self.link_at(at, cx));
        self.set_hover(found, cx);
    }

    fn set_hover(&mut self, hover: Option<Hover>, cx: &mut Context<Self>) {
        if self.hover != hover {
            self.hover = hover;
            cx.notify();
        }
    }

    fn link_at(&mut self, at: Point<Pixels>, cx: &mut Context<Self>) -> Option<Hover> {
        let inside = at - self.origin();
        let grid = size(self.metrics.width * self.frame.cols as f32, self.metrics.height * self.frame.lines.len() as f32);
        if self.frame.lines.is_empty() || !Bounds::new(Point::default(), grid).contains(&inside) {
            return None;
        }
        let cell = self.cell_at(at);
        let engine = self.session.shared.engine.lock();
        let found = engine.hyperlink(cell).map(|address| {
            // Its cells in this line, so that the pointer stays on one link while it moves along it.
            let same = |x: &usize| engine.hyperlink(At { x: *x, y: cell.y }).as_deref() == Some(address.as_str());
            let from = (0..cell.x).rev().take_while(same).last().unwrap_or(cell.x);
            let to = (cell.x + 1..self.frame.cols).take_while(same).last().unwrap_or(cell.x);
            (address, At { x: from, y: cell.y }, At { x: to, y: cell.y })
        });
        drop(engine);
        if let Some((address, from, to)) = found {
            // A program's own address may be anything; only a web page or a file is opened.
            let is_url = links::is_url(&address);
            let link = Hover { text: address, is_url, from, to };
            return if is_url || link.text.starts_with("file:") && self.exists(&link.text, cx) { Some(link) } else { None };
        }
        let (text, cells, is_cut_before, is_cut_after) = self.unwrapped(cell.y);
        let offset = cells.iter().position(|place| *place == cell)?;
        let found = links::find(&text).into_iter().filter(|link| link.start <= offset && offset < link.end);
        // The shortest reading that is a file, unless a longer one is.
        found.filter(|link| !(link.start == 0 && is_cut_before || link.end == text.len() && is_cut_after)).find_map(|link| {
            let is_url = link.kind == links::Kind::Url;
            (is_url || self.exists(&link.text, cx)).then(|| Hover { text: link.text, is_url, from: cells[link.start], to: cells[link.end - 1] })
        })
    }

    fn target(&self, text: &str, cx: &App) -> Option<links::Target> {
        links::resolve(text, self.place.folder(), &self.live.read(cx).machine(&self.thread).host)
    }

    /// Whether a path is a file or folder there. Asks the server the first time.
    fn exists(&mut self, text: &str, cx: &mut Context<Self>) -> bool {
        let live = self.live.read(cx);
        if !live.may(&self.thread, "orchestration:operate") || !live.may(&self.thread, "filesystem:read") {
            return false;
        }
        if let Some(known) = self.known.get(text) {
            return known.unwrap_or(false);
        }
        let Some(target) = self.target(text, cx) else { return false };
        self.known.insert(text.into(), None);
        let environment = self.place.environment.clone();
        let asked = self.live.read(cx).handle().spawn(async move {
            let found = environment.call::<FilesystemGetMetadata>(&FilesystemGetMetadataInput { paths: vec![target.path] }).await.ok()?;
            Some(matches!(found.entries.first(), Some(Some(_))))
        });
        let text = text.to_owned();
        cx.spawn(async move |this, cx| {
            let found = asked.await.ok().flatten();
            let _ = this.update(cx, |this, cx| {
                match found {
                    Some(found) => drop(this.known.insert(text, Some(found))),
                    None => drop(this.known.remove(&text)),
                }
                if found == Some(true) {
                    this.refresh_hover(cx);
                }
            });
        })
        .detach();
        false
    }

    fn open_link(&mut self, link: &Hover, cx: &mut Context<Self>) {
        if link.is_url {
            let environment = crate::model::split(&self.thread).0.to_owned();
            return self.live.update(cx, |live, cx| live.open_link(&environment, &link.text, cx));
        }
        let Some(target) = self.target(&link.text, cx) else { return };
        let Some(editor) = self.live.read(cx).machine(&self.thread).editors.first().cloned() else {
            return self.session.shared.say("No available editors found.");
        };
        let mut input = LaunchEditorInput::new(target.path, EditorId::from(editor.as_str()));
        input.position = target.line.and_then(|line| serde_json::from_value(serde_json::json!({ "line": line, "column": target.column })).ok());
        input.project_root = Some(self.place.folder().to_owned());
        let (environment, shared) = (self.place.environment.clone(), self.session.shared.clone());
        self.live.read(cx).handle().spawn(async move {
            if let Err(error) = environment.call::<ShellOpenInEditor>(&input).await {
                shared.say(&server::describe(&error));
            }
        });
    }

    // Search

    fn open_find(&mut self, _: &FindInTerminal, window: &mut Window, cx: &mut Context<Self>) {
        if self.find.is_none() {
            let input = cx.new(|cx| InputState::new(window, cx).placeholder("Find in terminal"));
            let changes = cx.subscribe_in(&input, window, |this, input, event, _, cx| match event {
                InputEvent::Change => {
                    let query = input.read(cx).value().to_string();
                    this.search(query, cx);
                }
                InputEvent::PressEnter { shift, .. } => this.step_find(!*shift, cx),
                _ => {}
            });
            self.find = Some(Find { input, query: String::new(), matches: vec![], active: None, _changes: changes });
        }
        if let Some(find) = &self.find {
            find.input.focus_handle(cx).focus(window, cx);
        }
        cx.notify();
    }

    fn matches(&self, query: &str) -> Vec<Match> {
        let all = self.session.shared.engine.lock().all_text();
        all.map(|(text, start)| find::find(query, &text, start.y)).unwrap_or_default()
    }

    fn search(&mut self, query: String, cx: &mut Context<Self>) {
        let matches = self.matches(&query);
        let Some(find) = &mut self.find else { return };
        let was_active = find.active.is_some();
        // The newest match first, nearest the prompt.
        (find.query, find.active, find.matches) = (query, matches.len().checked_sub(1), matches);
        match find.active.map(|active| find.matches[active].clone()) {
            Some(found) => self.reveal(&found, cx),
            None if was_active => self.deselect(cx),
            None => cx.notify(),
        }
    }

    fn step_find(&mut self, forward: bool, cx: &mut Context<Self>) {
        let Some(query) = self.find.as_ref().map(|find| find.query.clone()).filter(|query| !query.is_empty()) else { return };
        let matches = self.matches(&query);
        let Some(find) = &mut self.find else { return };
        find.active = find::step(&matches, find.active.map(|active| &find.matches[active]), forward);
        find.matches = matches;
        if let Some(found) = find.active.map(|active| find.matches[active].clone()) {
            self.reveal(&found, cx);
        }
        cx.notify();
    }

    /// Selects a match and scrolls it to the middle unless it is in view.
    fn reveal(&mut self, found: &Match, cx: &mut Context<Self>) {
        let mut engine = self.session.shared.engine.lock();
        let scroll = engine.scroll();
        if !(scroll.offset..scroll.offset + scroll.rows).contains(&found.row) {
            engine.scroll_to(found.row.saturating_sub(scroll.rows / 2).min(scroll.total.saturating_sub(scroll.rows)));
        }
        let frame = engine.frame();
        let Some(line) = found.row.checked_sub(frame.scroll.offset).and_then(|row| frame.lines.get(row)) else { return };
        let (mut text, mut ends) = (String::new(), None);
        for (x, cell) in line.cells.iter().enumerate() {
            let from = text.len();
            cell.push_text(&mut text);
            if text.len() > found.start && from < found.end && text.len() > from {
                ends = Some((ends.map_or(x, |(first, _)| first), x));
            }
        }
        if let Some((first, last)) = ends {
            engine.select(At { x: first, y: found.row }, At { x: last, y: found.row });
        }
        drop(engine);
        cx.notify();
    }

    fn close_find(&mut self, _: &CloseFind, window: &mut Window, cx: &mut Context<Self>) {
        // A selected match would turn the next Ctrl+C into a copy.
        if self.find.take().is_some_and(|find| find.active.is_some()) {
            self.deselect(cx);
        }
        self.focus.focus(window, cx);
        cx.notify();
    }

    /// Lies over the buttons in the same corner.
    fn find_bar(&self, cx: &mut Context<Self>) -> Option<impl IntoElement> {
        let find = self.find.as_ref()?;
        let colors = cx.theme().colors;
        let (count, has_none) = (find.matches.len(), find.matches.is_empty());
        let words = if find.query.is_empty() { String::new() } else if has_none { "No results".into() } else { format!("{}/{count}", find.active.map_or(0, |active| active + 1)) };
        let button = |id: &'static str, icon: IconName, label: &'static str| Button::new(id).ghost().xsmall().icon(icon).accessibility_label(label).tooltip(label);
        Some(
            h_flex()
                .id("terminal-find")
                .key_context("TerminalFind")
                .role(Role::Search)
                .aria_label("Find in terminal")
                .occlude()
                .absolute()
                .top_2()
                .right_2()
                .gap_1()
                .p_1()
                .rounded(px(8.))
                .border_1()
                .border_color(colors.border)
                .bg(colors.popover)
                .font_family(cx.theme().font_family.clone())
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .child(div().w(px(180.)).child(Input::new(&find.input).xsmall().appearance(false).aria_label("Find in terminal")))
                .child(div().id("terminal-find-count").role(Role::Status).aria_label(words.clone()).min_w(px(40.)).text_xs().text_color(colors.muted_foreground).child(words))
                .child(button("terminal-find-previous", IconName::ChevronUp, "Previous match").disabled(has_none).on_click(cx.listener(|this, _, _, cx| this.step_find(false, cx))))
                .child(button("terminal-find-next", IconName::ChevronDown, "Next match").disabled(has_none).on_click(cx.listener(|this, _, _, cx| this.step_find(true, cx))))
                .child(button("terminal-find-close", IconName::Close, "Close find").on_click(cx.listener(|this, _, window, cx| this.close_find(&CloseFind, window, cx)))),
        )
    }

    /// The text in view.
    #[cfg(feature = "bench")]
    pub fn text(&self) -> String {
        let mut text = String::new();
        for line in &self.frame.lines {
            line.cells.iter().for_each(|cell| cell.push_text(&mut text));
            text.truncate(text.trim_end_matches(' ').len());
            text.push('\n');
        }
        text.truncate(text.trim_end().len());
        text
    }

    pub(super) fn cursor(&self) -> Option<Cursor> {
        self.frame.cursor
    }
}

impl Render for Surface {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (has_selection, may_type) = (self.has_selection(), self.may_type(cx));
        let is_alternate = self.session.shared.engine.lock().is_alternate_screen();
        // A binding applies only where its context does, so a key means the program's own thing elsewhere.
        let mut context = KeyContext::new_with_defaults(cx.platform_info().os);
        context.add("Terminal");
        if has_selection {
            context.add("TerminalSelection");
        }
        if !is_alternate {
            context.add("TerminalHistory");
        }
        // A program can give a link any text, so an empty element over it tells the address.
        let link = self.hover.as_ref().filter(|hover| hover.is_url).map(|hover| {
            let (width, height, origin) = (self.metrics.width, self.metrics.height, self.origin() - self.bounds.origin);
            let (left, right) = if hover.from.y == hover.to.y { (hover.from.x, hover.to.x + 1) } else { (0, self.frame.cols) };
            let address = hover.text.clone();
            div()
                .id(ElementId::Name(format!("link-{}-{}-{address}", hover.from.x, hover.from.y).into()))
                .absolute()
                .left(origin.x + width * left as f32)
                .top(origin.y + height * hover.from.y as f32)
                .w(width * (right - left) as f32)
                .h(height * (hover.to.y - hover.from.y + 1) as f32)
                .tooltip(move |window, cx| crate::links::tooltip(&address, window, cx))
        });
        let node = div()
            .id("terminal")
            .relative()
            .size_full()
            .track_focus(&self.focus)
            .key_context(context)
            .role(Role::Terminal)
            .aria_label(self.label.clone())
            .on_key_up(cx.listener(|this, event: &KeyUpEvent, _, _| this.key_up(&event.keystroke)))
            .on_action(cx.listener(Self::copy))
            .on_action(cx.listener(Self::paste))
            .on_action(cx.listener(Self::select_all))
            .on_action(cx.listener(Self::jump_to_latest))
            .on_action(cx.listener(Self::add_to_chat))
            .on_action(cx.listener(Self::open_find))
            .on_action(cx.listener(|this, _: &super::PageUp, _, cx| this.page(-1, cx)))
            .on_action(cx.listener(|this, _: &super::PageDown, _, cx| this.page(1, cx)))
            .on_action(cx.listener(|this, _: &super::JumpToStart, _, cx| this.page(isize::MIN, cx)))
            .child(super::paint::Grid(cx.entity()))
            .children(link);
        let node = if window.is_a11y_active() {
            let rows = self.reader_rows(window.scale_factor());
            node.a11y_synthetic_children(move |builder| rows.push(builder))
        } else {
            node
        };
        let menu = node.context_menu(move |menu, _, _| {
            menu.menu_with_disabled("Add to chat", Box::new(AddToChat), !has_selection)
                .menu_with_disabled("Copy", Box::new(Copy), !has_selection)
                .menu_with_disabled("Paste", Box::new(Paste), !may_type)
                .menu("Select all", Box::new(SelectAll))
                .menu("Jump to latest", Box::new(JumpToLatest))
                .separator()
                .menu("Find in terminal", Box::new(FindInTerminal))
                .menu("Rename…", Box::new(super::Rename))
                .menu_with_disabled("Restart Terminal", Box::new(super::Restart), !may_type)
        });
        div().relative().size_full().overflow_hidden().track_focus(&self.area).on_action(cx.listener(Self::close_find)).child(menu).children(self.find_bar(cx).map(deferred))
    }
}

/// The system's input method composes at the cursor. The terminal has no text of its own to edit.
impl EntityInputHandler for Surface {
    fn text_for_range(&mut self, _: Range<usize>, _: &mut Option<Range<usize>>, _: &mut Window, _: &mut Context<Self>) -> Option<String> {
        None
    }

    fn selected_text_range(&mut self, _: bool, _: &mut Window, _: &mut Context<Self>) -> Option<UTF16Selection> {
        let end = self.marked.encode_utf16().count();
        Some(UTF16Selection { range: end..end, reversed: false })
    }

    fn marked_text_range(&self, _: &mut Window, _: &mut Context<Self>) -> Option<Range<usize>> {
        (!self.marked.is_empty()).then(|| 0..self.marked.encode_utf16().count())
    }

    fn unmark_text(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        let text = std::mem::take(&mut self.marked);
        if !text.is_empty() {
            self.type_text(&text, cx);
        }
    }

    fn replace_text_in_range(&mut self, _: Option<Range<usize>>, text: &str, _: &mut Window, cx: &mut Context<Self>) {
        self.marked.clear();
        self.type_text(&text.replace("\r\n", "\r").replace('\n', "\r"), cx);
    }

    fn replace_and_mark_text_in_range(&mut self, _: Option<Range<usize>>, text: &str, _: Option<Range<usize>>, window: &mut Window, cx: &mut Context<Self>) {
        self.marked = text.into();
        window.invalidate_character_coordinates();
        cx.notify();
    }

    fn bounds_for_range(&mut self, _: Range<usize>, _: Bounds<Pixels>, window: &mut Window, cx: &mut Context<Self>) -> Option<Bounds<Pixels>> {
        let mut bounds = self.cell_bounds(self.frame.cursor?.at, 1);
        if cfg!(windows) {
            // See the message box: Windows gets only the middle of this box and puts its list there.
            let bottom = window.display(cx).map_or(px(0.), |display| display.bounds().bottom());
            let above = bottom - window.bounds().top() - bounds.bottom() < px(280.);
            bounds.origin.y += if above { -bounds.size.height / 2. } else { bounds.size.height / 2. };
        }
        Some(bounds)
    }

    fn character_index_for_point(&mut self, _: Point<Pixels>, _: &mut Window, _: &mut Context<Self>) -> Option<usize> {
        None
    }

    fn accepts_text_input(&self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        self.focus.is_focused(window) && self.may_type(cx)
    }
}
