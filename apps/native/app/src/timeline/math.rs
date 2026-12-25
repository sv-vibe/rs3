//! Formulas, laid out by RaTeX as KaTeX does it and painted with KaTeX's fonts.
//!
//! A formula in a line of text takes the place of enough no-break spaces to hold it.
use gpui_kit::*;
use ratex_types::{DisplayItem, DisplayList, PathCommand};
use skrifa::{FontRef, MetadataProvider as _, instance::{LocationRef, Size as FontSize}, outline::{DrawSettings, OutlinePen}};
use std::{borrow::Cow, rc::Rc};

/// A no-break space in Inter, in ems.
const SPACE: f64 = 0.28;
/// In ems. A formula asks for any width, and its spaces would take all memory.
const LARGEST: f64 = 1000.;
/// How much larger than the text around it a formula is, as in KaTeX.
const SCALE: f32 = 1.21;

pub struct Formula {
    /// As it was written, with its delimiters.
    pub source: SharedString,
    drawing: Option<DisplayList>,
}

impl std::fmt::Debug for Formula {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.source)
    }
}

pub fn init(cx: &mut App) {
    let fonts = ["AMS-Regular", "Caligraphic-Bold", "Caligraphic-Regular", "Fraktur-Bold", "Fraktur-Regular", "Main-Bold", "Main-BoldItalic", "Main-Italic", "Main-Regular", "Math-BoldItalic", "Math-Italic", "SansSerif-Bold", "SansSerif-Italic", "SansSerif-Regular", "Script-Regular", "Size1-Regular", "Size2-Regular", "Size3-Regular", "Size4-Regular", "Typewriter-Regular"];
    let fonts: Vec<Cow<'static, [u8]>> = fonts.iter().filter_map(|name| ratex_katex_fonts::ttf_bytes(&format!("KaTeX_{name}.ttf"))).collect();
    if let Err(error) = cx.text_system().add_fonts(fonts) {
        eprintln!("the fonts for formulas failed to load: {error}");
    }
}

impl Formula {
    pub fn new(tex: &str, source: &str, display: bool) -> Rc<Self> {
        let drawing = ratex_parser::parse(tex).ok().and_then(|tree| {
            let style = if display { ratex_types::MathStyle::Display } else { ratex_types::MathStyle::Text };
            let layout = ratex_layout::layout(&tree, &ratex_layout::LayoutOptions { style, ..Default::default() });
            ratex_layout::validate_layout(&layout).ok()?;
            let mut drawing = ratex_layout::to_display_list(&layout);
            if !(drawing.width <= LARGEST && drawing.total_height() <= LARGEST) {
                return None;
            }
            drawing.items.iter_mut().for_each(outline_operator);
            Some(drawing)
        });
        Rc::new(Self { source: source.to_owned().into(), drawing })
    }

    pub fn is_drawn(&self) -> bool {
        self.drawing.is_some()
    }

    /// The spaces that hold its place in a line.
    pub fn placeholder(&self) -> Option<String> {
        let drawing = self.drawing.as_ref()?;
        let count = (drawing.width * SCALE as f64 / SPACE).ceil().max(1.) as usize;
        Some("\u{a0}".repeat(count))
    }

    /// Its size at a font size, and how far its baseline is below its top.
    pub fn size(&self, font: Pixels) -> (Size<Pixels>, Pixels) {
        let Some(drawing) = &self.drawing else { return Default::default() };
        let em = font * SCALE;
        (size(em * drawing.width as f32, em * drawing.total_height() as f32), em * drawing.height as f32)
    }

    /// Paints it with its top left corner at `origin`.
    pub fn paint(&self, origin: Point<Pixels>, font: Pixels, color: Hsla, window: &mut Window, _: &App) {
        let Some(drawing) = &self.drawing else { return };
        let em = font * SCALE;
        let at = |x: f64, y: f64| origin + point(em * x as f32, em * y as f32);
        // Black stands for the colour of the text around it.
        let ink = |ink: &ratex_types::Color| if ink.r + ink.g + ink.b == 0. { color } else { Rgba { r: ink.r, g: ink.g, b: ink.b, a: ink.a }.into() };
        for item in &drawing.items {
            match item {
                DisplayItem::GlyphPath { x, y, scale, font, char_code, color: tint } => {
                    let Some(letter) = char::from_u32(*char_code) else { continue };
                    let (family, cut) = font.split_once('-').unwrap_or((font, ""));
                    let face = Font {
                        family: format!("KaTeX_{family}").into(),
                        weight: if cut.contains("Bold") { FontWeight::BOLD } else { FontWeight::NORMAL },
                        style: if cut.contains("Italic") { FontStyle::Italic } else { FontStyle::Normal },
                        ..gpui_kit::font("KaTeX_Main")
                    };
                    let mut buffer = [0; 4];
                    let letter: &str = letter.encode_utf8(&mut buffer);
                    let run = TextRun { len: letter.len(), font: face, color, background_color: None, underline: None, strikethrough: None };
                    let line = window.text_system().layout_line(letter, em, &[run], None);
                    let Some((run, glyph)) = line.runs.first().and_then(|run| Some((run, run.glyphs.first()?))) else { continue };
                    let _ = window.paint_glyph(at(*x, *y), run.font_id, glyph.id, em * *scale as f32, ink(tint));
                }
                DisplayItem::Line { x, y, width, thickness, color, .. } => {
                    let height = (em * *thickness as f32).max(px(1.));
                    window.paint_quad(fill(Bounds::new(at(*x, *y) - point(px(0.), height / 2.), size(em * *width as f32, height)), ink(color)));
                }
                DisplayItem::Rect { x, y, width, height, color } => window.paint_quad(fill(Bounds::new(at(*x, *y), size(em * *width as f32, em * *height as f32)), ink(color))),
                DisplayItem::Path { x, y, commands, fill, color } => {
                    let mut path = if *fill { PathBuilder::fill() } else { PathBuilder::stroke(em * 0.04) };
                    for command in commands {
                        let at = |dx: f64, dy: f64| at(x + dx, y + dy);
                        match *command {
                            PathCommand::MoveTo { x, y } => path.move_to(at(x, y)),
                            PathCommand::LineTo { x, y } => path.line_to(at(x, y)),
                            PathCommand::CubicTo { x1, y1, x2, y2, x, y } => path.cubic_bezier_to(at(x, y), at(x1, y1), at(x2, y2)),
                            PathCommand::QuadTo { x1, y1, x, y } => path.curve_to(at(x, y), at(x1, y1)),
                            PathCommand::Close => path.close(),
                        }
                    }
                    if let Ok(path) = path.build() {
                        window.paint_path(path, ink(color));
                    }
                }
            }
        }
    }
}

// GPUI on Linux rejects primary fonts without an 'm'. KaTeX's size fonts only have
// operators and delimiters, so use their actual outlines in the display list.
fn outline_operator(item: &mut DisplayItem) {
    let DisplayItem::GlyphPath { x, y, scale, font, char_code, color } = item else { return };
    if !font.starts_with("Size") {
        return;
    }
    let Some(bytes) = ratex_katex_fonts::ttf_bytes(&format!("KaTeX_{font}.ttf")) else { return };
    let Ok(face) = FontRef::new(&bytes) else { return };
    let Some(glyph) = face.charmap().map(*char_code).and_then(|glyph| face.outline_glyphs().get(glyph)) else { return };
    let mut path = Outline { unit: *scale / f64::from(face.metrics(FontSize::unscaled(), LocationRef::default()).units_per_em), commands: vec![] };
    if glyph.draw(DrawSettings::unhinted(FontSize::unscaled(), LocationRef::default()), &mut path).is_ok() && !path.commands.is_empty() {
        *item = DisplayItem::Path { x: *x, y: *y, color: *color, commands: path.commands, fill: true };
    }
}

struct Outline {
    unit: f64,
    commands: Vec<PathCommand>,
}

impl OutlinePen for Outline {
    fn move_to(&mut self, x: f32, y: f32) {
        self.commands.push(PathCommand::MoveTo { x: x as f64 * self.unit, y: -y as f64 * self.unit });
    }

    fn line_to(&mut self, x: f32, y: f32) {
        self.commands.push(PathCommand::LineTo { x: x as f64 * self.unit, y: -y as f64 * self.unit });
    }

    fn quad_to(&mut self, x1: f32, y1: f32, x: f32, y: f32) {
        let u = self.unit;
        self.commands.push(PathCommand::QuadTo { x1: x1 as f64 * u, y1: -y1 as f64 * u, x: x as f64 * u, y: -y as f64 * u });
    }

    fn curve_to(&mut self, x1: f32, y1: f32, x2: f32, y2: f32, x: f32, y: f32) {
        let u = self.unit;
        self.commands.push(PathCommand::CubicTo { x1: x1 as f64 * u, y1: -y1 as f64 * u, x2: x2 as f64 * u, y2: -y2 as f64 * u, x: x as f64 * u, y: -y as f64 * u });
    }

    fn close(&mut self) {
        self.commands.push(PathCommand::Close);
    }
}
