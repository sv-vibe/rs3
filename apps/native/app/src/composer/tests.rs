//! The message box in a headless window, driven by keys, the pointer and an input method.
use super::{draft::Selection, *};
use crate::model::Thread;
use core::prelude::v1::test;
use gpui_kit::{base::Root, test::TestWindowExt as _};
use std::{cell::Cell, ops::Range, rc::Rc, time::Duration};

struct Ui<'a> {
    cx: &'a mut TestAppContext,
    window: AnyWindowHandle,
    composer: Entity<Composer>,
    input: Entity<Editor>,
}

impl<'a> Ui<'a> {
    fn new(cx: &'a mut TestAppContext) -> Self {
        cx.update(|cx| {
            gpui_kit::init(cx);
            crate::app::init(cx);
        });
        let model = Model {
            threads: ["a", "b"].iter().map(|id| Thread { id: id.to_string().into(), ..Default::default() }).collect(),
            files_of: "a".into(),
            files: vec!["README.md".into(), "src/range.ts".into(), "src/pager.ts".into()],
            ..Default::default()
        };
        let mut composer = None;
        let window = cx.open_window(size(px(700.), px(500.)), |window, cx| {
            let model = cx.new(|_| model);
            let pickers = cx.new(|cx| Pickers::new(window, cx));
            let live = crate::live::new(model.clone(), None, cx);
            let attachments = cx.new(|cx| Attachments::new(model.clone(), live, cx));
            let view = cx.new(|cx| Composer::new(model, pickers, attachments, window, cx));
            composer = Some(view.clone());
            Root::new(view, window, cx)
        });
        let composer = composer.unwrap();
        let input = composer.read_with(cx, |composer, _| composer.input.clone());
        let mut ui = Ui { cx, window: window.into(), composer, input };
        ui.window(|window, _| window.activate_window());
        ui.open("a");
        ui
    }

    fn window<R>(&mut self, act: impl FnOnce(&mut Window, &mut App) -> R) -> R {
        let result = self.cx.update_window(self.window, |_, window, cx| {
            let result = act(window, cx);
            window.render_frame(cx);
            result
        });
        self.cx.run_until_parked();
        result.unwrap()
    }

    fn open(&mut self, thread: &str) {
        let (composer, thread) = (self.composer.clone(), SharedString::from(thread.to_owned()));
        self.window(|window, cx| composer.update(cx, |composer, cx| composer.open(thread, window, cx)));
    }

    fn input<R>(&mut self, act: impl FnOnce(&mut Editor, &mut Window, &mut Context<Editor>) -> R) -> R {
        let input = self.input.clone();
        self.window(|window, cx| input.update(cx, |input, cx| act(input, window, cx)))
    }

    fn keys(&mut self, text: &str) {
        self.window(|window, cx| window.input(text, cx));
    }

    fn press(&mut self, keys: &str) {
        for key in keys.split(' ') {
            self.window(|window, cx| window.press(key, cx));
        }
    }

    fn preedit(&mut self, text: &str) {
        let units = text.encode_utf16().count();
        self.input(|input, window, cx| input.replace_and_mark_text_in_range(None, text, Some(units..units), window, cx));
    }

    fn commit(&mut self, text: &str) {
        self.input(|input, window, cx| {
            input.replace_text_in_range(None, text, window, cx);
            input.unmark_text(window, cx);
        });
    }

    fn value(&mut self) -> String {
        self.input(|input, _, _| input.value())
    }

    fn paste(&mut self, text: &str) {
        self.cx.write_to_clipboard(ClipboardItem::new_string(text.into()));
        self.press("ctrl-v");
    }

    fn copied(&mut self) -> String {
        self.press("ctrl-c");
        self.cx.read_from_clipboard().and_then(|item| item.text()).unwrap()
    }

    /// The middle of a character's left edge, in the window.
    fn point(&mut self, block: usize, at: usize) -> Point<Pixels> {
        self.input(|input, _, _| (input.layout.caret(Pos { block, at }, false) + input.origin()).center())
    }

    fn click(&mut self, at: Point<Pixels>, count: usize, shift: bool) {
        self.window(|window, cx| {
            let modifiers = Modifiers { shift, ..Default::default() };
            window.dispatch_event(PlatformInput::MouseDown(MouseDownEvent { button: MouseButton::Left, position: at, modifiers, click_count: count, first_mouse: false }), cx);
            window.render_frame(cx);
            window.dispatch_event(PlatformInput::MouseUp(MouseUpEvent { button: MouseButton::Left, position: at, modifiers, click_count: count }), cx);
        });
    }

    fn selection(&mut self) -> Selection {
        self.input(|input, _, _| input.draft.selection)
    }

    fn height(&mut self) -> Pixels {
        self.input(|input, _, _| gpui_kit::component::scroll::ScrollbarHandle::viewport_bounds(&input.scroll).size.height)
    }

    fn caret_in_view(&mut self) -> bool {
        self.input(|input, _, _| {
            let caret = input.caret() + input.origin();
            let view = gpui_kit::component::scroll::ScrollbarHandle::viewport_bounds(&input.scroll);
            view.top() <= caret.top() && caret.bottom() <= view.bottom()
        })
    }
}

#[gpui_kit::test]
fn markdown_becomes_formatting_while_typing(cx: &mut TestAppContext) {
    let mut ui = Ui::new(cx);
    ui.keys("# Plan");
    ui.press("shift-enter");
    ui.keys("- one **two** ");
    ui.press("shift-enter tab");
    ui.keys("deeper");
    ui.press("shift-enter shift-enter shift-enter");
    ui.keys("```rust");
    ui.press("enter");
    ui.keys("fn main() {}");
    assert_eq!(ui.value(), "# Plan\n- one **two** \n  - deeper\n```rust\nfn main() {}\n```");
    let shown: Vec<String> = ui.input(|input, _, _| input.draft.blocks.iter().map(|block| block.inline.text.clone()).collect());
    assert_eq!(shown, ["Plan", "one two ", "deeper", "fn main() {}"]);
    ui.press("ctrl-z ctrl-z ctrl-z ctrl-z ctrl-y ctrl-shift-z");
    ui.press("ctrl-a");
    assert_eq!(ui.copied(), ui.value());
}

#[gpui_kit::test]
fn formatting_keys_work_on_the_selection(cx: &mut TestAppContext) {
    let mut ui = Ui::new(cx);
    ui.keys("plain words");
    ui.press("ctrl-shift-left ctrl-b");
    ui.press("end");
    assert_eq!(ui.value(), "plain **words**");
    ui.press("ctrl-shift-left ctrl-i");
    ui.press("ctrl-z");
    assert_eq!(ui.value(), "plain **words**");
}

/// Composes over `text`, checks what the platform is told on the way, and returns the message.
fn compose(ui: &mut Ui, marked: Range<usize>) {
    ui.preedit("に");
    ui.preedit("にほん");
    let (range, bounds, areas, caret) = ui.input(|input, window, cx| {
        let range = input.marked_text_range(window, cx).unwrap();
        let bounds = input.bounds_for_range(range.start..range.start, Bounds::default(), window, cx).unwrap();
        let (from, len) = input.draft.composing.unwrap();
        (range, bounds, input.layout.areas(from, Pos { at: from.at + len, ..from }, false), input.caret() + input.origin())
    });
    assert_eq!(range, marked);
    let underlined: f32 = areas.iter().map(|area| f32::from(area.size.width)).sum();
    assert!(underlined > 20. && areas.len() == 1);
    if cfg!(windows) {
        // Windows gets only the middle of the box, so that is moved to the edge of the line.
        assert_eq!(bounds.center().y, caret.bottom());
    } else {
        assert_eq!(bounds.top(), caret.top());
    }
    assert!((f32::from(caret.left() - bounds.left()) - underlined).abs() < 1.);
    ui.commit("日本");
}

#[gpui_kit::test]
fn an_input_method_composes_inside_formatting(cx: &mut TestAppContext) {
    let mut ui = Ui::new(cx);
    ui.keys("a **bold** z");
    ui.press("left left left left left");
    ui.cx.executor().advance_clock(Duration::from_secs(2));
    // The caret is inside the bold text, which shows its delimiters.
    compose(&mut ui, 7..10);
    assert_eq!(ui.value(), "a **bol日本d** z");
    ui.press("ctrl-z");
    assert_eq!(ui.value(), "a **bold** z");

    ui.open("b");
    ui.keys("- item ");
    compose(&mut ui, 5..8);
    assert_eq!(ui.value(), "- item 日本");
    ui.press("shift-enter");
    assert_eq!(ui.value(), "- item 日本\n- ");
}

#[gpui_kit::test]
fn an_input_method_composes_beside_a_mention(cx: &mut TestAppContext) {
    let mut ui = Ui::new(cx);
    ui.keys("see @range");
    ui.press("enter backspace");
    assert_eq!(ui.value(), "see [range.ts](src/range.ts)");
    compose(&mut ui, 5..8);
    assert_eq!(ui.value(), "see [range.ts](src/range.ts)日本");
    ui.press("home right right right right");
    compose(&mut ui, 4..7);
    assert_eq!(ui.value(), "see 日本[range.ts](src/range.ts)日本");
    // Abandoning a composition leaves nothing behind.
    ui.preedit("か");
    ui.preedit("");
    assert_eq!(ui.value(), "see 日本[range.ts](src/range.ts)日本");
}

#[gpui_kit::test]
fn a_mention_is_one_character_and_can_be_bold(cx: &mut TestAppContext) {
    let mut ui = Ui::new(cx);
    ui.keys("x @pag");
    ui.press("tab");
    assert_eq!(ui.value(), "x [pager.ts](src/pager.ts) ");
    ui.press("left shift-left shift-left shift-left ctrl-b");
    ui.press("end");
    assert_eq!(ui.value(), "**x [pager.ts](src/pager.ts)** ");
    ui.press("ctrl-z end backspace backspace");
    assert_eq!(ui.value(), "x ");
    ui.keys("@");
    ui.press("escape");
    ui.press("enter");
    assert_eq!(ui.value(), "", "with the menu closed Enter sends");
    ui.open("b");
    ui.keys("@pag");
    ui.press("tab");
    assert_eq!(ui.value(), "@pag", "another thread’s file list does not complete this mention");
}

#[gpui_kit::test]
fn each_thread_keeps_its_draft_and_its_history(cx: &mut TestAppContext) {
    let mut ui = Ui::new(cx);
    ui.keys("- first");
    ui.open("b");
    assert_eq!(ui.value(), "");
    ui.keys("other");
    ui.open("a");
    assert_eq!(ui.value(), "- first");
    ui.press("ctrl-z");
    assert_ne!(ui.value(), "- first");
    ui.press("ctrl-y");
    assert_eq!(ui.value(), "- first");
}

#[gpui_kit::test]
fn the_pointer_selects_characters_words_and_lines(cx: &mut TestAppContext) {
    let mut ui = Ui::new(cx);
    ui.keys("# Big words");
    ui.press("shift-enter");
    ui.keys("- some more words");
    let at = |block, at| Pos { block, at };
    let middle = ui.point(1, 6);
    ui.click(middle, 1, false);
    assert_eq!(ui.selection(), Selection::caret(at(1, 6)));
    ui.click(middle, 2, false);
    assert_eq!(ui.selection(), Selection { anchor: at(1, 5), head: at(1, 9) });
    ui.click(middle, 3, false);
    assert_eq!(ui.selection(), Selection { anchor: at(1, 0), head: at(1, 15) });
    let (from, to) = (ui.point(0, 4), ui.point(1, 4));
    ui.window(|window, cx| window.drag(to, from, cx));
    assert_eq!(ui.selection(), Selection { anchor: at(1, 4), head: at(0, 4) });
    ui.click(from, 1, false);
    ui.click(to, 1, true);
    assert_eq!(ui.copied(), "# words\n- some");
    // The first click shows the delimiters, which moves the word.
    ui.open("b");
    ui.keys("some **bold** end");
    let bold = ui.point(0, 6);
    ui.click(bold, 1, false);
    ui.click(bold, 2, false);
    assert_eq!(ui.copied(), "bold");
}

#[gpui_kit::test]
fn it_grows_then_scrolls_and_keeps_the_caret_in_view(cx: &mut TestAppContext) {
    let mut ui = Ui::new(cx);
    assert_eq!(ui.height(), px(54.));
    for index in 0..4 {
        ui.keys(&format!("line {index}"));
        ui.press("shift-enter");
    }
    let grown = ui.height();
    assert!(grown > px(54.) && grown < px(208.));
    ui.paste(&(0..100).map(|index| format!("pasted {index}")).collect::<Vec<_>>().join("\n"));
    assert_eq!(ui.height(), px(208.));
    assert!(ui.caret_in_view());
    ui.press("ctrl-home");
    assert!(ui.caret_in_view());
    ui.press("pagedown pagedown down");
    assert!(ui.caret_in_view() && ui.selection().head.block > 8);
    let wheel = |ui: &mut Ui, by: f32| ui.window(|window, cx| window.scroll("composer", ScrollDelta::Pixels(point(px(0.), px(by))), cx));
    wheel(&mut ui, -4000.);
    assert!(!ui.caret_in_view(), "the wheel moves the text, not the caret");
}

#[gpui_kit::test]
fn wrapped_lines_have_a_start_and_an_end_of_their_own(cx: &mut TestAppContext) {
    let mut ui = Ui::new(cx);
    // No spaces: a row's end and the next row's start are the same place in the text.
    let text = "日本語".repeat(40);
    ui.keys(&text);
    ui.press("ctrl-home end");
    let end = ui.selection().head.at;
    assert!(end > 0 && end < text.len());
    let top = |ui: &mut Ui| ui.input(|input, _, _| input.caret().top());
    assert_eq!(top(&mut ui), px(0.));
    ui.press("down");
    assert!(top(&mut ui) > px(0.));
    ui.press("home");
    assert_eq!(ui.selection().head.at, end);
    assert!(top(&mut ui) > px(0.));
    ui.press("up");
    assert_eq!(ui.selection().head.at, 0);
}

#[gpui_kit::test]
fn a_task_is_ticked_and_everything_has_a_name(cx: &mut TestAppContext) {
    let mut ui = Ui::new(cx);
    ui.paste("- [ ] pack **bags**\n\n1. see [range.ts](src/range.ts)\n\n```ts\nlet a\n```");
    let mut visual = VisualTestContext::from_window(ui.window, ui.cx);
    visual.simulate_accessibility_activation();
    ui.window(|window, cx| window.click(("task", 0usize), cx));
    assert!(ui.value().starts_with("- [x] pack **bags**\n"));
    ui.press("ctrl-home");
    let tree: serde_json::Value = serde_json::from_str(&ui.window(|window, _| window.debug_a11y_tree_json()).unwrap()).unwrap();
    let nodes: Vec<_> = tree["nodes"].as_object().unwrap().values().map(|node| &node["aria"]).collect();
    let find = |role: &str| nodes.iter().find(|node| node["role"] == role).unwrap_or_else(|| panic!("no {role} in {nodes:?}"));
    let field = find("MultilineTextInput");
    assert_eq!(field["label"], "Message");
    assert_eq!(field["value"], "pack bags\n\n1. see range.ts\n\nlet a");
    assert_eq!(find("CheckBox")["label"], "pack bags");
    assert!(nodes.iter().any(|node| node["label"] == "Code language: TypeScript"));
    assert!(nodes.iter().filter(|node| node["role"] == "TextRun").count() >= 5);
}

#[gpui_kit::test]
fn at_rest_nothing_is_drawn(cx: &mut TestAppContext) {
    let mut ui = Ui::new(cx);
    ui.keys("- **done**");
    let drawn = Rc::new(Cell::new(0));
    let count = drawn.clone();
    let _watch = ui.cx.update(|cx| cx.observe(&ui.input, move |_, _| count.set(count.get() + 1)));
    for _ in 0..160 {
        ui.cx.executor().advance_clock(Duration::from_millis(100));
    }
    assert!((25..=31).contains(&drawn.get()), "the caret blinks twice a second for 15 seconds: {}", drawn.get());
    drawn.set(0);
    for _ in 0..600 {
        ui.cx.executor().advance_clock(Duration::from_millis(100));
    }
    assert_eq!(drawn.get(), 0);
}

#[gpui_kit::test]
fn code_is_coloured_and_stays_so_while_it_is_edited(cx: &mut TestAppContext) {
    let mut ui = Ui::new(cx);
    ui.paste("```ts\nexport const a = 1;\nexport const b = 2;\n```");
    ui.cx.executor().advance_clock(Duration::from_millis(100));
    ui.window(|_, _| ());
    let colors = |ui: &mut Ui| ui.input(|input, _, _| input.layout.blocks[0].laid.colors.iter().map(|(range, _)| range.clone()).collect::<Vec<_>>());
    let before = colors(&mut ui);
    assert!(before.len() > 8);
    ui.press("ctrl-home end");
    ui.keys(" ");
    // Known colours move along until the new ones are ready.
    let after = colors(&mut ui);
    assert_eq!(after[0], before[0]);
    let last = before.last().unwrap();
    assert_eq!(*after.last().unwrap(), last.start + 1..last.end + 1);
}

#[gpui_kit::test]
fn typing_lays_out_only_the_line_it_changes(cx: &mut TestAppContext) {
    let mut ui = Ui::new(cx);
    ui.paste(&format!("```\n{}\n```\n{}end", "let a = 1;\n".repeat(500), "- some **bold** words\n".repeat(500)));
    let laid = |ui: &mut Ui| ui.input(|input, _, _| input.layout.blocks.iter().map(|placed| placed.laid.clone()).collect::<Vec<_>>());
    let before = laid(&mut ui);
    ui.keys("x");
    let after = laid(&mut ui);
    assert_eq!(before.iter().zip(&after).filter(|(old, new)| !Rc::ptr_eq(old, new)).count(), 1);
}

#[gpui_kit::test]
fn menu_navigation_keeps_the_caret_and_never_sends_a_refused_side_question(cx: &mut TestAppContext) {
    let mut ui = Ui::new(cx);
    ui.keys("@");
    ui.press("end home up tab");
    assert_eq!(ui.value(), "[pager.ts](src/pager.ts) ");
    ui.press("ctrl-a backspace");
    ui.keys("$menu-demo ");
    ui.press("backspace backspace");
    assert_eq!(ui.value(), "");
    ui.keys("/btw a question");
    ui.press("enter");
    assert_eq!(ui.value(), "/btw a question");
    ui.press("ctrl-a backspace");
    ui.keys("/");
    ui.open("b");
    ui.keys("x");
    assert_eq!(ui.value(), "x");
    ui.open("a");
    assert_eq!(ui.value(), "/");
}

#[test]
fn a_title_names_what_a_message_links_to() {
    let quote = rs3_core::cite::Citation::new("the second fixture turn", 4..18, "e", "t", "m").unwrap();
    let text = format!("{} why does [pager.ts](src/pager.ts) use [Diff](rs3-context://v1/review-comment/1) and model:local/multi-turn?", quote.markdown());
    assert_eq!(inline::spoken(&text), "second fixture why does pager.ts use Diff and multi-turn?");
    assert_eq!(inline::spoken("![shot](rs3-context://v1/image/1)"), "");
}
