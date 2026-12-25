//! Read-only rows for what no editor should hold: very large text and bytes that are no text.
use gpui_kit::{
    assets::IconName,
    base::input::{InputEvent, InputState},
    component::{ActiveTheme as _, Disableable as _, Icon, Sizable as _, button::{Button, ButtonVariants as _}, h_flex, input::Input, scroll::{Scrollbar, ScrollbarAxis}, v_flex},
    prelude::FluentBuilder as _,
    *,
};
use rs3_core::files::{Excerpt, LineIndex};
use std::{ops::Range, sync::Arc, time::Duration};

actions!(plain, [Copy, SelectAll, NextMatch, PreviousMatch, CloseFind]);

const LINE: Pixels = px(20.);
/// A longer line is cut where it is drawn. Copying takes all of it.
const DRAWN: usize = 2000;
const FOUND: usize = 100_000;

pub fn init(cx: &mut App) {
    crate::keys::local("files.plain.Copy.ctrl+c", "ctrl+c", "PlainFile", Copy, cx);
    crate::keys::local("files.plain.SelectAll.ctrl+a", "ctrl+a", "PlainFile", SelectAll, cx);
    crate::keys::local("files.plain.CloseFind.escape", "escape", "PlainFile", CloseFind, cx);
    crate::keys::local("files.plain.NextMatch.enter", "enter", "PlainFind", NextMatch, cx);
    crate::keys::local("files.plain.PreviousMatch.shift+enter", "shift+enter", "PlainFind", PreviousMatch, cx);
    crate::keys::local("files.plain.NextMatch.f3", "f3", "PlainFile", NextMatch, cx);
    crate::keys::local("files.plain.PreviousMatch.shift+f3", "shift+f3", "PlainFile", PreviousMatch, cx);
}

pub enum Body {
    Text { text: Arc<str>, lines: Arc<LineIndex> },
    Bytes(Arc<[u8]>),
}

pub struct Quoted(pub Excerpt);

/// Lines of text, or rows of 16 bytes.
pub struct Plain {
    path: String,
    body: Body,
    /// The first and the last chosen row, in the order they were chosen.
    chosen: Option<(usize, usize)>,
    query: Entity<InputState>,
    is_finding: bool,
    /// Where the query was found, as places in the text.
    found: Arc<Vec<usize>>,
    current: usize,
    find: Task<()>,
    scroll: UniformListScrollHandle,
    focus: FocusHandle,
    _query: Subscription,
}

impl EventEmitter<Quoted> for Plain {}

impl Focusable for Plain {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Plain {
    pub fn new(path: String, body: Body, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let query = cx.new(|cx| InputState::new(window, cx).placeholder("Find"));
        let changes = cx.subscribe(&query, |this, _, event, cx| {
            if matches!(event, InputEvent::Change) {
                this.search(cx);
            }
        });
        Self {
            path,
            body,
            chosen: None,
            query,
            is_finding: false,
            found: Arc::default(),
            current: 0,
            find: Task::ready(()),
            scroll: UniformListScrollHandle::new(),
            focus: cx.focus_handle(),
            _query: changes,
        }
    }

    pub fn count(&self) -> usize {
        match &self.body {
            Body::Text { lines, .. } => lines.count,
            Body::Bytes(bytes) => bytes.len().div_ceil(16),
        }
    }

    pub fn is_text(&self) -> bool {
        matches!(self.body, Body::Text { .. })
    }

    /// Shows a line, counted from 1.
    pub fn show_line(&mut self, line: usize, cx: &mut Context<Self>) {
        let row = line.max(1).min(self.count().max(1)) - 1;
        self.chosen = Some((row, row));
        self.scroll.scroll_to_item(row, ScrollStrategy::Center);
        cx.notify();
    }

    pub fn open_find(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.is_text() {
            self.is_finding = true;
            self.query.update(cx, |query, cx| {
                query.focus(window, cx);
                query.select_all(window, cx);
            });
            cx.notify();
        }
    }

    fn close_find(&mut self, _: &CloseFind, window: &mut Window, cx: &mut Context<Self>) {
        self.is_finding = false;
        self.focus.focus(window, cx);
        cx.notify();
    }

    fn search(&mut self, cx: &mut Context<Self>) {
        let Body::Text { text, .. } = &self.body else { return };
        let (text, query) = (text.clone(), self.query.read(cx).value().to_string());
        self.find = cx.spawn(async move |this, cx| {
            cx.background_executor().timer(Duration::from_millis(150)).await;
            let found = cx.background_spawn(async move {
                match regex::RegexBuilder::new(&regex::escape(&query)).case_insensitive(true).build() {
                    Ok(pattern) if !query.is_empty() => pattern.find_iter(&text).take(FOUND).map(|found| found.start()).collect(),
                    _ => vec![],
                }
            });
            let found = found.await;
            let _ = this.update(cx, |this, cx| {
                (this.found, this.current) = (Arc::new(found), 0);
                this.show_match(cx);
            });
        });
    }

    fn show_match(&mut self, cx: &mut Context<Self>) {
        if let (Body::Text { text, lines }, Some(at)) = (&self.body, self.found.get(self.current)) {
            let line = lines.line_at(text, *at);
            self.show_line(line + 1, cx);
        }
        cx.notify();
    }

    fn step(&mut self, by: isize, cx: &mut Context<Self>) {
        if !self.found.is_empty() {
            self.current = (self.current as isize + by).rem_euclid(self.found.len() as isize) as usize;
            self.show_match(cx);
        }
    }

    fn rows(&self) -> Option<Range<usize>> {
        self.chosen.map(|(from, to)| from.min(to)..from.max(to) + 1)
    }

    /// The chosen lines whole, as they are in the file.
    fn copied(&self) -> Option<String> {
        let rows = self.rows()?;
        Some(match &self.body {
            Body::Text { text, lines } => text[lines.line(text, rows.start).start..lines.line(text, rows.end - 1).end].to_owned(),
            Body::Bytes(bytes) => rows.map(|row| hex(bytes, row)).collect::<Vec<_>>().join("\n"),
        })
    }

    pub fn quote(&mut self, cx: &mut Context<Self>) {
        if let (Body::Text { text, lines }, Some(rows)) = (&self.body, self.rows()) {
            // `Excerpt::new` reads from the start, so it gets these lines only.
            let part = &text[lines.line(text, rows.start).start..lines.line(text, rows.end - 1).end];
            let mut excerpt = Excerpt::new(&self.path, part, (1, rows.len()), "");
            (excerpt.first, excerpt.last) = (rows.start + 1, rows.end);
            cx.emit(Quoted(excerpt));
        }
    }

    fn key(&mut self, event: &KeyDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        let count = self.count();
        if count == 0 || !self.focus_is_here(event) {
            return;
        }
        let at = self.chosen.map_or(0, |(_, to)| to);
        let page = 20;
        let to = match event.keystroke.key.as_str() {
            "up" => at.saturating_sub(1),
            "down" => at + 1,
            "pageup" => at.saturating_sub(page),
            "pagedown" => at + page,
            "home" => 0,
            "end" => count - 1,
            _ => return,
        };
        let to = to.min(count - 1);
        let from = if event.keystroke.modifiers.shift { self.chosen.map_or(to, |(from, _)| from) } else { to };
        self.chosen = Some((from, to));
        self.scroll.scroll_to_item(to, ScrollStrategy::Nearest);
        cx.stop_propagation();
        cx.notify();
    }

    fn focus_is_here(&self, event: &KeyDownEvent) -> bool {
        !event.keystroke.modifiers.control && !event.keystroke.modifiers.alt && !event.keystroke.modifiers.platform
    }

    fn row(&self, row: usize, cx: &mut Context<Self>) -> AnyElement {
        let colors = cx.theme().colors;
        let digits = self.count().to_string().len();
        let (label, text) = match &self.body {
            Body::Text { text, lines } => {
                let mut range = lines.line(text, row);
                let is_cut = range.len() > DRAWN;
                range.end = text.floor_char_boundary(range.end.min(range.start + DRAWN));
                (format!("{:>digits$}", row + 1), format!("{}{}", text[range].replace('\t', "    "), if is_cut { "…" } else { "" }))
            }
            Body::Bytes(bytes) => (format!("{:08x}", row * 16), hex(bytes, row)),
        };
        let is_chosen = self.rows().is_some_and(|rows| rows.contains(&row));
        h_flex()
            .id(row)
            .role(Role::ListItem)
            .aria_label(format!("{}: {text}", label.trim()))
            .h(LINE)
            .px_3()
            .gap_4()
            .whitespace_nowrap()
            .when(is_chosen, |line| line.bg(colors.selection))
            .child(div().flex_none().text_color(colors.muted_foreground).child(label))
            .child(div().flex_none().child(text))
            .on_mouse_down(MouseButton::Left, cx.listener(move |this, event: &MouseDownEvent, window, cx| {
                this.focus.focus(window, cx);
                let from = if event.modifiers.shift { this.chosen.map_or(row, |(from, _)| from) } else { row };
                this.chosen = Some((from, row));
                cx.notify();
            }))
            .on_mouse_move(cx.listener(move |this, event: &MouseMoveEvent, _, cx| {
                if event.pressed_button == Some(MouseButton::Left) && let Some((from, to)) = this.chosen && to != row {
                    this.chosen = Some((from, row));
                    cx.notify();
                }
            }))
            .into_any_element()
    }
}

/// 16 bytes as numbers and as the letters they may be.
fn hex(bytes: &[u8], row: usize) -> String {
    let part = &bytes[row * 16..bytes.len().min(row * 16 + 16)];
    let numbers: Vec<String> = part.iter().map(|byte| format!("{byte:02x}")).collect();
    let letters: String = part.iter().map(|byte| if byte.is_ascii_graphic() || *byte == b' ' { *byte as char } else { '·' }).collect();
    format!("{:<48} {letters}", numbers.join(" "))
}

impl Render for Plain {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let colors = cx.theme().colors;
        let mono = cx.theme().mono_font_family.clone();
        let button = |id: &'static str, icon: IconName, label: &'static str| Button::new(id).ghost().xsmall().icon(icon).accessibility_label(label).tooltip(label);
        let none = self.found.is_empty();
        let status = match self.found.len() {
            0 if self.query.read(cx).value().is_empty() => String::new(),
            0 => "No results".into(),
            count => format!("{}/{count}{}", self.current + 1, if count == FOUND { "+" } else { "" }),
        };
        let find = self.is_finding.then(|| {
            h_flex()
                .key_context("PlainFind")
                .flex_none()
                .px_2()
                .py_1()
                .gap_1()
                .border_b_1()
                .border_color(colors.border)
                .child(div().flex_1().child(Input::new(&self.query).small().aria_label("Find in file")))
                .child(div().id("found").role(Role::Status).aria_label(status.clone()).text_xs().text_color(colors.muted_foreground).child(status))
                .child(button("previous", IconName::ChevronUp, "Previous match").disabled(none).on_click(cx.listener(|this, _, _, cx| this.step(-1, cx))))
                .child(button("next", IconName::ChevronDown, "Next match").disabled(none).on_click(cx.listener(|this, _, _, cx| this.step(1, cx))))
                .child(button("close", IconName::Close, "Close").on_click(cx.listener(|this, _, window, cx| this.close_find(&CloseFind, window, cx))))
        });
        // The list is as wide as this row, so that sideways scrolling reaches the end of it.
        let widest = match &self.body {
            Body::Text { lines, .. } => Some(lines.longest),
            Body::Bytes(_) => None,
        };
        let list = uniform_list("rows", self.count(), cx.processor(|this, range: Range<usize>, _, cx| range.map(|row| this.row(row, cx)).collect()))
            .with_horizontal_sizing_behavior(ListHorizontalSizingBehavior::Unconstrained)
            .with_width_from_item(widest)
            .size_full()
            .track_scroll(&self.scroll);
        let label = if self.is_text() { "File contents" } else { "File bytes" };
        v_flex()
            .size_full()
            .key_context("PlainFile")
            .on_action(cx.listener(|this, _: &Copy, _, cx| {
                if let Some(text) = this.copied() {
                    cx.write_to_clipboard(ClipboardItem::new_string(text));
                }
            }))
            .on_action(cx.listener(|this, _: &SelectAll, _, cx| {
                this.chosen = this.count().checked_sub(1).map(|last| (0, last));
                cx.notify();
            }))
            .on_action(cx.listener(|this, _: &NextMatch, _, cx| this.step(1, cx)))
            .on_action(cx.listener(|this, _: &PreviousMatch, _, cx| this.step(-1, cx)))
            .on_action(cx.listener(Self::close_find))
            .children(find)
            .child(
                div()
                    .id("plain")
                    .role(Role::List)
                    .aria_label(label)
                    .track_focus(&self.focus)
                    .tab_index(0)
                    .on_key_down(cx.listener(Self::key))
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .font_family(mono)
                    .text_size(cx.theme().mono_font_size)
                    .child(list)
                    .child(Scrollbar::new(&self.scroll).axis(ScrollbarAxis::Both)),
            )
            .when(self.is_text() && self.chosen.is_some(), |view| {
                view.child(
                    h_flex().flex_none().px_2().py_1().border_t_1().border_color(colors.border).child(
                        Button::new("quote").ghost().xsmall().icon(Icon::new(IconName::Quote)).label("Quote selection in composer").on_click(cx.listener(|this, _, _, cx| this.quote(cx))),
                    ),
                )
            })
    }
}
