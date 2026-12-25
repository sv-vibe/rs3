use super::*;

fn colors() -> Colors {
    let palette = std::array::from_fn(|index| Rgb { r: index as u8, g: 0, b: 0 });
    Colors { foreground: Rgb { r: 200, g: 200, b: 200 }, background: Rgb::default(), cursor: Rgb { r: 9, g: 9, b: 9 }, palette }
}

fn terminal(output: &str) -> Terminal {
    let mut terminal = Terminal::new(20, 5, &colors());
    terminal.resize(20, 5, (8., 16.));
    terminal.write(output.as_bytes());
    terminal
}

fn text(line: &Line) -> String {
    let mut text = String::new();
    line.cells.iter().for_each(|cell| cell.push_text(&mut text));
    text.trim_end().into()
}

fn key(code: &str, text: Option<char>, modifiers: Modifiers) -> Key<'_> {
    Key { press: Press::Down, code, text, plain: text.map(|text| text.to_ascii_lowercase()), modifiers }
}

const CONTROL: Modifiers = Modifiers { shift: false, control: true, alt: false, platform: false };

#[test]
fn it_is_the_pinned_revision() {
    assert_eq!(version().split_once('+').map(|(_, revision)| revision), Some(include_str!("../VERSION").trim()));
}

#[test]
fn a_frame_shows_styles_widths_and_marks() {
    let mut terminal = terminal("\x1b[1;31mre\x1b[0m\x1b[7md\x1b[0m 漢e\u{301}👩\u{200d}💻\x1b[4:3;58;2;1;2;3mu");
    let frame = terminal.frame();
    let cells = &frame.lines[0].cells;
    assert!(cells[0].bold && cells[0].foreground == Rgb { r: 1, g: 0, b: 0 });
    assert_eq!((cells[2].foreground, cells[2].background), (Rgb::default(), Rgb { r: 200, g: 200, b: 200 }));
    assert_eq!((cells[4].width, cells[5].width), (Width::Wide, Width::Tail));
    assert_eq!(cells[6].marks.as_deref(), Some("\u{301}"));
    assert_eq!(text(&frame.lines[0]), "red 漢e\u{301}👩\u{200d}💻u");
    let curly = cells.iter().find(|cell| cell.character == 'u').unwrap();
    assert_eq!((curly.underline, curly.underline_color), (Underline::Curly, Some(Rgb { r: 1, g: 2, b: 3 })));
}

#[test]
fn only_changed_rows_are_read_again() {
    let mut terminal = terminal("one\r\ntwo\r\n");
    let before = terminal.frame();
    terminal.write(b"three");
    let after = terminal.frame();
    assert!(Arc::ptr_eq(&before.lines[0], &after.lines[0]));
    assert_eq!(text(&after.lines[2]), "three");
}

#[test]
fn queries_are_answered_unless_they_are_history() {
    let mut terminal = terminal("ab\x1b[6n");
    assert_eq!(terminal.take_replies(), b"\x1b[1;3R");
    terminal.restart(b"ab\x1b[6n");
    assert!(terminal.take_replies().is_empty());
    terminal.write(b"\x1b[6n");
    assert_eq!(terminal.take_replies(), b"\x1b[1;3R");
}

#[test]
fn keys_follow_the_modes_a_program_sets() {
    let mut terminal = terminal("");
    assert_eq!(terminal.encode_key(&key("KeyC", Some('c'), CONTROL)), b"\x03");
    assert_eq!(terminal.encode_key(&key("KeyI", Some('i'), CONTROL)), b"\t");
    assert_eq!(terminal.encode_key(&key("BracketLeft", Some('['), CONTROL)), b"\x1b");
    assert_eq!(terminal.encode_key(&key("ArrowUp", None, Modifiers::default())), b"\x1b[A");
    assert_eq!(terminal.encode_key(&key("Enter", None, Modifiers::default())), b"\r");
    terminal.write(b"\x1b[?1h");
    assert_eq!(terminal.encode_key(&key("ArrowUp", None, Modifiers::default())), b"\x1bOA");
    let up = Key { press: Press::Up, ..key("KeyA", Some('a'), Modifiers::default()) };
    assert!(terminal.encode_key(&up).is_empty());
    terminal.write(b"\x1b[>11u");
    assert!(terminal.reports_all_keys());
    assert_eq!(terminal.encode_key(&key("KeyI", Some('i'), CONTROL)), b"\x1b[105;5u");
    assert_eq!(terminal.encode_key(&up), b"\x1b[97;1:3u");
}

#[test]
fn pastes_and_focus_are_framed_when_asked() {
    let mut terminal = terminal("");
    assert_eq!(terminal.encode_paste("a\r\nb"), b"a\rb");
    assert!(terminal.encode_focus(true).is_empty());
    terminal.write(b"\x1b[?2004h\x1b[?1004h");
    // The end marker must not come out of the pasted text.
    let pasted = String::from_utf8(terminal.encode_paste("x\x1b[201~y")).unwrap();
    assert_eq!(pasted.matches("\x1b[201~").count(), 1);
    assert!(pasted.starts_with("\x1b[200~"));
    assert_eq!(terminal.encode_focus(false), b"\x1b[O");
}

#[test]
fn the_mouse_reports_the_cell_under_it() {
    let mut terminal = terminal("\x1b[?1000h\x1b[?1006h");
    assert!(terminal.is_tracking_mouse() && !terminal.is_tracking_hover());
    // 7.2 pixels per column round to 7, which must not shift columns far from the edge.
    terminal.resize(20, 5, (7.2, 16.));
    let mouse = Mouse { action: MouseAction::Press, button: Some(Button::Left), modifiers: Modifiers::default(), any_pressed: true, x: 7.2 * 19.5, y: 40., cell: (7.2, 16.) };
    assert_eq!(terminal.encode_mouse(&mouse), b"\x1b[<0;20;3M");
}

#[test]
fn a_selection_stays_on_its_text_as_output_moves_it() {
    let mut terminal = terminal("one two\r\n");
    assert_eq!(terminal.select_word(Point { x: 5, y: 0 }), Some((Point { x: 4, y: 0 }, Point { x: 6, y: 0 })));
    terminal.write("line\r\n".repeat(8).as_bytes());
    assert_eq!(terminal.selection_text(true), "two");
    assert_eq!(terminal.frame().lines[0].selected, None);
    terminal.scroll_to(0);
    assert_eq!(terminal.frame().lines[0].selected, Some((4, 6)));
    assert_eq!(terminal.scroll(), Scroll { total: 10, offset: 0, rows: 5 });
    terminal.select(Point { x: 0, y: 9 }, Point { x: 3, y: 9 });
    assert_eq!(terminal.selection_text(true), "");
}

#[test]
fn a_link_in_output_keeps_its_address() {
    let terminal = terminal("\x1b]8;;https://example.invalid/a\x1b\\here\x1b]8;;\x1b\\ no");
    assert_eq!(terminal.hyperlink(Point { x: 1, y: 0 }).as_deref(), Some("https://example.invalid/a"));
    assert_eq!(terminal.hyperlink(Point { x: 6, y: 0 }), None);
}
