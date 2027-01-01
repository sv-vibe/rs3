use super::*;
use super::item::{Block, Body, State, Step, Text, Tone, User};
use crate::{
    app::{self, Shell},
    model::{Change, Content, Edit, Environment, Link, Thread},
};
use gpui_kit::{base::Root, test::{TestEventExt as _, TestQueryExt as _, TestWindowExt as _}};
// The glob above also brings in a macro named `test`.
use core::prelude::v1::test;
use std::ops::{Deref, DerefMut};

static REPLY: &str = include_str!("reply.md");

/// The whole window, headless.
struct Ui<'a> {
    cx: &'a mut TestAppContext,
    window: AnyWindowHandle,
    shell: Entity<Shell>,
}

impl Deref for Ui<'_> {
    type Target = TestAppContext;
    fn deref(&self) -> &TestAppContext {
        self.cx
    }
}

impl DerefMut for Ui<'_> {
    fn deref_mut(&mut self) -> &mut TestAppContext {
        self.cx
    }
}

impl<'a> Ui<'a> {
    fn new(threads: &[(&str, Vec<Item>)], cx: &'a mut TestAppContext) -> Self {
        cx.update(|cx| {
            gpui_kit::init(cx);
            app::init(cx);
        });
        let model = Model {
            threads: threads.iter().map(|(id, _)| Thread { id: id.to_string().into(), title: format!("Thread {id}").into(), ..Default::default() }).collect(),
            environments: vec![Environment { id: "".into(), label: "This computer".into(), address: "".into(), link: Link::Connected, has_threads: true }],
            contents: threads.iter().map(|(id, items)| (id.to_string().into(), Content { items: items.clone(), ..Default::default() })).collect(),
            ..Default::default()
        };
        let mut shell = None;
        let window = cx.open_window(size(px(1100.), px(780.)), |window, cx| {
            let view = cx.new(|cx| Shell::new(model, None, window, cx));
            shell = Some(view.clone());
            Root::new(view, window, cx)
        });
        let mut ui = Ui { cx, window: window.into(), shell: shell.unwrap() };
        ui.window(|window, _| window.activate_window());
        ui.open(threads[0].0);
        ui.frame();
        ui
    }

    fn window<R>(&mut self, act: impl FnOnce(&mut Window, &mut App) -> R) -> R {
        let result = self.cx.update_window(self.window, |_, window, cx| act(window, cx)).unwrap();
        self.cx.run_until_parked();
        result
    }

    /// Draws. The headless window never asks for a next frame, so what waits for one is run here.
    fn frame(&mut self) {
        self.window(|window, cx| window.render_frame(cx));
        let timeline = self.shell.read_with(self.cx, |shell, _| shell.timeline.clone());
        if timeline.read_with(self.cx, |timeline, _| timeline.autoscrolling) {
            self.window(|window, cx| timeline.update(cx, |timeline, cx| timeline.autoscroll(window, cx)));
        }
        self.window(|window, cx| window.render_frame(cx));
    }

    fn timeline<R>(&mut self, act: impl FnOnce(&mut Timeline, &mut Context<Timeline>) -> R) -> R {
        let timeline = self.shell.read_with(self.cx, |shell, _| shell.timeline.clone());
        timeline.update(self.cx, act)
    }

    fn press(&mut self, key: &str) {
        self.window(|window, cx| window.press(key, cx));
        self.frame();
    }

    fn draft(&mut self) -> String {
        self.shell.read_with(self.cx, |shell, cx| shell.composer.read(cx).input.read(cx).value().to_string())
    }

    fn open(&mut self, thread: &str) {
        let (shell, thread) = (self.shell.clone(), SharedString::from(thread.to_owned()));
        self.window(|window, cx| shell.update(cx, |shell, cx| shell.open(thread, window, cx)));
        self.frame();
    }

    /// Changes the items of thread "a", as an update from a server does.
    fn edit(&mut self, edit: Edit) {
        let model = self.shell.read_with(self.cx, |shell, _| shell.model.clone());
        model.update(self.cx, |model, cx| model.edit(&"a".into(), 0, vec![edit], cx));
        self.cx.run_until_parked();
    }

    /// The point where some text is drawn.
    fn find(&mut self, text: &str) -> Point<Pixels> {
        self.timeline(|timeline, _| {
            let drawn = timeline.drawn.borrow();
            let (row, at) = timeline.rows.iter().enumerate().filter(|(row, _)| drawn.contains_key(row)).find_map(|(row, data)| data.text.find(text).map(|at| (row, at))).expect(text);
            let (start, layout) = drawn[&row].cells.iter().rfind(|(start, _)| *start <= at).unwrap();
            layout.position_for_index(at - start).unwrap() + point(px(1.), layout.line_height() / 2.)
        })
    }

    fn click(&mut self, at: Point<Pixels>, count: usize, shift: bool) {
        self.window(|window, cx| {
            let modifiers = Modifiers { shift, ..Default::default() };
            window.dispatch_event(PlatformInput::MouseDown(MouseDownEvent { button: MouseButton::Left, position: at, modifiers, click_count: count, first_mouse: false }), cx);
            window.render_frame(cx);
            window.dispatch_event(PlatformInput::MouseUp(MouseUpEvent { button: MouseButton::Left, position: at, modifiers, click_count: count }), cx);
        });
        self.frame();
    }

    fn selected(&mut self) -> String {
        self.timeline(|timeline, _| timeline.selected_text())
    }

    fn wait(&mut self, ms: u64) {
        self.cx.executor().advance_clock(Duration::from_millis(ms));
        self.cx.run_until_parked();
        self.frame();
    }

    /// Where a row's top is on screen.
    fn top(&mut self, row: usize) -> Option<Pixels> {
        self.timeline(|timeline, _| timeline.drawn.borrow().get(&row).map(|drawn| drawn.bounds.top()))
    }

    fn at_end(&mut self) -> bool {
        self.timeline(|timeline, _| {
            let bottom = timeline.list.viewport_bounds().bottom();
            timeline.list.bounds_for_item(timeline.rows.len()).is_some_and(|end| (end.bottom() - bottom).abs() < px(1.))
        })
    }

    fn wheel(&mut self, by: f32) {
        let at = self.timeline(|timeline, _| timeline.list.viewport_bounds().center());
        self.window(|window, cx| {
            window.dispatch_event(PlatformInput::Scroll(ScrollEvent { position: at, delta: ScrollDelta::Pixels(point(px(0.), px(by))), ..Default::default() }), cx);
        });
        self.frame();
    }
}

fn item(id: String, kind: Of) -> Item {
    Item { id: id.into(), kind, continues: false }
}

fn reply(text: &str, streaming: bool) -> Item {
    item(format!("reply {}", text.len()), Of::Reply { text: Text::Own(text.into()), streaming, meta: None })
}

fn assistant(text: &str) -> Item {
    reply(text, false)
}

fn user(text: &str) -> Item {
    let user = User { message: "".into(), text: text.to_owned().into(), author: None, from: None, delivery: None, attachments: vec![], at: 0, after_own: false, before_own: false, replies: vec![] };
    item(format!("user {text}"), Of::User(user))
}

fn step(output: Option<&str>) -> Item {
    let body = output.map_or(Body::Closed, |text| Body::Open(vec![Block::Code { text: text.into(), language: None, failed: false }]));
    let step = Step { diff: None, fold: Fold::Step("step".into()), question: false, label: "Ran ls".into(), detail: "".into(), icon: "terminal", state: State::Done, tone: Tone::Plain, at: 0, opens: true, body, nested: false, thread: None, origin: ("".into(), "".into()) };
    item("step".into(), Of::Step(step))
}

fn long(name: &str) -> Vec<Item> {
    (0..60).flat_map(|index| [user(&format!("{name} question {index}")), assistant(&format!("Answer {index} with **bold** words"))]).collect()
}

#[gpui_kit::test]
fn copying_everything_reads_as_plain_text(cx: &mut TestAppContext) {
    let mut ui = Ui::new(&[("a", vec![user("Check\nplease"), assistant(REPLY)])], cx);
    let at = ui.find("to confirm");
    ui.click(at, 1, false);
    ui.press("ctrl-a");
    ui.press("ctrl-c");
    let copied = ui.read_from_clipboard().and_then(|item| item.text()).unwrap();
    for expected in [
        "Check\nplease\n\nWhat I checked\n\nI went through the exported helpers and their callers. Most are fine, one is not: parseRange in src/range.ts drops",
        "Findings\n\n1. parseRange treats an open end as exclusive\n  - only \"5-\" style input is affected\n  - callers that pass both ends are correct\n    - including the ones in apps/web\n2. formatRange has",
        "- [x] Fix the open end\n- [ ] Add the missing test\n\n> The range is inclusive on both sides.\n\n> > An open end",
        "Input\tBefore\tAfter\tAffected callers\n1-3\t3\t3\tnone\n5-\t4\t5\tthe pager",
        "The change itself is small:\n\nexport function parseRange(input: string, length: number): [number, number] {\n  const [start, end]",
        "length)];\n}\n\n---\n\nAnd the same rule",
    ] {
        assert!(copied.contains(expected), "missing {expected:?} in:\n{copied}");
    }
}

#[gpui_kit::test]
fn an_untrusted_site_opens_only_once_the_user_agrees(cx: &mut TestAppContext) {
    let text = "See [first page](https://example.com/a), [second page](https://example.com/b) and [look alike](https://example.com@sub.example.com/c).";
    let mut ui = Ui::new(&[("a", vec![assistant(text)])], cx);
    let asks = |ui: &mut Ui| ui.window(|window, _| window.try_find_by_label("Always trust this site").is_some());
    let follow = |ui: &mut Ui, link: &str| {
        let at = ui.find(link);
        ui.click(at, 1, false);
        ui.wait(500);
    };
    let answer = |ui: &mut Ui, label: &str| {
        let at = ui.window(|window, _| window.find_by_label(label).bounds().center());
        ui.click(at, 1, false);
        ui.wait(500);
    };
    follow(&mut ui, "first page");
    assert!(asks(&mut ui));
    answer(&mut ui, "Cancel");
    assert_eq!((asks(&mut ui), ui.opened_url()), (false, None));
    follow(&mut ui, "first page");
    answer(&mut ui, "Open");
    assert_eq!(ui.opened_url().as_deref(), Some("https://example.com/a"));
    follow(&mut ui, "second page");
    assert!(asks(&mut ui), "opening once is not trust");
    answer(&mut ui, "Always trust this site");
    assert_eq!(ui.opened_url().as_deref(), Some("https://example.com/b"));
    follow(&mut ui, "first page");
    assert_eq!((asks(&mut ui), ui.opened_url().as_deref()), (false, Some("https://example.com/a")));
    follow(&mut ui, "look alike");
    assert!(asks(&mut ui), "a subdomain is another site");
    assert_eq!(ui.opened_url().as_deref(), Some("https://example.com/a"));
}

#[gpui_kit::test]
fn reduce_motion_is_saved_and_reset_without_an_environment(cx: &mut TestAppContext) {
    use rs3_core::store::ReducedMotion;
    let mut ui = Ui::new(&[("a", vec![assistant("Hello")])], cx);
    let shell = ui.shell.clone();
    ui.window(|window, cx| shell.update(cx, |shell, cx| shell.show_settings(crate::settings::Page::Appearance, window, cx)));
    ui.wait(500);
    ui.wheel(-5000.);
    let press = |ui: &mut Ui, label: &str| {
        let at = ui.window(|window, _| window.find_by_label(label).bounds().center());
        ui.click(at, 1, false);
        ui.wait(500);
    };
    let chosen = |ui: &mut Ui| ui.window(|_, cx| crate::preferences::get(cx).reduced_motion);
    press(&mut ui, "Reduce motion: System");
    press(&mut ui, "On");
    assert_eq!(chosen(&mut ui), ReducedMotion::Reduce);
    press(&mut ui, "Reset to default: Reduce motion");
    assert_eq!(chosen(&mut ui), ReducedMotion::System);
    ui.window(|window, _| window.find_by_label("Reduce motion: System").bounds());
}

#[gpui_kit::test]
fn clicks_select_words_paragraphs_and_extend(cx: &mut TestAppContext) {
    let text = "First paragraph here.\n\nSecond has `inline code` in it.\n\n```js\nlet a = 1;\nlet b = 2;\n```\n\n| left | right |\n| - | - |\n| one two | three |";
    let mut ui = Ui::new(&[("a", vec![assistant(text)])], cx);
    let word = ui.find("graph here");
    ui.click(word, 2, false);
    assert_eq!(ui.selected(), "paragraph");
    let end = ui.find("has");
    ui.click(end, 1, true);
    assert_eq!(ui.selected(), "paragraph here.\n\nSecond ");
    // Dragging or extending back past the start keeps the word that was double-clicked.
    let before = ui.find("rst");
    ui.click(before, 1, true);
    assert_eq!(ui.selected(), "rst paragraph");
    let code = ui.find("line code");
    ui.click(code, 2, false);
    assert_eq!(ui.selected(), "inline code");
    ui.click(code, 3, false);
    assert_eq!(ui.selected(), "Second has inline code in it.");
    let line = ui.find("b = 2");
    ui.click(line, 3, false);
    assert_eq!(ui.selected(), "let b = 2;");
    let cell = ui.find("two");
    ui.click(cell, 3, false);
    assert_eq!(ui.selected(), "one two");
    ui.press("escape");
    assert_eq!(ui.selected(), "");
}

#[gpui_kit::test]
fn a_drag_selects_rows_the_list_has_dropped(cx: &mut TestAppContext) {
    let mut ui = Ui::new(&[("a", long("Long"))], cx);
    let start = ui.find("Answer 59");
    ui.window(|window, cx| window.pointer_down(start, MouseButton::Left, cx));
    let above = ui.timeline(|timeline, _| timeline.list.viewport_bounds().origin) + point(px(200.), px(-80.));
    ui.window(|window, cx| window.pointer_move(above, Some(MouseButton::Left), cx));
    for _ in 0..60 {
        ui.frame();
    }
    let first = ui.timeline(|timeline, _| *timeline.drawn.borrow().keys().next().unwrap());
    assert!(ui.top(179).is_none(), "the row the drag began in is still drawn");
    ui.window(|window, cx| window.pointer_up(above, MouseButton::Left, cx));
    ui.frame();
    let selected = ui.selected();
    assert!(selected.ends_with("Long question 59"), "{selected:?}");
    let lines = selected.split("\n\n").count();
    // Two of the three rows of a question and its answer have text.
    let most = (180 - first) * 2 / 3 + 1;
    assert!(lines > most - 12 && lines <= most, "{lines} rows from {first}");
    // Nothing keeps scrolling once the pointer is up.
    let top = ui.timeline(|timeline, _| timeline.list.logical_scroll_top());
    ui.frame();
    assert_eq!(ui.timeline(|timeline, _| timeline.list.logical_scroll_top().item_ix), top.item_ix);
}

#[gpui_kit::test]
fn a_live_step_can_disappear_before_the_next_frame(cx: &mut TestAppContext) {
    let mut ui = Ui::new(&[("a", vec![user("Ask"), step(None)])], cx);
    let model = ui.shell.read_with(ui.cx, |shell, _| shell.model.clone());
    model.update(ui.cx, |model, cx| {
        model.edit(&"a".into(), 0, vec![Edit::Splice { at: 2, removed: 0, items: vec![reply("Soon", true)] }], cx);
        model.edit(&"a".into(), 0, vec![Edit::Splice { at: 1, removed: 2, items: vec![assistant("Done")] }], cx);
    });
    ui.frame();
    assert_eq!(ui.timeline(|timeline, _| timeline.sections.len()), 2);
    ui.find("Done");
}

#[gpui_kit::test]
fn a_growing_reply_is_followed_until_the_user_scrolls_up(cx: &mut TestAppContext) {
    let mut ui = Ui::new(&[("a", long("Long"))], cx);
    ui.edit(Edit::Splice { at: 120, removed: 0, items: vec![reply("", true)] });
    let grow = |ui: &mut Ui, rounds: usize| {
        for round in 0..rounds {
            ui.edit(Edit::Append { at: 120, text: format!("Paragraph {round} says something.\n\n") });
            ui.wait(40);
        }
    };
    grow(&mut ui, 40);
    assert!(ui.at_end());

    ui.wheel(300.);
    assert!(!ui.at_end());
    let anchor = ui.timeline(|timeline, _| *timeline.drawn.borrow().keys().nth(3).unwrap());
    let top = ui.top(anchor);
    grow(&mut ui, 40);
    assert_eq!(ui.top(anchor), top, "text that arrives below must not move what is being read");
    assert!(!ui.timeline(|timeline, _| timeline.list.is_following_tail()));

    // Rows below have no height until they come near, so one turn of the wheel cannot reach the end.
    for _ in 0..10 {
        ui.wheel(-500.);
    }
    grow(&mut ui, 10);
    assert!(ui.at_end());

    let whole = ui.shell.read_with(ui.cx, |shell, cx| shell.model.read(cx).items("a")[120].clone());
    let Of::Reply { text, .. } = whole.kind else { panic!() };
    ui.edit(Edit::Splice { at: 120, removed: 1, items: vec![assistant(&text)] });
    for _ in 0..200 {
        ui.wait(40);
    }
    assert!(ui.timeline(|timeline, _| timeline.revealing.is_none()), "a finished reply must leave no timer running");
    let shown = ui.timeline(|timeline, _| timeline.rows.last().unwrap().text.clone());
    assert_eq!(shown, "Paragraph 9 says something.");
}

/// However a reply is cut into chunks, it ends as the same rows, and rows above its last block never change.
#[test]
fn reparsing_the_tail_matches_parsing_the_whole() {
    let whole = markdown::parse(REPLY, false).rows;
    for size in [1, 7, 50, 333] {
        let mut section = Section { revealed: EVERYTHING, ..Default::default() };
        let mut at = 0;
        while at < REPLY.len() {
            at = REPLY.ceil_char_boundary((at + size).min(REPLY.len()));
            let settled = section.rows[..section.tail.1].to_vec();
            section.rebuild(&reply(&REPLY[..at], true));
            for (index, row) in settled.iter().enumerate() {
                assert!(Rc::ptr_eq(row, &section.rows[index]), "row {index} was rebuilt at byte {at}");
                assert_eq!(**row, whole[index], "row {index} settled wrongly by byte {at}");
            }
        }
        section.rebuild(&assistant(REPLY));
        assert_eq!(section.rows.len(), whole.len());
        assert!(section.rows.iter().zip(&whole).all(|(a, b)| **a == *b));
    }
}

#[test]
fn formulas_and_notes_are_read_around_code() {
    let rows = markdown::parse("Sum \\(x^2\\) and $y$.[^a]\n\n```sh\necho '\\(x\\)'\n```\n\n\\[z\\]\n\n[^a]: Note.", false).rows;
    assert_eq!(rows[0].formulas.iter().map(|(_, formula)| formula.source.as_ref()).collect::<Vec<_>>(), ["\\(x^2\\)", "$y$"]);
    assert_eq!(rows[1].text, "echo '\\(x\\)'");
    assert!(matches!(&rows[2].kind, Kind::Formula(formula) if formula.source == "\\[z\\]"));
    assert_eq!((rows[3].text.as_ref(), rows[3].anchor.as_deref()), ("Note. ↩", Some("fn-1")));
}

/// Markup that has only half arrived is held back or closed, so it never flashes as something else.
#[test]
fn half_received_markup_is_not_shown() {
    let shown = |source: &str| markdown::parse(&markdown::settled(source), false).rows.iter().map(|row| row.text.to_string()).collect::<Vec<_>>().join("|");
    assert_eq!(shown("some **bol"), "some bol");
    assert_eq!(shown("some *"), "some");
    assert_eq!(shown("run `npm te"), "run npm te");
    assert_eq!(shown("see [the docs](https://exa"), "see");
    assert_eq!(shown("Here:\n-"), "Here:");
    assert_eq!(shown("Here:\n\n``"), "Here:");
    assert_eq!(shown("| a | b |\n| -"), "");
    assert_eq!(shown("2*3 is six"), "2*3 is six");
}

#[gpui_kit::test]
fn drafts_stay_with_their_thread_and_come_back_when_a_send_fails(cx: &mut TestAppContext) {
    let mut ui = Ui::new(&[("a", long("A")), ("b", vec![])], cx);
    ui.window(|window, cx| window.input("first", cx));
    ui.press("shift-enter");
    ui.window(|window, cx| window.input("second", cx));
    assert_eq!(ui.draft(), "first\nsecond");
    ui.open("b");
    assert_eq!(ui.draft(), "");
    ui.open("a");
    assert_eq!(ui.draft(), "first\nsecond");
    let record = serde_json::json!({ "version": 1, "kind": "response", "contextId": "response_one", "label": "An answer", "itemId": "item", "citation": { "version": 1, "environmentId": "e", "threadId": "a", "messageId": "one", "text": "An answer", "start": 0, "end": 9, "prefix": "", "suffix": "" } });
    let composer = ui.shell.read_with(ui.cx, |shell, _| shell.composer.clone());
    ui.window(|window, cx| composer.update(cx, |composer, cx| composer.reply(record.clone(), window, cx)));
    // No server stands behind this environment, so nothing is sent.
    ui.press("enter");
    ui.frame();
    assert_eq!(ui.draft(), "first\nsecond");
    assert_eq!(composer.read_with(ui.cx, |composer, _| composer.replies.get("a").cloned()), Some(record));
    assert!(ui.shell.read_with(ui.cx, |shell, cx| shell.model.read(cx).contents["a"].sending.is_empty()));
}

/// Older turns, a filled gap and an opened fold all put rows above or around what is being read.
#[gpui_kit::test]
fn items_that_arrive_above_do_not_move_what_is_on_screen(cx: &mut TestAppContext) {
    let mut ui = Ui::new(&[("a", long("Long"))], cx);
    ui.wheel(700.);
    let read = |ui: &mut Ui| {
        let at = ui.timeline(|timeline, _| {
            let view = timeline.list.viewport_bounds();
            timeline.drawn.borrow().iter().find(|(_, row)| row.bounds.top() >= view.top()).map(|(index, _)| *index).unwrap()
        });
        (ui.timeline(|timeline, _| timeline.rows[at].text.clone()), ui.top(at))
    };
    let before = read(&mut ui);
    ui.edit(Edit::Splice { at: 0, removed: 0, items: long("Older") });
    ui.frame();
    assert_eq!(read(&mut ui), before);
    ui.edit(Edit::Splice { at: 20, removed: 1, items: vec![step(None), step(None), step(None)] });
    ui.frame();
    assert_eq!(read(&mut ui), before);

    // Also at the very top, where the first row stops being the first.
    ui.timeline(|timeline, cx| {
        timeline.list.scroll_to(ListOffset { item_ix: 0, offset_in_item: px(18.) });
        cx.notify();
    });
    ui.frame();
    let before = read(&mut ui);
    ui.edit(Edit::Splice { at: 0, removed: 0, items: long("Oldest") });
    ui.frame();
    assert_eq!(read(&mut ui), before);
}

#[gpui_kit::test]
fn a_mention_is_picked_with_the_keyboard_and_kept_in_the_draft(cx: &mut TestAppContext) {
    let mut ui = Ui::new(&[("a", vec![]), ("b", vec![])], cx);
    let model = ui.shell.read_with(ui.cx, |shell, _| shell.model.clone());
    model.update(ui.cx, |model, _| model.files = vec!["README.md".into(), "src/range.ts".into(), "src/pager.ts".into()]);
    ui.window(|window, cx| window.input("see @src", cx));
    ui.press("down");
    ui.press("enter");
    assert_eq!(ui.draft(), "see [pager.ts](src/pager.ts) ");
    for thread in ["b", "a"] {
        ui.open(thread);
    }
    let tokens = ui.shell.read_with(ui.cx, |shell, cx| shell.composer.read(cx).input.read(cx).tokens().len());
    assert_eq!(tokens, 1);
    // The token goes as one character would.
    ui.press("backspace");
    ui.press("backspace");
    assert_eq!(ui.draft(), "see ");
}

#[gpui_kit::test]
fn everything_is_reached_with_tab_and_has_a_name(cx: &mut TestAppContext) {
    let mut ui = Ui::new(&[("a", vec![step(Some("one\ntwo")), assistant("See [docs](https://example.com/docs).\n\n```js\n1\n```")])], cx);
    let mut reached = Vec::new();
    for _ in 0..24 {
        ui.press("tab");
        let focused = ui.window(|window, _| window.elements().into_iter().filter(|element| element.try_focused().ok().flatten() == Some(true)).filter_map(|element| element.label().map(str::to_owned)).collect::<Vec<_>>());
        reached.extend(focused.last().cloned());
    }
    for name in ["Message", "Attach files", "Toggle thread list", "Toggle right panel", "Settings", "Conversation", "docs"] {
        assert!(reached.iter().any(|label| label == name), "{name} not reached in {reached:?}");
    }
    let names = ui.window(|window, _| window.elements().into_iter().filter_map(|element| element.label().map(str::to_owned)).collect::<Vec<_>>());
    for name in ["Ran ls", "Copy code", "Disable line wrap"] {
        assert!(names.iter().any(|label| label == name), "{name} not in {names:?}");
    }
}

#[gpui_kit::test]
fn a_step_opens_in_place(cx: &mut TestAppContext) {
    let output = (0..100).map(|line| format!("line {line}")).collect::<Vec<_>>().join("\n");
    let mut items = long("Long");
    items.push(step(None));
    let mut ui = Ui::new(&[("a", items)], cx);
    // A message has a line of buttons below it, so each pair takes three rows.
    let top = ui.top(180);
    let at = ui.timeline(|timeline, _| timeline.drawn.borrow()[&180].bounds.origin) + point(px(60.), px(24.));
    ui.click(at, 1, false);
    ui.edit(Edit::Splice { at: 120, removed: 1, items: vec![step(Some(&output))] });
    ui.frame();
    assert_eq!(ui.timeline(|timeline, _| timeline.rows.len()), 184);
    assert_eq!(ui.top(180), top);
    // Keys still work after the focused step has scrolled out of the list.
    let focus = ui.timeline(|timeline, _| timeline.focus.clone());
    ui.window(|window, cx| window.focus(&focus, cx));
    ui.press("tab");
    for _ in 0..10 {
        ui.wheel(500.);
    }
    assert_eq!(ui.top(180), None);
    ui.press("home");
    assert!(ui.top(0).is_some());
}

/// The frame that would listen for the release can come after it, on a busy machine.
#[gpui_kit::test]
fn a_missed_release_ends_the_selection(cx: &mut TestAppContext) {
    let mut ui = Ui::new(&[("a", vec![assistant("First paragraph here.\n\nSecond one.")])], cx);
    let (start, end) = (ui.find("paragraph"), ui.find("one"));
    ui.window(|window, cx| {
        window.dispatch_event(PlatformInput::MouseDown(MouseDownEvent { button: MouseButton::Left, position: start, modifiers: Default::default(), click_count: 1, first_mouse: false }), cx);
        window.dispatch_event(PlatformInput::MouseUp(MouseUpEvent { button: MouseButton::Left, position: start, modifiers: Default::default(), click_count: 1 }), cx);
    });
    ui.frame();
    ui.window(|window, cx| window.pointer_move(end, None, cx));
    ui.frame();
    assert_eq!(ui.selected(), "");
    assert!(ui.timeline(|timeline, _| timeline.drag.is_none()));
}

/// Nothing but the end of the conversation shows them, also before the first message has arrived.
#[gpui_kit::test]
fn messages_that_wait_stand_below_the_conversation(cx: &mut TestAppContext) {
    use crate::model::{Queued, Sending, Since};
    let mut ui = Ui::new(&[("a", vec![])], cx);
    let model = ui.shell.read_with(ui.cx, |shell, _| shell.model.clone());
    model.update(ui.cx, |model, cx| {
        let content = model.contents.get_mut("a").unwrap();
        content.details.queue = vec![Queued { run: "run".into(), text: "queued words".into() }];
        content.sending = vec![Sending { message: "one".into(), text: "lost words".into(), files: vec![], uncertain: Some(Since::default()) }];
        cx.emit(Change::Details("a".into()));
    });
    ui.edit(Edit::Splice { at: 0, removed: 0, items: long("Long") });
    ui.frame();
    assert!(ui.at_end());
    let names = ui.window(|window, _| window.elements().into_iter().filter_map(|element| element.label().map(str::to_owned)).collect::<Vec<_>>());
    for name in ["Send now", "Remove from queue"] {
        assert!(names.iter().any(|label| label == name), "{name} not in {names:?}");
    }
    let at = ui.window(|window, _| window.find_by_label("Stop waiting and put it back in the composer").bounds().center());
    ui.click(at, 1, false);
    assert_eq!(ui.draft(), "lost words");
}

#[gpui_kit::test]
fn an_empty_list_waits_only_for_connections_that_can_still_load(cx: &mut TestAppContext) {
    let mut ui = Ui::new(&[("a", vec![])], cx);
    let mut says = |environments: &[(Link, bool)]| {
        let known = |(at, (link, has_threads)): (usize, &(Link, bool))| Environment { id: at.to_string().into(), label: "Machine".into(), address: "".into(), link: link.clone(), has_threads: *has_threads };
        let environments = environments.iter().enumerate().map(known).collect();
        let model = ui.shell.read_with(ui.cx, |shell, _| shell.model.clone());
        ui.window(|_, cx| model.update(cx, |model, cx| {
            model.environments = environments;
            cx.emit(Change::Environments);
        }));
        ui.shell.read_with(ui.cx, |shell, cx| shell.sidebar.read(cx).empty_text()).unwrap_or_default()
    };
    let (ready, retrying, failed) = ((Link::Connected, true), Link::Reconnecting("No route".into()), Link::Failed("No route".into()));
    assert_eq!(says(&[ready.clone(), (Link::Connecting, false)]), "Loading…");
    for dead in [Link::Off, Link::Offline, Link::Unsupported, retrying.clone(), failed.clone()] {
        assert_eq!(says(&[ready.clone(), (dead, false)]), "No projects yet");
    }
    assert_eq!(says(&[(retrying, false)]), "Loading…", "the server of this machine may be starting");
    assert_eq!(says(&[(failed, false), (Link::Off, false)]), "Not connected");
}
