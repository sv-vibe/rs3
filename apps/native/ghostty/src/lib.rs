//! A terminal's state and its input encoders, from the libghostty-vt that the web app also uses.
//!
//! [`Terminal`] is not a program and has no process: it is fed output and answers with a [`Frame`]
//! to draw and with the bytes that keys, mouse and pastes turn into.
#[allow(dead_code, non_camel_case_types, non_snake_case, non_upper_case_globals, clippy::all)]
mod bindings;

use bindings::*;
use std::{ffi::c_void, mem::MaybeUninit, ptr, sync::Arc};

/// The most history kept, as in the web app.
const SCROLLBACK_BYTES: usize = 10_000_000;

const OK: GhosttyResult = GHOSTTY_SUCCESS;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct Rgb {
    pub r: u8,
    pub g: u8,
    pub b: u8,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Colors {
    pub foreground: Rgb,
    pub background: Rgb,
    pub cursor: Rgb,
    pub palette: [Rgb; 16],
}

/// A column and a row. Which row is the first depends on the call: the top of the view, or of the history.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Point {
    pub x: usize,
    pub y: usize,
}

impl Point {
    /// Reading order.
    pub fn is_before(self, other: Self) -> bool {
        (self.y, self.x) < (other.y, other.x)
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Width {
    #[default]
    Narrow,
    Wide,
    /// The right half of a wide character.
    Tail,
    /// The empty last column of a row whose next character was too wide for it.
    Head,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Underline {
    #[default]
    None,
    Single,
    Double,
    Curly,
    Dotted,
    Dashed,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Cell {
    /// `'\0'` for an empty cell.
    pub character: char,
    /// What combines with it.
    pub marks: Option<Box<str>>,
    pub width: Width,
    pub foreground: Rgb,
    pub background: Rgb,
    pub bold: bool,
    pub italic: bool,
    pub invisible: bool,
    pub strikethrough: bool,
    pub overline: bool,
    pub underline: Underline,
    /// Set when it differs from the foreground.
    pub underline_color: Option<Rgb>,
}

impl Cell {
    /// Adds what the cell reads as: a space for an empty one, nothing for half of a character.
    pub fn push_text(&self, text: &mut String) {
        match self.width {
            Width::Tail | Width::Head => {}
            _ if self.character == '\0' => text.push(' '),
            _ => {
                text.push(self.character);
                text.push_str(self.marks.as_deref().unwrap_or_default());
            }
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Line {
    pub cells: Vec<Cell>,
    /// First and last selected column.
    pub selected: Option<(usize, usize)>,
    /// The line goes on in the next row.
    pub wraps: bool,
    /// The line started in an earlier row.
    pub continues: bool,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Shape {
    Bar,
    #[default]
    Block,
    Underline,
    Hollow,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Cursor {
    pub at: Point,
    pub shape: Shape,
    pub blinks: bool,
    pub color: Rgb,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Scroll {
    pub total: usize,
    pub offset: usize,
    pub rows: usize,
}

/// What the view shows. Lines are shared between frames as long as they do not change.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Frame {
    pub cols: usize,
    pub lines: Vec<Arc<Line>>,
    pub foreground: Rgb,
    pub background: Rgb,
    /// None while a program hides it, or while it is scrolled out of view.
    pub cursor: Option<Cursor>,
    pub scroll: Scroll,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Modifiers {
    pub shift: bool,
    pub control: bool,
    pub alt: bool,
    pub platform: bool,
}

impl Modifiers {
    fn bits(self) -> GhosttyMods {
        u16::from(self.shift) | u16::from(self.control) << 1 | u16::from(self.alt) << 2 | u16::from(self.platform) << 3
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Press {
    Down,
    Repeat,
    Up,
}

#[derive(Clone, Debug)]
pub struct Key<'a> {
    pub press: Press,
    /// Its name in the W3C list of physical keys, such as `KeyA` or `ArrowUp`.
    pub code: &'a str,
    /// The character it types, if it types one.
    pub text: Option<char>,
    /// The character it types without Shift, if that is known.
    pub plain: Option<char>,
    pub modifiers: Modifiers,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum MouseAction {
    Press,
    Release,
    Motion,
}

/// A button as X11 numbers them, with 4 and 5 for the wheel.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Button {
    Left,
    Middle,
    Right,
    WheelUp,
    WheelDown,
    Back,
    Forward,
}

/// Where the pointer is and what the grid around it looks like, in whole pixels.
#[derive(Clone, Copy, Debug)]
pub struct Mouse {
    pub action: MouseAction,
    pub button: Option<Button>,
    pub modifiers: Modifiers,
    pub any_pressed: bool,
    /// Pointer position from the left and top edge of the first cell.
    pub x: f32,
    pub y: f32,
    pub cell: (f32, f32),
}

/// What an escape sequence asked for while output was written.
#[derive(Default)]
struct Asked {
    replies: Vec<u8>,
    muted: bool,
}

pub struct Terminal {
    raw: GhosttyTerminal,
    render: GhosttyRenderState,
    rows: GhosttyRenderStateRowIterator,
    cells: GhosttyRenderStateRowCells,
    key_encoder: GhosttyKeyEncoder,
    key_event: GhosttyKeyEvent,
    mouse_encoder: GhosttyMouseEncoder,
    mouse_event: GhosttyMouseEvent,
    /// Held by address by the library.
    asked: *mut Asked,
    size: (usize, usize),
    cell: (u32, u32),
    frame: Frame,
}

// Nothing in the library is tied to a thread, and `&mut self` keeps two from using it at once.
unsafe impl Send for Terminal {}

unsafe extern "C" fn write_pty(_: GhosttyTerminal, asked: *mut c_void, data: *const u8, len: usize) {
    let asked = unsafe { &mut *asked.cast::<Asked>() };
    if !asked.muted && len > 0 {
        asked.replies.extend_from_slice(unsafe { std::slice::from_raw_parts(data, len) });
    }
}

fn made<T>(make: impl FnOnce(*mut T) -> GhosttyResult) -> T {
    let mut out = MaybeUninit::uninit();
    // The library only fails here when it is out of memory.
    assert_eq!(make(out.as_mut_ptr()), OK, "libghostty-vt could not start a terminal");
    unsafe { out.assume_init() }
}

/// Reads a value whose type `T` the caller takes from the library's documentation.
fn read<T: Copy>(get: impl FnOnce(*mut c_void) -> GhosttyResult) -> Option<T> {
    let mut out = MaybeUninit::<T>::zeroed();
    (get(out.as_mut_ptr().cast()) == OK).then(|| unsafe { out.assume_init() })
}

fn rgb(color: GhosttyColorRgb) -> Rgb {
    Rgb { r: color.r, g: color.g, b: color.b }
}

fn raw_rgb(color: Rgb) -> GhosttyColorRgb {
    GhosttyColorRgb { r: color.r, g: color.g, b: color.b }
}

/// Runs an encoder once to learn the size and once to get the bytes.
fn encoded(mut encode: impl FnMut(*mut u8, usize, *mut usize) -> GhosttyResult) -> Vec<u8> {
    let (mut buffer, mut written) = (vec![0u8; 64], 0);
    let mut result = encode(buffer.as_mut_ptr(), buffer.len(), &mut written);
    if result == GHOSTTY_OUT_OF_SPACE {
        buffer.resize(written, 0);
        result = encode(buffer.as_mut_ptr(), buffer.len(), &mut written);
    }
    buffer.truncate(if result == OK { written } else { 0 });
    buffer
}

impl Terminal {
    pub fn new(cols: usize, rows: usize, colors: &Colors) -> Self {
        let raw = made(|out| unsafe { ghostty_terminal_new(ptr::null(), out, clamp(cols), clamp(rows)) });
        let asked = Box::into_raw(Box::new(Asked::default()));
        let mut this = Self {
            raw,
            render: made(|out| unsafe { ghostty_render_state_new(ptr::null(), out) }),
            rows: made(|out| unsafe { ghostty_render_state_row_iterator_new(ptr::null(), out) }),
            cells: made(|out| unsafe { ghostty_render_state_row_cells_new(ptr::null(), out) }),
            key_encoder: made(|out| unsafe { ghostty_key_encoder_new(ptr::null(), out) }),
            key_event: made(|out| unsafe { ghostty_key_event_new(ptr::null(), out) }),
            mouse_encoder: made(|out| unsafe { ghostty_mouse_encoder_new(ptr::null(), out) }),
            mouse_event: made(|out| unsafe { ghostty_mouse_event_new(ptr::null(), out) }),
            asked,
            size: (cols.max(1), rows.max(1)),
            cell: (1, 1),
            frame: Frame::default(),
        };
        this.set(GHOSTTY_TERMINAL_OPT_SCROLLBACK_MAX_BYTES, &SCROLLBACK_BYTES);
        unsafe {
            // Callbacks and user data are passed as the pointer itself.
            ghostty_terminal_set(raw, GHOSTTY_TERMINAL_OPT_USERDATA, asked.cast());
            ghostty_terminal_set(raw, GHOSTTY_TERMINAL_OPT_WRITE_PTY, write_pty as *const c_void);
        }
        this.set(GHOSTTY_TERMINAL_OPT_DEFAULT_CURSOR_BLINK, &true);
        this.set_colors(colors);
        this
    }

    fn set<T>(&mut self, option: GhosttyTerminalOption, value: &T) {
        unsafe { ghostty_terminal_set(self.raw, option, ptr::from_ref(value).cast()) };
    }

    fn get<T: Copy>(&self, data: GhosttyTerminalData) -> Option<T> {
        read(|out| unsafe { ghostty_terminal_get(self.raw, data, out) })
    }

    /// Feeds output. Answers to its queries wait in [`Self::take_replies`].
    pub fn write(&mut self, data: &[u8]) {
        unsafe { ghostty_terminal_vt_write(self.raw, data.as_ptr(), data.len()) };
    }

    /// Starts over with `history`, whose queries are old and get no answers.
    pub fn restart(&mut self, history: &[u8]) {
        unsafe { ghostty_terminal_reset(self.raw) };
        // A reset forgets it.
        self.set(GHOSTTY_TERMINAL_OPT_DEFAULT_CURSOR_BLINK, &true);
        unsafe { (*self.asked).muted = true };
        self.write(history);
        unsafe { (*self.asked).muted = false };
    }

    pub fn take_replies(&mut self) -> Vec<u8> {
        std::mem::take(unsafe { &mut (*self.asked).replies })
    }

    pub fn size(&self) -> (usize, usize) {
        self.size
    }

    pub fn resize(&mut self, cols: usize, rows: usize, cell: (f32, f32)) {
        self.cell = ((cell.0.round() as u32).max(1), (cell.1.round() as u32).max(1));
        self.resize_grid(cols, rows);
    }

    pub fn resize_grid(&mut self, cols: usize, rows: usize) {
        self.size = (cols.max(1), rows.max(1));
        unsafe { ghostty_terminal_resize(self.raw, clamp(cols), clamp(rows), self.cell.0, self.cell.1) };
    }

    pub fn set_colors(&mut self, colors: &Colors) {
        self.set(GHOSTTY_TERMINAL_OPT_COLOR_FOREGROUND, &raw_rgb(colors.foreground));
        self.set(GHOSTTY_TERMINAL_OPT_COLOR_BACKGROUND, &raw_rgb(colors.background));
        self.set(GHOSTTY_TERMINAL_OPT_COLOR_CURSOR, &raw_rgb(colors.cursor));
        if let Some(mut palette) = self.get::<[GhosttyColorRgb; 256]>(GHOSTTY_TERMINAL_DATA_COLOR_PALETTE_DEFAULT) {
            for (held, color) in palette.iter_mut().zip(colors.palette) {
                *held = raw_rgb(color);
            }
            self.set(GHOSTTY_TERMINAL_OPT_COLOR_PALETTE, &palette);
        }
    }

    /// Whether a DEC private mode is on.
    pub fn mode(&self, mode: u16) -> bool {
        let mut config = GhosttyTerminalModeConfig { mode, value: false };
        let result = unsafe { ghostty_terminal_get(self.raw, GHOSTTY_TERMINAL_DATA_MODE, ptr::from_mut(&mut config).cast()) };
        result == OK && config.value
    }

    /// Whether the program is in the middle of a synchronized update, which must not be drawn yet.
    pub fn is_updating(&self) -> bool {
        self.mode(2026)
    }

    pub fn end_update(&mut self) {
        self.set(GHOSTTY_TERMINAL_OPT_MODE, &GhosttyTerminalModeConfig { mode: 2026, value: false });
    }

    pub fn is_tracking_mouse(&self) -> bool {
        self.get(GHOSTTY_TERMINAL_DATA_MOUSE_TRACKING).unwrap_or(false)
    }

    /// Whether the program wants to know about a moving pointer with no button pressed.
    pub fn is_tracking_hover(&self) -> bool {
        self.mode(1003)
    }

    pub fn is_alternate_screen(&self) -> bool {
        self.get::<GhosttyTerminalScreen>(GHOSTTY_TERMINAL_DATA_ACTIVE_SCREEN) == Some(GHOSTTY_TERMINAL_SCREEN_ALTERNATE)
    }

    fn keyboard_flags(&self) -> u8 {
        self.get(GHOSTTY_TERMINAL_DATA_KITTY_KEYBOARD_FLAGS).unwrap_or(0)
    }

    /// Whether the program wants even plain letters as escape sequences.
    pub fn reports_all_keys(&self) -> bool {
        self.keyboard_flags() & 8 != 0
    }

    pub fn scroll(&self) -> Scroll {
        let scroll = self.get::<GhosttyTerminalScrollbar>(GHOSTTY_TERMINAL_DATA_SCROLLBAR);
        scroll.map(|at| Scroll { total: at.total as usize, offset: at.offset as usize, rows: at.len as usize }).unwrap_or_default()
    }

    /// Shows the history from this row on, or the newest output if that is further down.
    pub fn scroll_to(&mut self, row: usize) {
        let value = GhosttyTerminalScrollViewportValue { row };
        unsafe { ghostty_terminal_scroll_viewport(self.raw, GhosttyTerminalScrollViewport { tag: GHOSTTY_TERMINAL_SCROLL_VIEWPORT_ROW, value }) };
    }

    pub fn scroll_by(&mut self, rows: isize) {
        let at = self.scroll();
        let offset = at.offset.saturating_add_signed(rows).min(at.total.saturating_sub(at.rows));
        if offset != at.offset {
            self.scroll_to(offset);
        }
    }

    pub fn scroll_to_end(&mut self) {
        let value = GhosttyTerminalScrollViewportValue { row: 0 };
        unsafe { ghostty_terminal_scroll_viewport(self.raw, GhosttyTerminalScrollViewport { tag: GHOSTTY_TERMINAL_SCROLL_VIEWPORT_BOTTOM, value }) };
    }

    /// The bytes a key sends, or none if the program should not hear of it.
    pub fn encode_key(&mut self, key: &Key) -> Vec<u8> {
        let flags = self.keyboard_flags();
        if key.press == Press::Up && flags & 2 == 0 {
            return vec![];
        }
        let mut utf8 = [0; 4];
        let text = key.text.map_or("", |text| text.encode_utf8(&mut utf8));
        let held = key.modifiers;
        let types = key.text.is_some() && !held.control && !held.platform && !held.alt;
        let consumed = Modifiers { shift: held.shift && types, alt: held.alt && types, ..Default::default() };
        let bytes = unsafe {
            ghostty_key_encoder_set_from_terminal(self.key_encoder, self.raw);
            ghostty_key_event_set_action(self.key_event, match key.press {
                Press::Down => GHOSTTY_KEY_ACTION_PRESS,
                Press::Repeat => GHOSTTY_KEY_ACTION_REPEAT,
                Press::Up => GHOSTTY_KEY_ACTION_RELEASE,
            });
            ghostty_key_event_set_key(self.key_event, code(key.code));
            ghostty_key_event_set_mods(self.key_event, held.bits());
            ghostty_key_event_set_consumed_mods(self.key_event, consumed.bits());
            ghostty_key_event_set_composing(self.key_event, false);
            ghostty_key_event_set_unshifted_codepoint(self.key_event, key.plain.map_or(0, u32::from));
            ghostty_key_event_set_utf8(self.key_event, GhosttyString { ptr: text.as_ptr(), len: text.len() });
            encoded(|buffer, len, written| ghostty_key_encoder_encode(self.key_encoder, self.key_event, buffer, len, written))
        };
        if flags == 0 { self.legacy(bytes, held) } else { bytes }
    }

    /// Ghostty writes some keys as sequences that programs without the Kitty protocol do not read.
    fn legacy(&self, bytes: Vec<u8>, held: Modifiers) -> Vec<u8> {
        let control: &[u8] = match bytes.as_slice() {
            b"\x1b[96;5u" | b"\x1b[64;5u" => b"\0",
            b"\x1b[105;5u" | b"\x1b[73;5u" if !held.shift => b"\t",
            b"\x1b[109;5u" | b"\x1b[77;5u" if !held.shift => b"\r",
            b"\x1b[91;5u" => b"\x1b",
            _ => {
                // xterm-256color names the modified F3 as xterm sends it. Only a program that
                // reads terminfo turns the keypad mode on.
                let digits = bytes.strip_prefix(b"\x1b[13;").and_then(|rest| rest.strip_suffix(b"~"));
                return match digits.filter(|digits| digits.iter().all(u8::is_ascii_digit) && self.mode(66)) {
                    Some(digits) => [b"\x1b[1;", digits, b"R"].concat(),
                    None => bytes,
                };
            }
        };
        if held.platform { bytes } else { control.to_vec() }
    }

    /// Text as the program expects a paste.
    pub fn encode_paste(&self, text: &str) -> Vec<u8> {
        // Every \r and \n counts as an Enter, and Windows clipboards hold both.
        let text = text.replace("\r\n", "\n");
        if text.is_empty() {
            return vec![];
        }
        let bracketed = self.mode(2004);
        encoded(|buffer, len, written| {
            // It replaces unsafe bytes in place, so each run gets a copy.
            let mut data = text.clone().into_bytes();
            unsafe { ghostty_paste_encode(data.as_mut_ptr().cast(), data.len(), bracketed, buffer, len, written) }
        })
    }

    /// What tells the program that the terminal gained or lost the focus, if it asked.
    pub fn encode_focus(&self, focused: bool) -> Vec<u8> {
        if !self.mode(1004) {
            return vec![];
        }
        let event = if focused { GHOSTTY_FOCUS_GAINED } else { GHOSTTY_FOCUS_LOST };
        encoded(|buffer, len, written| unsafe { ghostty_focus_encode(event, buffer, len, written) })
    }

    pub fn encode_mouse(&mut self, mouse: &Mouse) -> Vec<u8> {
        let pixels = self.mode(1016);
        // The encoder counts in whole pixels, so cells of another size are scaled to them.
        let axis = |position: f32, cell: f32, whole: u32, count: usize| {
            let position = if pixels { position } else { position * whole as f32 / cell };
            (position.max(0.), whole * count as u32)
        };
        let (x, width) = axis(mouse.x, mouse.cell.0, self.cell.0, self.size.0);
        let (y, height) = axis(mouse.y, mouse.cell.1, self.cell.1, self.size.1);
        let size = GhosttyMouseEncoderSize {
            size: size_of::<GhosttyMouseEncoderSize>(),
            screen_width: width,
            screen_height: height,
            cell_width: self.cell.0,
            cell_height: self.cell.1,
            padding_top: 0,
            padding_bottom: 0,
            padding_right: 0,
            padding_left: 0,
        };
        unsafe {
            ghostty_mouse_encoder_set_from_terminal(self.mouse_encoder, self.raw);
            ghostty_mouse_encoder_set(self.mouse_encoder, GHOSTTY_MOUSE_ENCODER_OPT_SIZE, ptr::from_ref(&size).cast());
            ghostty_mouse_encoder_set(self.mouse_encoder, GHOSTTY_MOUSE_ENCODER_OPT_ANY_BUTTON_PRESSED, ptr::from_ref(&mouse.any_pressed).cast());
            ghostty_mouse_encoder_set(self.mouse_encoder, GHOSTTY_MOUSE_ENCODER_OPT_TRACK_LAST_CELL, ptr::from_ref(&true).cast());
            ghostty_mouse_event_set_action(self.mouse_event, match mouse.action {
                MouseAction::Press => GHOSTTY_MOUSE_ACTION_PRESS,
                MouseAction::Release => GHOSTTY_MOUSE_ACTION_RELEASE,
                MouseAction::Motion => GHOSTTY_MOUSE_ACTION_MOTION,
            });
            match mouse.button {
                None => ghostty_mouse_event_clear_button(self.mouse_event),
                Some(button) => ghostty_mouse_event_set_button(self.mouse_event, match button {
                    Button::Left => GHOSTTY_MOUSE_BUTTON_LEFT,
                    Button::Right => GHOSTTY_MOUSE_BUTTON_RIGHT,
                    Button::Middle => GHOSTTY_MOUSE_BUTTON_MIDDLE,
                    Button::WheelUp => GHOSTTY_MOUSE_BUTTON_FOUR,
                    Button::WheelDown => GHOSTTY_MOUSE_BUTTON_FIVE,
                    Button::Back => GHOSTTY_MOUSE_BUTTON_EIGHT,
                    Button::Forward => GHOSTTY_MOUSE_BUTTON_NINE,
                }),
            };
            ghostty_mouse_event_set_mods(self.mouse_event, mouse.modifiers.bits());
            ghostty_mouse_event_set_position(self.mouse_event, GhosttyMousePosition { x, y });
            encoded(|buffer, len, written| ghostty_mouse_encoder_encode(self.mouse_encoder, self.mouse_event, buffer, len, written))
        }
    }

    fn grid_ref(&self, at: Point, tag: GhosttyPointTag) -> Option<GhosttyGridRef> {
        let coordinate = GhosttyPointCoordinate { x: at.x.min(self.size.0 - 1) as u16, y: at.y as u32 };
        let mut out = MaybeUninit::zeroed();
        let result = unsafe { ghostty_terminal_grid_ref(self.raw, GhosttyPoint { tag, value: GhosttyPointValue { coordinate } }, out.as_mut_ptr()) };
        (result == OK).then(|| unsafe { out.assume_init() })
    }

    fn point(&self, at: &GhosttyGridRef, tag: GhosttyPointTag) -> Option<Point> {
        let mut out = GhosttyPointCoordinate { x: 0, y: 0 };
        let result = unsafe { ghostty_terminal_point_from_grid_ref(self.raw, at, tag, &mut out) };
        (result == OK).then(|| Point { x: out.x.into(), y: out.y as usize })
    }

    /// From a place in the view to the same place counted from the start of the history.
    pub fn in_history(&self, at: Point) -> Option<Point> {
        self.point(&self.grid_ref(at, GHOSTTY_POINT_TAG_VIEWPORT)?, GHOSTTY_POINT_TAG_SCREEN)
    }

    fn selection_ends(&self, selection: &GhosttySelection) -> Option<(Point, Point)> {
        Some((self.point(&selection.start, GHOSTTY_POINT_TAG_SCREEN)?, self.point(&selection.end, GHOSTTY_POINT_TAG_SCREEN)?))
    }

    /// Selects between two places in the history, both included.
    pub fn select(&mut self, anchor: Point, end: Point) {
        if let (Some(start), Some(end)) = (self.grid_ref(anchor, GHOSTTY_POINT_TAG_SCREEN), self.grid_ref(end, GHOSTTY_POINT_TAG_SCREEN)) {
            self.set(GHOSTTY_TERMINAL_OPT_SELECTION, &GhosttySelection { start, end, rectangle: false });
        }
    }

    /// Selects the word at a place in the view. Returns its ends in the history.
    pub fn select_word(&mut self, at: Point) -> Option<(Point, Point)> {
        let options = GhosttyTerminalSelectWordOptions {
            size: size_of::<GhosttyTerminalSelectWordOptions>(),
            ref_: self.grid_ref(at, GHOSTTY_POINT_TAG_VIEWPORT)?,
            boundary_codepoints: ptr::null(),
            boundary_codepoints_len: 0,
        };
        self.select_found(|raw, out| unsafe { ghostty_terminal_select_word(raw, &options, out) })
    }

    pub fn select_line(&mut self, at: Point) -> Option<(Point, Point)> {
        let options = GhosttyTerminalSelectLineOptions {
            size: size_of::<GhosttyTerminalSelectLineOptions>(),
            ref_: self.grid_ref(at, GHOSTTY_POINT_TAG_VIEWPORT)?,
            whitespace: ptr::null(),
            whitespace_len: 0,
            semantic_prompt_boundary: false,
        };
        self.select_found(|raw, out| unsafe { ghostty_terminal_select_line(raw, &options, out) })
    }

    pub fn select_all(&mut self) -> Option<(Point, Point)> {
        self.select_found(|raw, out| unsafe { ghostty_terminal_select_all(raw, out) })
    }

    fn select_found(&mut self, find: impl FnOnce(GhosttyTerminal, *mut GhosttySelection) -> GhosttyResult) -> Option<(Point, Point)> {
        let mut out = MaybeUninit::zeroed();
        if find(self.raw, out.as_mut_ptr()) != OK {
            return None;
        }
        let selection = unsafe { out.assume_init() };
        let ends = self.selection_ends(&selection)?;
        self.set(GHOSTTY_TERMINAL_OPT_SELECTION, &selection);
        Some(ends)
    }

    pub fn deselect(&mut self) {
        unsafe { ghostty_terminal_set(self.raw, GHOSTTY_TERMINAL_OPT_SELECTION, ptr::null()) };
    }

    /// The selection's ends in the history, in the order they were given.
    pub fn selection(&self) -> Option<(Point, Point)> {
        self.selection_ends(&self.get(GHOSTTY_TERMINAL_DATA_SELECTION)?)
    }

    /// The selected text. `joined` puts lines that wrapped back together.
    pub fn selection_text(&self, joined: bool) -> String {
        let Some(selection) = self.get::<GhosttySelection>(GHOSTTY_TERMINAL_DATA_SELECTION) else { return String::new() };
        self.text(&selection, joined)
    }

    fn text(&self, selection: &GhosttySelection, joined: bool) -> String {
        unsafe {
            let formatter = made(|out| ghostty_formatter_terminal_new(ptr::null(), out, self.raw));
            ghostty_formatter_set(formatter, GHOSTTY_FORMATTER_OPT_SELECTION, ptr::from_ref(selection).cast());
            ghostty_formatter_set(formatter, GHOSTTY_FORMATTER_OPT_UNWRAP, ptr::from_ref(&joined).cast());
            let (mut out, mut len) = (ptr::null_mut(), 0);
            let result = ghostty_formatter_format_alloc(formatter, ptr::null(), &mut out, &mut len);
            ghostty_formatter_free(formatter);
            // Blank cells give no text and no memory.
            if result != OK || out.is_null() {
                return String::new();
            }
            let text = String::from_utf8_lossy(std::slice::from_raw_parts(out, len)).into_owned();
            ghostty_free(ptr::null(), out, len);
            text
        }
    }

    /// All text, one line per row, and the place in the history where it starts.
    pub fn all_text(&self) -> Option<(String, Point)> {
        let mut out = MaybeUninit::zeroed();
        if unsafe { ghostty_terminal_select_all(self.raw, out.as_mut_ptr()) } != OK {
            return None;
        }
        let selection = unsafe { out.assume_init() };
        Some((self.text(&selection, false), self.selection_ends(&selection)?.0))
    }

    /// The address a program attached to a cell in the view.
    pub fn hyperlink(&self, at: Point) -> Option<String> {
        let at = self.grid_ref(at, GHOSTTY_POINT_TAG_VIEWPORT)?;
        let uri = encoded(|buffer, len, written| unsafe { ghostty_grid_ref_hyperlink_uri(&at, buffer, len, written) });
        (!uri.is_empty()).then(|| String::from_utf8_lossy(&uri).into_owned())
    }

    /// The view as it is now. Reads only the rows that changed since the last call.
    pub fn frame(&mut self) -> Frame {
        let get = |render: GhosttyRenderState, data, out| unsafe { ghostty_render_state_get(render, data, out) };
        if unsafe { ghostty_render_state_update(self.render, self.raw) } != OK {
            return self.frame.clone();
        }
        let render = self.render;
        let mut colors = GhosttyRenderStateColors { size: size_of::<GhosttyRenderStateColors>(), ..unsafe { std::mem::zeroed() } };
        get(render, GHOSTTY_RENDER_STATE_DATA_COLORS, ptr::from_mut(&mut colors).cast());
        let mut cursor = GhosttyRenderStateCursor { size: size_of::<GhosttyRenderStateCursor>(), ..unsafe { std::mem::zeroed() } };
        get(render, GHOSTTY_RENDER_STATE_DATA_CURSOR, ptr::from_mut(&mut cursor).cast());
        let size = |data| usize::from(read::<u16>(|out| get(render, data, out)).unwrap_or(0));
        let (cols, rows) = (size(GHOSTTY_RENDER_STATE_DATA_COLS), size(GHOSTTY_RENDER_STATE_DATA_ROWS));
        let (foreground, background) = (rgb(colors.foreground), rgb(colors.background));
        let dirty = read::<GhosttyRenderStateDirty>(|out| get(render, GHOSTTY_RENDER_STATE_DATA_DIRTY, out)).unwrap_or(GHOSTTY_RENDER_STATE_DIRTY_FULL);
        let frame = &self.frame;
        // New default colours do not mark any row.
        let whole = dirty == GHOSTTY_RENDER_STATE_DIRTY_FULL || (frame.cols, frame.lines.len()) != (cols, rows) || (frame.foreground, frame.background) != (foreground, background);
        if whole || dirty != GHOSTTY_RENDER_STATE_DIRTY_FALSE {
            get(render, GHOSTTY_RENDER_STATE_DATA_ROW_ITERATOR, ptr::from_mut(&mut self.rows).cast());
            let mut lines = std::mem::take(&mut self.frame.lines);
            lines.resize_with(rows, Arc::default);
            for held in &mut lines {
                if !unsafe { ghostty_render_state_row_iterator_next(self.rows) } {
                    break;
                }
                let changed = whole || read(|out| unsafe { ghostty_render_state_row_get(self.rows, GHOSTTY_RENDER_STATE_ROW_DATA_DIRTY, out) }).unwrap_or(true);
                if changed {
                    let line = self.line(cols, foreground, background, &colors.palette);
                    if **held != line {
                        *held = Arc::new(line);
                    }
                }
            }
            self.frame.lines = lines;
            unsafe { ghostty_render_state_clean(render) };
        }
        (self.frame.cols, self.frame.foreground, self.frame.background) = (cols, foreground, background);
        self.frame.scroll = self.scroll();
        self.frame.cursor = (cursor.visible && cursor.viewport_has_value).then(|| Cursor {
            at: Point { x: usize::from(cursor.viewport_x) - usize::from(cursor.wide_tail && cursor.viewport_x > 0), y: cursor.viewport_y.into() },
            shape: match cursor.visual_style {
                GHOSTTY_CURSOR_STYLE_BAR => Shape::Bar,
                GHOSTTY_CURSOR_STYLE_UNDERLINE => Shape::Underline,
                GHOSTTY_CURSOR_STYLE_BLOCK_HOLLOW => Shape::Hollow,
                _ => Shape::Block,
            },
            blinks: cursor.blinking,
            color: if colors.cursor_has_value { rgb(colors.cursor) } else { foreground },
        });
        self.frame.clone()
    }

    fn line(&mut self, cols: usize, foreground: Rgb, background: Rgb, palette: &[GhosttyColorRgb; 256]) -> Line {
        let row = |data, out| unsafe { ghostty_render_state_row_get(self.rows, data, out) };
        let raw = read::<GhosttyRow>(|out| row(GHOSTTY_RENDER_STATE_ROW_DATA_RAW, out)).unwrap_or(0);
        let flag = |data| read::<bool>(|out| unsafe { ghostty_row_get(raw, data, out) }).unwrap_or(false);
        let mut selected = GhosttyRenderStateRowSelection { size: size_of::<GhosttyRenderStateRowSelection>(), start_x: 0, end_x: 0 };
        let has_selection = row(GHOSTTY_RENDER_STATE_ROW_DATA_SELECTION, ptr::from_mut(&mut selected).cast()) == OK;
        let mut line = Line {
            cells: Vec::with_capacity(cols),
            selected: has_selection.then(|| (selected.start_x.into(), selected.end_x.into())),
            wraps: flag(GHOSTTY_ROW_DATA_WRAP),
            continues: flag(GHOSTTY_ROW_DATA_WRAP_CONTINUATION),
        };
        row(GHOSTTY_RENDER_STATE_ROW_DATA_CELLS, ptr::from_mut(&mut self.cells).cast());
        while line.cells.len() < cols && unsafe { ghostty_render_state_row_cells_next(self.cells) } {
            line.cells.push(self.read_cell(foreground, background, palette));
        }
        line.cells.resize(cols, Cell { foreground, background, ..Default::default() });
        line
    }

    fn read_cell(&self, foreground: Rgb, background: Rgb, palette: &[GhosttyColorRgb; 256]) -> Cell {
        let get = |data, out| unsafe { ghostty_render_state_row_cells_get(self.cells, data, out) };
        let raw = read::<GhosttyCell>(|out| get(GHOSTTY_RENDER_STATE_ROW_CELLS_DATA_RAW, out)).unwrap_or(0);
        let mut cell = Cell { foreground, background, ..Default::default() };
        if raw == 0 {
            return cell;
        }
        let of = |data, out| unsafe { ghostty_cell_get(raw, data, out) };
        cell.width = match read::<GhosttyCellWide>(|out| of(GHOSTTY_CELL_DATA_WIDE, out)) {
            Some(GHOSTTY_CELL_WIDE_WIDE) => Width::Wide,
            Some(GHOSTTY_CELL_WIDE_SPACER_TAIL) => Width::Tail,
            Some(GHOSTTY_CELL_WIDE_SPACER_HEAD) => Width::Head,
            _ => Width::Narrow,
        };
        cell.character = read::<u32>(|out| of(GHOSTTY_CELL_DATA_CODEPOINT, out)).and_then(char::from_u32).unwrap_or('\0');
        if read::<GhosttyCellContentTag>(|out| of(GHOSTTY_CELL_DATA_CONTENT_TAG, out)) == Some(GHOSTTY_CELL_CONTENT_CODEPOINT_GRAPHEME) {
            let count = read::<u32>(|out| get(GHOSTTY_RENDER_STATE_ROW_CELLS_DATA_GRAPHEMES_LEN, out)).unwrap_or(0) as usize;
            let mut codepoints = vec![0u32; count];
            let mut buffer = GhosttyCodepointBuffer { ptr: codepoints.as_mut_ptr(), cap: count, len: 0 };
            if get(GHOSTTY_RENDER_STATE_ROW_CELLS_DATA_GRAPHEMES_BUF, ptr::from_mut(&mut buffer).cast()) == OK {
                cell.marks = Some(codepoints.into_iter().skip(1).filter_map(char::from_u32).collect::<String>().into());
            }
        }
        if let Some(color) = read(|out| get(GHOSTTY_RENDER_STATE_ROW_CELLS_DATA_BG_COLOR, out)) {
            cell.background = rgb(color);
        }
        if !read::<bool>(|out| of(GHOSTTY_CELL_DATA_HAS_STYLING, out)).unwrap_or(false) {
            return cell;
        }
        if let Some(color) = read(|out| get(GHOSTTY_RENDER_STATE_ROW_CELLS_DATA_FG_COLOR, out)) {
            cell.foreground = rgb(color);
        }
        let Some(style) = read::<GhosttyStyle>(|out| get(GHOSTTY_RENDER_STATE_ROW_CELLS_DATA_STYLE, out)) else { return cell };
        let has = |bit: u32| u32::from(style.flags) & 1 << bit != 0;
        (cell.bold, cell.italic, cell.invisible, cell.strikethrough, cell.overline) = (has(0), has(1), has(5), has(6), has(7));
        if has(4) {
            std::mem::swap(&mut cell.foreground, &mut cell.background);
        }
        if has(2) {
            let faint = |front: u8, back: u8| ((u32::from(front) * 155 + u32::from(back) * 100) / 255) as u8;
            let (front, back) = (cell.foreground, cell.background);
            cell.foreground = Rgb { r: faint(front.r, back.r), g: faint(front.g, back.g), b: faint(front.b, back.b) };
        }
        cell.underline = match style.flags >> 8 & 7 {
            0 => Underline::None,
            2 => Underline::Double,
            3 => Underline::Curly,
            4 => Underline::Dotted,
            5 => Underline::Dashed,
            _ => Underline::Single,
        };
        cell.underline_color = match i32::from(style.underline_color.tag) {
            GHOSTTY_STYLE_COLOR_RGB => Some(rgb(unsafe { style.underline_color.value.rgb })),
            GHOSTTY_STYLE_COLOR_PALETTE => Some(rgb(palette[usize::from(unsafe { style.underline_color.value.palette })])),
            _ => None,
        };
        cell
    }
}

impl Drop for Terminal {
    fn drop(&mut self) {
        unsafe {
            ghostty_mouse_event_free(self.mouse_event);
            ghostty_mouse_encoder_free(self.mouse_encoder);
            ghostty_key_event_free(self.key_event);
            ghostty_key_encoder_free(self.key_encoder);
            ghostty_render_state_row_cells_free(self.cells);
            ghostty_render_state_row_iterator_free(self.rows);
            ghostty_render_state_free(self.render);
            ghostty_terminal_free(self.raw);
            drop(Box::from_raw(self.asked));
        }
    }
}

fn clamp(cells: usize) -> u16 {
    cells.clamp(1, 65_535) as u16
}

/// The version of the library, with the revision it was built from.
pub fn version() -> &'static str {
    unsafe { std::ffi::CStr::from_ptr(ghostty_version()) }.to_str().unwrap_or_default()
}

/// The library numbers the W3C key codes in this order.
fn code(name: &str) -> GhosttyKey {
    CODES.iter().position(|code| *code == name).map_or(GHOSTTY_KEY_UNIDENTIFIED, |index| index as GhosttyKey)
}

#[rustfmt::skip]
const CODES: [&str; 176] = [
    "Unidentified", "Backquote", "Backslash", "BracketLeft", "BracketRight", "Comma", "Digit0", "Digit1", "Digit2",
    "Digit3", "Digit4", "Digit5", "Digit6", "Digit7", "Digit8", "Digit9", "Equal", "IntlBackslash", "IntlRo", "IntlYen",
    "KeyA", "KeyB", "KeyC", "KeyD", "KeyE", "KeyF", "KeyG", "KeyH", "KeyI", "KeyJ", "KeyK", "KeyL", "KeyM", "KeyN", "KeyO",
    "KeyP", "KeyQ", "KeyR", "KeyS", "KeyT", "KeyU", "KeyV", "KeyW", "KeyX", "KeyY", "KeyZ", "Minus", "Period", "Quote",
    "Semicolon", "Slash", "AltLeft", "AltRight", "Backspace", "CapsLock", "ContextMenu", "ControlLeft", "ControlRight",
    "Enter", "MetaLeft", "MetaRight", "ShiftLeft", "ShiftRight", "Space", "Tab", "Convert", "KanaMode", "NonConvert",
    "Delete", "End", "Help", "Home", "Insert", "PageDown", "PageUp", "ArrowDown", "ArrowLeft", "ArrowRight", "ArrowUp",
    "NumLock", "Numpad0", "Numpad1", "Numpad2", "Numpad3", "Numpad4", "Numpad5", "Numpad6", "Numpad7", "Numpad8", "Numpad9",
    "NumpadAdd", "NumpadBackspace", "NumpadClear", "NumpadClearEntry", "NumpadComma", "NumpadDecimal", "NumpadDivide",
    "NumpadEnter", "NumpadEqual", "NumpadMemoryAdd", "NumpadMemoryClear", "NumpadMemoryRecall", "NumpadMemoryStore",
    "NumpadMemorySubtract", "NumpadMultiply", "NumpadParenLeft", "NumpadParenRight", "NumpadSubtract", "NumpadSeparator",
    "NumpadArrowUp", "NumpadArrowDown", "NumpadArrowRight", "NumpadArrowLeft", "NumpadBegin", "NumpadHome", "NumpadEnd",
    "NumpadInsert", "NumpadDelete", "NumpadPageUp", "NumpadPageDown", "Escape", "F1", "F2", "F3", "F4", "F5", "F6", "F7",
    "F8", "F9", "F10", "F11", "F12", "F13", "F14", "F15", "F16", "F17", "F18", "F19", "F20", "F21", "F22", "F23", "F24",
    "F25", "Fn", "FnLock", "PrintScreen", "ScrollLock", "Pause", "BrowserBack", "BrowserFavorites", "BrowserForward",
    "BrowserHome", "BrowserRefresh", "BrowserSearch", "BrowserStop", "Eject", "LaunchApp1", "LaunchApp2", "LaunchMail",
    "MediaPlayPause", "MediaSelect", "MediaStop", "MediaTrackNext", "MediaTrackPrevious", "Power", "Sleep",
    "AudioVolumeDown", "AudioVolumeMute", "AudioVolumeUp", "WakeUp", "Copy", "Cut", "Paste",
];

#[cfg(test)]
mod tests;
