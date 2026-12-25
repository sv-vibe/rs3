//! Draws a terminal's cells. A row is shaped once and drawn again until it changes.
use super::{
    shapes::{self, Shape},
    surface::{PADDING, Surface},
};
use gpui_kit::{component::ActiveTheme as _, *};
use rs3_ghostty::{Cell, Colors, Line, Rgb, Shape as CursorShape, Underline, Width};
use std::{rc::Rc, sync::Arc};

const FONT_SIZE: Pixels = px(12.);
const LINE_HEIGHT: f32 = 1.35;
/// Icons that prompts and file listings use, which few fonts have. Bundled, as the web app does.
const SYMBOLS: &str = "Symbols Nerd Font Mono";

const LIGHT: [u32; 16] = [
    0x000000, 0xcd3131, 0x107c10, 0x949800, 0x0451a5, 0xbc05bc, 0x0598bc, 0x555555, 0x666666, 0xcd3131, 0x14ce14, 0xb5ba00, 0x0451a5, 0xbc05bc, 0x0598bc, 0xa5a5a5,
];
const DARK: [u32; 16] = [
    0x000000, 0xcd3131, 0x0dbc79, 0xe5e510, 0x2472c8, 0xbc3fbc, 0x11a8cd, 0xe5e5e5, 0x666666, 0xf14c4c, 0x23d18b, 0xf5f543, 0x3b8eea, 0xd670d6, 0x29b8db, 0xe5e5e5,
];

pub fn init(cx: &mut App) {
    let font = include_bytes!("../../fonts/SymbolsNerdFontMono-Regular.ttf");
    if let Err(error) = cx.text_system().add_fonts(vec![font.as_slice().into()]) {
        eprintln!("the terminal's symbols failed to load: {error}");
    }
}

pub fn colors(cx: &App) -> Colors {
    let from = |color: Hsla| {
        let color = Rgba::from(color);
        let byte = |part: f32| (part.clamp(0., 1.) * 255.).round() as u8;
        Rgb { r: byte(color.r), g: byte(color.g), b: byte(color.b) }
    };
    let hex = |color: u32| Rgb { r: (color >> 16) as u8, g: (color >> 8) as u8, b: color as u8 };
    let theme = cx.theme();
    let dark = theme.is_dark();
    Colors { foreground: from(theme.foreground), background: from(theme.background), cursor: hex(if dark { 0xb4cbff } else { 0x26384e }), palette: (if dark { DARK } else { LIGHT }).map(hex) }
}

fn hsla(color: Rgb) -> Hsla {
    rgb(u32::from(color.r) << 16 | u32::from(color.g) << 8 | u32::from(color.b)).into()
}

fn font(family: &SharedString, bold: bool, italic: bool) -> Font {
    Font {
        family: family.clone(),
        // A ligature would take the place of several cells.
        features: FontFeatures(Arc::new(vec![("calt".into(), 0), ("liga".into(), 0)])),
        fallbacks: Some(FontFallbacks::from_fonts(vec![SYMBOLS.into()])),
        weight: if bold { FontWeight::BOLD } else { FontWeight::NORMAL },
        style: if italic { FontStyle::Italic } else { FontStyle::Normal },
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Metrics {
    pub width: Pixels,
    pub height: Pixels,
    baseline: Pixels,
    family: SharedString,
}

impl Metrics {
    pub fn read(window: &Window, cx: &App) -> Self {
        let family = cx.theme().mono_font_family.clone();
        let text = window.text_system();
        let id = text.resolve_font(&font(&family, false, false));
        let width = text.layout_width(id, FONT_SIZE, 'M').max(px(1.));
        let (ascent, descent) = (text.ascent(id, FONT_SIZE), text.descent(id, FONT_SIZE).abs());
        let height = (FONT_SIZE * LINE_HEIGHT).round().max((ascent + descent).ceil());
        Self { width, height, baseline: ((height - ascent - descent) / 2. + ascent).round(), family }
    }
}

struct Piece {
    column: usize,
    /// Moves a character that does not fill its cells to their middle.
    shift: Pixels,
    text: ShapedLine,
}

/// What a row looks like, in cells from its left edge.
pub struct Row {
    fills: Vec<(usize, usize, Hsla)>,
    pieces: Vec<Piece>,
    shapes: Vec<(usize, usize, Shape, Hsla)>,
    rules: Vec<(usize, usize, Rule, Hsla)>,
}

#[derive(Clone, Copy, PartialEq)]
enum Rule {
    Under(Underline),
    Through,
    Over,
}

/// Whether a character is as wide as its cell in any font, so that it can be shaped along with others.
fn is_plain(cell: &Cell) -> bool {
    cell.width == Width::Narrow && cell.marks.is_none() && matches!(cell.character, ' '..='~' | '\u{a0}'..='\u{52f}' | '\u{2010}'..='\u{2027}')
}

fn ink(text: &str, cell: &Cell, color: Hsla, room: Pixels, metrics: &Metrics, window: &Window) -> (ShapedLine, Pixels) {
    let run = |len| TextRun { len, font: font(&metrics.family, cell.bold, cell.italic), color, background_color: None, underline: None, strikethrough: None };
    let shape = |size| window.text_system().shape_line(text.to_owned().into(), size, &[run(text.len())], None);
    let line = shape(FONT_SIZE);
    let line = if line.width() > room * 1.02 { shape(FONT_SIZE * (room / line.width())) } else { line };
    let shift = ((room - line.width()) / 2.).max(px(0.));
    (line, shift)
}

impl Row {
    fn new(line: &Line, background: Rgb, metrics: &Metrics, window: &Window) -> Self {
        let mut row = Self { fills: vec![], pieces: vec![], shapes: vec![], rules: vec![] };
        let (mut text, mut runs, mut start) = (String::new(), Vec::<TextRun>::new(), 0);
        for (x, cell) in line.cells.iter().enumerate() {
            let color = hsla(cell.foreground);
            if cell.background != background {
                let fill = hsla(cell.background);
                match row.fills.last_mut() {
                    Some((_, end, held)) if *end == x && *held == fill => *end += 1,
                    _ => row.fills.push((x, x + 1, fill)),
                }
            }
            if !cell.invisible {
                row.rule(x, cell, color);
            }
            let shape = shapes::of(cell.character).filter(|_| cell.marks.is_none());
            let is_empty = cell.invisible || cell.character == '\0' || matches!(cell.width, Width::Tail | Width::Head) || shape.is_some();
            if is_empty || is_plain(cell) {
                // Blanks stay in the text, so it is not cut at every space.
                let character = if is_empty { ' ' } else { cell.character };
                let len = character.len_utf8();
                if text.is_empty() {
                    start = x;
                }
                text.push(character);
                match runs.last_mut() {
                    Some(run) if character == ' ' || run.color == color && (run.font.weight == FontWeight::BOLD) == cell.bold && (run.font.style == FontStyle::Italic) == cell.italic => run.len += len,
                    _ => runs.push(TextRun { len, font: font(&metrics.family, cell.bold, cell.italic), color, background_color: None, underline: None, strikethrough: None }),
                }
            } else {
                row.flush(&mut text, &mut runs, start, metrics, window);
                let mut own = String::new();
                cell.push_text(&mut own);
                let cells = if cell.width == Width::Wide { 2. } else { 1. };
                let (shaped, shift) = ink(&own, cell, color, metrics.width * cells, metrics, window);
                row.pieces.push(Piece { column: x, shift, text: shaped });
            }
            if let Some(shape) = shape.filter(|_| !cell.invisible) {
                match row.shapes.last_mut() {
                    // A straight line across several cells is one line.
                    Some((_, end, held, ink)) if *end == x && *ink == color && *held == shape && matches!(shape, Shape::Lines([0, _, 0, _])) => *end += 1,
                    _ => row.shapes.push((x, x + 1, shape, color)),
                }
            }
        }
        row.flush(&mut text, &mut runs, start, metrics, window);
        row
    }

    fn flush(&mut self, text: &mut String, runs: &mut Vec<TextRun>, column: usize, metrics: &Metrics, window: &Window) {
        let (text, mut runs) = (std::mem::take(text), std::mem::take(runs));
        let kept = text.trim_end_matches(' ').len();
        if kept == 0 {
            return;
        }
        let mut left = kept;
        runs.retain_mut(|run| {
            run.len = run.len.min(left);
            left -= run.len;
            run.len > 0
        });
        let text = window.text_system().shape_line(text[..kept].to_owned().into(), FONT_SIZE, &runs, Some(metrics.width));
        self.pieces.push(Piece { column, shift: px(0.), text });
    }

    fn rule(&mut self, x: usize, cell: &Cell, color: Hsla) {
        let under = (cell.underline != Underline::None).then(|| (Rule::Under(cell.underline), cell.underline_color.map_or(color, hsla)));
        let others = [(cell.strikethrough, Rule::Through), (cell.overline, Rule::Over)].into_iter().filter(|(has, _)| *has).map(|(_, rule)| (rule, color));
        for (rule, color) in under.into_iter().chain(others) {
            match self.rules.iter_mut().rev().find(|(_, end, held, ink)| *end == x && *held == rule && *ink == color) {
                Some((_, end, ..)) => *end += 1,
                None => self.rules.push((x, x + 1, rule, color)),
            }
        }
    }
}

fn paint_text(piece: &ShapedLine, at: Point<Pixels>, metrics: &Metrics, window: &mut Window, cx: &mut App) {
    // GPUI centres a line's letters in its height; every font here has to stand on the row's own line.
    let base = (metrics.height + piece.ascent - piece.descent) / 2.;
    let _ = piece.paint(at + point(px(0.), metrics.baseline - base), metrics.height, TextAlign::Left, None, window, cx);
}

fn paint_rule(rule: Rule, bounds: Bounds<Pixels>, color: Hsla, window: &mut Window) {
    let mut line = |y: Pixels, left: Pixels, width: Pixels| window.paint_quad(fill(Bounds::new(point(left, y), size(width, px(1.))), color));
    let (left, width) = (bounds.left(), bounds.size.width);
    let under = bounds.bottom() - px(2.);
    match rule {
        Rule::Through => line(bounds.top() + (bounds.size.height * 0.55).floor(), left, width),
        Rule::Over => line(bounds.top() + px(1.), left, width),
        Rule::Under(Underline::Double) => {
            line(under - px(1.), left, width);
            line(under + px(1.), left, width);
        }
        Rule::Under(Underline::Curly) => window.paint_underline(point(left, under - px(1.)), width, &UnderlineStyle { thickness: px(1.), color: Some(color), wavy: true }),
        Rule::Under(style @ (Underline::Dotted | Underline::Dashed)) => {
            let (dash, step) = if style == Underline::Dotted { (1., 2.) } else { (3., 5.) };
            let mut at = 0.;
            while at < f32::from(width) {
                line(under, left + px(at), px(dash).min(width - px(at)));
                at += step;
            }
        }
        Rule::Under(_) => line(under, left, width),
    }
}

/// The cells and what the pointer does to them.
pub struct Grid(pub Entity<Surface>);

impl Element for Grid {
    type RequestLayoutState = ();
    type PrepaintState = Hitbox;

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static std::panic::Location<'static>> {
        None
    }

    fn request_layout(&mut self, _: Option<&GlobalElementId>, _: Option<&InspectorElementId>, window: &mut Window, cx: &mut App) -> (LayoutId, ()) {
        let style = Style { size: size(relative(1.).into(), relative(1.).into()), ..Default::default() };
        (window.request_layout(style, [], cx), ())
    }

    fn prepaint(&mut self, _: Option<&GlobalElementId>, _: Option<&InspectorElementId>, bounds: Bounds<Pixels>, _: &mut (), window: &mut Window, cx: &mut App) -> Hitbox {
        self.0.update(cx, |surface, cx| {
            surface.lay_out(bounds, window, cx);
            for (y, line) in surface.frame.lines.iter().enumerate() {
                if surface.rows[y].as_ref().is_none_or(|(held, _)| !Arc::ptr_eq(held, line)) {
                    surface.rows[y] = Some((line.clone(), Rc::new(Row::new(line, surface.frame.background, &surface.metrics, window))));
                }
            }
        });
        window.insert_hitbox(bounds, HitboxBehavior::Normal)
    }

    fn paint(&mut self, _: Option<&GlobalElementId>, _: Option<&InspectorElementId>, bounds: Bounds<Pixels>, _: &mut (), hitbox: &mut Hitbox, window: &mut Window, cx: &mut App) {
        let focus = self.0.read(cx).focus.clone();
        window.handle_input(&focus, ElementInputHandler::new(bounds, self.0.clone()), cx);
        let is_link = self.0.read(cx).hover.is_some();
        window.set_cursor_style(if is_link { CursorStyle::PointingHand } else { CursorStyle::IBeam }, hitbox);
        window.with_content_mask(Some(ContentMask { bounds }), |window| paint(&self.0, bounds, window, cx));
        self.listen(hitbox.clone(), window);
    }
}

impl Grid {
    fn listen(&self, hitbox: Hitbox, window: &mut Window) {
        let (surface, over) = (self.0.clone(), hitbox.clone());
        window.on_mouse_event(move |event: &MouseDownEvent, phase, window, cx| {
            if phase == DispatchPhase::Bubble && over.is_hovered(window) {
                surface.update(cx, |surface, cx| surface.mouse_down(event, window, cx));
            }
        });
        let (surface, over) = (self.0.clone(), hitbox.clone());
        window.on_mouse_event(move |event: &MouseMoveEvent, phase, window, cx| {
            let is_over = over.is_hovered(window);
            // A drag goes on outside.
            if phase == DispatchPhase::Capture && (is_over || surface.read(cx).is_watched()) {
                surface.update(cx, |surface, cx| surface.mouse_move(event, is_over, cx));
            }
        });
        let surface = self.0.clone();
        window.on_mouse_event(move |event: &MouseUpEvent, phase, _, cx| {
            if phase == DispatchPhase::Capture && surface.read(cx).is_pressed() {
                surface.update(cx, |surface, cx| surface.mouse_up(event, cx));
            }
        });
        let surface = self.0.clone();
        window.on_mouse_event(move |event: &ScrollEvent, phase, window, cx| {
            if phase == DispatchPhase::Bubble && hitbox.should_handle_scroll(window) {
                surface.update(cx, |surface, cx| surface.wheel(event, cx));
                cx.stop_propagation();
            }
        });
    }
}

fn paint(entity: &Entity<Surface>, bounds: Bounds<Pixels>, window: &mut Window, cx: &mut App) {
    let dark = cx.theme().is_dark();
    let selection: Hsla = if dark { rgba(0xb4cbff40) } else { rgba(0x253f6333) }.into();
    let thumb_color = cx.theme().scrollbar_thumb;
    // Painting text needs the app, so what it draws is held by its own counts.
    let surface = entity.read(cx);
    let (frame, metrics, origin) = (surface.frame.clone(), surface.metrics.clone(), surface.origin());
    let rows: Vec<Rc<Row>> = surface.rows.iter().flatten().map(|(_, row)| row.clone()).collect();
    let (is_focused, hover, marked, thumb) = (surface.focus.is_focused(window) && surface.is_active, surface.hover.clone(), surface.marked.clone(), surface.thumb());
    let cursor = surface.cursor().filter(|cursor| !is_focused || !cursor.blinks || surface.cursor_on);
    let cells = |x: usize, y: usize, count: usize| Bounds::new(origin + point(metrics.width * x as f32, metrics.height * y as f32), size(metrics.width * count as f32, metrics.height));

    window.paint_quad(fill(bounds, hsla(frame.background)));
    // Neighbouring fills must meet on whole pixels.
    for (y, (row, line)) in rows.iter().zip(&frame.lines).enumerate() {
        for (from, to, color) in &row.fills {
            window.paint_quad(fill(cells(*from, y, to - from), *color));
        }
        if let Some((from, to)) = line.selected {
            window.paint_quad(fill(cells(from, y, (to + 1).saturating_sub(from)), selection));
        }
    }
    for (y, row) in rows.iter().enumerate() {
        for piece in &row.pieces {
            paint_text(&piece.text, cells(piece.column, y, 1).origin + point(piece.shift, px(0.)), &metrics, window, cx);
        }
        for (from, to, shape, color) in &row.shapes {
            shapes::paint(shape, cells(*from, y, to - from), metrics.width, *color, window);
        }
        for (from, to, rule, color) in &row.rules {
            paint_rule(*rule, cells(*from, y, to - from), *color, window);
        }
    }
    if let Some(hover) = &hover {
        for y in hover.from.y..=hover.to.y {
            let Some(line) = frame.lines.get(y) else { continue };
            let from = if y == hover.from.y { hover.from.x } else { 0 };
            let to = if y == hover.to.y { hover.to.x } else { line.cells.len().saturating_sub(1) };
            let color = line.cells.get(from).map_or(hsla(frame.foreground), |cell| hsla(cell.foreground));
            paint_rule(Rule::Under(Underline::Single), cells(from, y, to + 1 - from), color, window);
        }
    }
    if let Some(cursor) = cursor.filter(|_| marked.is_empty()) {
        let cell = frame.lines.get(cursor.at.y).and_then(|line| line.cells.get(cursor.at.x)).cloned().unwrap_or_default();
        let place = cells(cursor.at.x, cursor.at.y, if cell.width == Width::Wide { 2 } else { 1 });
        let color = hsla(cursor.color);
        match cursor.shape {
            _ if !is_focused => window.paint_quad(outline(place, color, BorderStyle::Solid)),
            CursorShape::Hollow => window.paint_quad(outline(place, color, BorderStyle::Solid)),
            CursorShape::Bar => window.paint_quad(fill(Bounds::new(place.origin, size(px(2.), place.size.height)), color)),
            CursorShape::Underline => window.paint_quad(fill(Bounds::new(place.bottom_left() - point(px(0.), px(2.)), size(place.size.width, px(2.))), color)),
            CursorShape::Block => {
                window.paint_quad(fill(place, color));
                let own = hsla(frame.background);
                if !cell.invisible && cell.character != '\0' {
                    if let Some(shape) = shapes::of(cell.character) {
                        shapes::paint(&shape, place, metrics.width, own, window);
                    } else {
                        let mut text = String::new();
                        cell.push_text(&mut text);
                        let (shaped, shift) = ink(&text, &cell, own, place.size.width, &metrics, window);
                        paint_text(&shaped, place.origin + point(shift, px(0.)), &metrics, window, cx);
                    }
                }
            }
        }
    }
    if let Some(cursor) = frame.cursor.filter(|_| !marked.is_empty()) {
        let place = cells(cursor.at.x, cursor.at.y, 1);
        let run = TextRun { len: marked.len(), font: font(&metrics.family, false, false), color: hsla(frame.foreground), background_color: None, underline: None, strikethrough: None };
        let text = window.text_system().shape_line(marked.into(), FONT_SIZE, &[run], None);
        let left = place.left().min(bounds.right() - PADDING - text.width()).max(bounds.left() + PADDING);
        let area = Bounds::new(point(left, place.top()), size(text.width(), metrics.height));
        window.paint_quad(fill(area, hsla(frame.background)));
        paint_text(&text, area.origin, &metrics, window, cx);
        paint_rule(Rule::Under(Underline::Single), area, hsla(frame.foreground), window);
    }
    if let Some(thumb) = thumb {
        let bar = Bounds::new(thumb.origin + point(px(3.), px(1.)), size(px(5.), thumb.size.height - px(2.)));
        window.paint_quad(fill(bar, thumb_color).corner_radii(px(2.5)));
    }
}
