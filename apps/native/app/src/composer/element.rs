//! Draws the message field and passes it the pointer.
use super::{doc::Pos, editor::*, layout::*};
use crate::theme::look;
use gpui_kit::{
    accesskit,
    assets::IconName,
    component::{
        ActiveTheme as _, Icon, Sizable as _,
        button::{Button, ButtonVariants as _},
        h_flex,
        menu::{ContextMenuExt as _, DropdownMenu as _},
        scroll::Scrollbar,
    },
    prelude::FluentBuilder as _,
    *,
};

/// Most a screen reader's text run may hold.
const RUN: usize = 255;

const LANGUAGES: [(&str, &str); 25] = [
    ("", "Plain text"), ("bash", "Bash"), ("c", "C"), ("cpp", "C++"), ("csharp", "C#"), ("css", "CSS"), ("diff", "Diff"), ("go", "Go"), ("html", "HTML"), ("java", "Java"),
    ("js", "JavaScript"), ("json", "JSON"), ("kotlin", "Kotlin"), ("markdown", "Markdown"), ("php", "PHP"), ("python", "Python"), ("ruby", "Ruby"), ("rust", "Rust"), ("sql", "SQL"),
    ("swift", "Swift"), ("toml", "TOML"), ("tsx", "TSX"), ("ts", "TypeScript"), ("jsx", "JSX"), ("yaml", "YAML"),
];

fn language_name(language: &str) -> SharedString {
    let name = language.split_whitespace().next().unwrap_or("").to_lowercase();
    let known = match name.as_str() {
        "typescript" => "ts",
        "javascript" => "js",
        "sh" | "shell" | "zsh" => "bash",
        "py" => "python",
        "rs" => "rust",
        "yml" => "yaml",
        "md" => "markdown",
        "text" | "txt" | "plaintext" => "",
        other => other,
    };
    LANGUAGES.iter().find(|(id, _)| *id == known).map_or(name.clone().into(), |(_, name)| (*name).into())
}

pub fn field(scroll: Scroll, cx: &mut Context<Editor>) -> impl IntoElement {
    div()
        .id("message-box")
        .relative()
        .w_full()
        .key_context("MessageBox")
        .on_action(cx.listener(Editor::press))
        .on_action(cx.listener(|this, Language(block, name): &Language, window, cx| {
            this.act(cx, |draft| draft.set_language(*block, name));
            this.focus(window, cx);
        }))
        .child(Field { editor: cx.entity() })
        .child(Scrollbar::vertical(&scroll))
        .context_menu(|menu, _, _| {
            menu.menu("Cut", Box::new(Press(Key::Cut))).menu("Copy", Box::new(Press(Key::Copy))).menu("Paste", Box::new(Press(Key::Paste))).separator().menu("Select all", Box::new(Press(Key::SelectAll)))
        })
}

struct Field {
    editor: Entity<Editor>,
}

struct Ready {
    hitbox: Hitbox,
    children: Vec<AnyElement>,
}

impl Field {
    /// The node a screen reader finds. The text itself is painted, not made of elements.
    fn node(&self, window: &Window, cx: &App) -> AnyElement {
        let editor = self.editor.read(cx);
        let reads = window.is_a11y_active();
        let (runs, set, select) = (self.editor.clone(), self.editor.clone(), self.editor.clone());
        let node = div()
            .id("message")
            .test_support()
            .size_full()
            .track_focus(&editor.focus)
            .role(Role::MultilineTextInput)
            .aria_label("Message")
            .aria_placeholder(PLACEHOLDER)
            .on_a11y_action(AccessibleAction::SetValue, move |data, _, cx| set.update(cx, |this, cx| this.set_accessible(data, cx)))
            .on_a11y_action(AccessibleAction::SetTextSelection, move |data, _, cx| select.update(cx, |this, cx| this.set_accessible(data, cx)));
        if !reads {
            return node.into_any_element();
        }
        let scale = window.scale_factor();
        let made = text_runs(runs.read(cx), scale);
        let places = editor.runs.clone();
        node.aria_value(editor.accessible_value()).a11y_synthetic_children(move |builder| made.push(&places, builder)).into_any_element()
    }

    /// Checkboxes and language names, which are controls of their own.
    fn controls(&self, origin: Point<Pixels>, visible: std::ops::Range<usize>, cx: &App) -> Vec<(AnyElement, Point<Pixels>)> {
        let editor = self.editor.read(cx);
        let (colors, dark) = (cx.theme().colors, cx.theme().is_dark());
        let mut out = vec![];
        for index in visible {
            let placed = &editor.layout.blocks[index];
            let top = origin.y + placed.top;
            match &placed.laid.frame {
                Frame::Task { checked } => {
                    let (checked, toggled, text) = (*checked, self.editor.clone(), editor.draft.blocks[index].inline.text.clone());
                    let accent: Hsla = if dark { rgb(0x99c8ff).into() } else { rgb(0x0075ff).into() };
                    let mark = if dark { rgb(0x111111) } else { rgb(0xffffff) };
                    let checkbox = div()
                        .id(("task", index))
                        .test_support()
                        .role(Role::CheckBox)
                        .aria_label(if text.is_empty() { "Task".into() } else { SharedString::from(text) })
                        .aria_toggled(checked.into())
                        .flex()
                        .items_center()
                        .justify_center()
                        .size(CHECKBOX)
                        .rounded(px(2.5))
                        .cursor_pointer()
                        .map(|this| if checked { this.bg(accent).child(Icon::new(IconName::Check).size(px(12.)).text_color(mark)) } else { this.border_1().border_color(rgb(if dark { 0x858585 } else { 0x767676 })).bg(rgb(if dark { 0x3b3b3b } else { 0xffffff })) })
                        .on_mouse_down(MouseButton::Left, |_, window, cx| {
                            window.prevent_default();
                            cx.stop_propagation();
                        })
                        .on_click(move |_, _, cx| toggled.update(cx, |this, cx| this.act(cx, |draft| draft.toggle_task(index))));
                    let left = placed.laid.left - CHECKBOX - px(8.);
                    out.push((checkbox.into_any_element(), point(origin.x + left, top + (placed.laid.line_height - CHECKBOX) / 2.)));
                }
                Frame::Card { language } => {
                    let focus = editor.focus.clone();
                    let name = language_name(language);
                    let header = Button::new(("language", index))
                        .ghost()
                        .xsmall()
                        .child(h_flex().gap_1().text_sm().font_weight(FontWeight::MEDIUM).text_color(colors.foreground.opacity(0.72)).child(name.clone()).child(Icon::new(IconName::ChevronDown).size(px(14.))))
                        .accessibility_label(format!("Code language: {name}"))
                        .dropdown_menu(move |menu, _, _| {
                            let menu = menu.action_context(focus.clone()).scrollable(true).max_h(px(280.));
                            LANGUAGES.iter().fold(menu, |menu, (id, name)| menu.menu(*name, Box::new(Language(index, (*id).into()))))
                        });
                    out.push((header.into_any_element(), point(origin.x + px(9.), top + px(9.))));
                }
                _ => {}
            }
        }
        out
    }
}

/// The blocks that are at least partly in view.
fn visible(editor: &Editor, bounds: Bounds<Pixels>, origin: Point<Pixels>) -> std::ops::Range<usize> {
    let blocks = &editor.layout.blocks;
    let start = blocks.partition_point(|placed| origin.y + placed.top + placed.laid.height < bounds.top());
    let end = blocks.partition_point(|placed| origin.y + placed.top < bounds.bottom());
    start..end.max(start)
}

impl Element for Field {
    type RequestLayoutState = ();
    type PrepaintState = Ready;

    fn id(&self) -> Option<ElementId> {
        Some("text".into())
    }

    fn source_location(&self) -> Option<&'static std::panic::Location<'static>> {
        None
    }

    fn request_layout(&mut self, _: Option<&GlobalElementId>, _: Option<&InspectorElementId>, window: &mut Window, _: &mut App) -> (LayoutId, ()) {
        let editor = self.editor.clone();
        let style = Style { size: size(relative(1.).into(), Length::Auto), ..Default::default() };
        let id = window.request_measured_layout(style, move |known, available, window, cx| {
            let width = match (known.width, available.width) {
                (Some(width), _) | (None, AvailableSpace::Definite(width)) if width > px(0.) => width,
                // Laying out for a width that is only being tried would drop the layout in use.
                _ => return size(px(0.), px(0.)),
            };
            size(width, editor.update(cx, |editor, cx| editor.measure(width, window, cx)))
        });
        (id, ())
    }

    fn prepaint(&mut self, _: Option<&GlobalElementId>, _: Option<&InspectorElementId>, bounds: Bounds<Pixels>, _: &mut (), window: &mut Window, cx: &mut App) -> Ready {
        self.editor.update(cx, |editor, cx| {
            editor.measure(bounds.size.width, window, cx);
            editor.place(bounds);
        });
        let editor = self.editor.read(cx);
        let origin = editor.origin();
        let shown = visible(editor, bounds, origin);
        let hitbox = window.insert_hitbox(bounds, HitboxBehavior::Normal);
        let full = bounds.size.map(AvailableSpace::Definite);
        let mut children = vec![(self.node(window, cx), bounds.origin, full)];
        children.extend(self.controls(origin, shown, cx).into_iter().map(|(control, at)| (control, at, AvailableSpace::min_size())));
        let children = window.with_content_mask(Some(ContentMask { bounds }), |window| {
            children.into_iter().map(|(mut child, at, space)| {
                child.prepaint_as_root(at, space, window, cx);
                child
            }).collect()
        });
        Ready { hitbox, children }
    }

    fn paint(&mut self, _: Option<&GlobalElementId>, _: Option<&InspectorElementId>, bounds: Bounds<Pixels>, _: &mut (), ready: &mut Ready, window: &mut Window, cx: &mut App) {
        let focus = self.editor.read(cx).focus.clone();
        window.handle_input(&focus, ElementInputHandler::new(bounds, self.editor.clone()), cx);
        window.set_cursor_style(CursorStyle::IBeam, &ready.hitbox);
        window.with_content_mask(Some(ContentMask { bounds }), |window| {
            paint(&self.editor.clone(), bounds, window, cx);
            for child in &mut ready.children {
                child.paint(window, cx);
            }
        });
        self.listen(ready.hitbox.clone(), window);
    }
}

impl Field {
    fn listen(&self, hitbox: Hitbox, window: &mut Window) {
        let (pressed, over) = (self.editor.clone(), hitbox.clone());
        window.on_mouse_event(move |event: &MouseDownEvent, phase, window, cx| {
            if phase == DispatchPhase::Bubble && event.button == MouseButton::Left && over.is_hovered(window) {
                pressed.update(cx, |this, cx| this.mouse_down(event, window, cx));
            }
        });
        let scrolled = self.editor.clone();
        window.on_mouse_event(move |event: &ScrollEvent, phase, window, cx| {
            if phase == DispatchPhase::Bubble && hitbox.should_handle_scroll(window) {
                scrolled.update(cx, |this, cx| this.wheel(event, cx));
            }
        });
        let (moved, released) = (self.editor.clone(), self.editor.clone());
        window.on_mouse_event(move |event: &MouseMoveEvent, phase, _, cx| {
            if phase == DispatchPhase::Capture && moved.read(cx).dragging() {
                moved.update(cx, |this, cx| this.mouse_move(event.position, cx));
            }
        });
        window.on_mouse_event(move |event: &MouseUpEvent, phase, _, cx| {
            if phase == DispatchPhase::Capture && event.button == MouseButton::Left && released.read(cx).dragging() {
                released.update(cx, |this, cx| this.mouse_up(cx));
            }
        });
    }
}

fn paint(editor: &Entity<Editor>, bounds: Bounds<Pixels>, window: &mut Window, cx: &mut App) {
    let (colors, look, sans) = (cx.theme().colors, look(cx), cx.theme().font_family.clone());
    let dark = cx.theme().is_dark();
    let editor = editor.clone();
    // Painting text needs the app, so what it draws is held by its own counts.
    let (origin, blocks, areas, marked, caret, empty, rule, chip) = {
        let this = editor.read(cx);
        let origin = this.origin();
        let blocks: Vec<_> = this.layout.blocks[visible(this, bounds, origin)].iter().map(|placed| (origin.y + placed.top, placed.laid.clone())).collect();
        let selection = this.draft.selection;
        let areas = if selection.is_empty() { vec![] } else { this.layout.areas(selection.start(), selection.end(), true) };
        let marked = this.draft.composing.map_or(vec![], |(from, len)| this.layout.areas(from, Pos { at: from.at + len, ..from }, false));
        let rule = selection.is_empty() && this.draft.blocks[selection.head.block].is_rule();
        let caret = (!rule && this.caret_shown(window)).then(|| this.caret() + origin);
        let rule = rule.then(|| origin.y + this.layout.blocks[selection.head.block].top);
        (origin, blocks, areas, marked, caret, this.draft.is_empty() && this.draft.composing.is_none(), rule, this.layout.chip_color())
    };
    let ink = |text: &str, size: Pixels, window: &Window| shape(text, Font { family: sans.clone(), ..Default::default() }, size, colors.foreground, false, window);

    for (top, laid) in &blocks {
        let left = origin.x + laid.left;
        let first = laid.rows.first().map_or(px(0.), |row| row.top);
        match &laid.frame {
            Frame::Card { .. } => {
                let card = Bounds::new(point(origin.x, *top), size(bounds.size.width - PADDING * 2., laid.height));
                window.paint_quad(quad(card, px(8.), look.code, px(1.), if dark { colors.border } else { look.code_border }, BorderStyle::Solid));
            }
            Frame::Quote => {
                // The bars of lines that follow each other must meet.
                let (from, to) = (window.pixel_snap(*top), window.pixel_snap(*top + laid.height));
                window.paint_quad(fill(Bounds::new(point(origin.x, from), size(px(2.), to - from)), look.quote));
            }
            Frame::Rule => window.paint_quad(fill(Bounds::new(point(origin.x, *top), size(bounds.size.width - PADDING * 2., px(1.))), if dark { colors.muted_foreground } else { colors.border })),
            Frame::Number(number) => {
                let text = ink(&format!("{number} "), laid.size, window);
                let _ = text.paint(point(left - text.width(), *top), laid.line_height, TextAlign::Left, None, window, cx);
            }
            Frame::Bullet { level } => {
                let dot = Bounds::centered_at(point(left - px(14.5), *top + first + laid.line_height / 2. + px(0.5)), size(px(5.), px(5.)));
                window.paint_quad(match level {
                    0 => fill(dot, colors.foreground).corner_radii(px(2.5)),
                    1 => quad(dot, px(2.5), transparent_black(), px(1.), colors.foreground, BorderStyle::Solid),
                    _ => fill(dot, colors.foreground),
                });
            }
            Frame::Task { .. } | Frame::None => {}
        }
        for row in rows(laid, *top, bounds) {
            for piece in row.pieces().iter().filter(|piece| piece.code) {
                let height = laid.size * 1.25;
                let at = point(left + piece.x, *top + row.top + (laid.line_height - height) / 2.);
                window.paint_quad(fill(Bounds::new(at, size(piece.width, height)), colors.muted_foreground.opacity(0.12)).corner_radii(laid.size * 0.28));
            }
        }
    }
    for area in areas.iter().map(|area| *area + origin).filter(|area| area.intersects(&bounds)) {
        window.paint_quad(fill(area, look.selection));
    }
    if let Some(top) = rule {
        window.paint_quad(fill(Bounds::new(point(origin.x, top - px(3.)), size(bounds.size.width - PADDING * 2., px(7.))), look.selection).corner_radii(px(2.)));
    }
    for (top, laid) in &blocks {
        // Every font in a row stands on the line of the row's own font.
        let base = |shape: &ShapedLine| (laid.line_height + shape.ascent - shape.descent) / 2.;
        let own = base(&ink(" ", laid.size, window));
        for row in rows(laid, *top, bounds) {
            for piece in row.pieces() {
                let at = point(origin.x + laid.left + piece.x, *top + row.top);
                if let Some(held) = &piece.chip {
                    let icon = Bounds::new(at + point(px(0.), (laid.line_height - laid.size) / 2.), size(laid.size, laid.size));
                    let _ = window.paint_svg(icon, if held.is_quote() { "icons/quote.svg".into() } else if held.source.starts_with('$') { IconName::CodeXml.path() } else { IconName::File.path() }, None, TransformationMatrix::unit(), chip, cx);
                    if held.is_quote() {
                        let pencil = Bounds::new(icon.origin + point(piece.width - laid.size * 0.85, laid.size * 0.1), size(laid.size * 0.8, laid.size * 0.8));
                        let _ = window.paint_svg(pencil, "icons/pencil.svg".into(), None, TransformationMatrix::unit(), chip, cx);
                    }
                }
                let _ = piece.shape.paint(at + point(piece.pad, own - base(&piece.shape)), laid.line_height, TextAlign::Left, None, window, cx);
            }
        }
    }
    for area in marked {
        let at = area.bottom_left() + origin - point(px(0.), px(3.));
        window.paint_underline(at, area.size.width, &UnderlineStyle { thickness: px(1.), color: Some(colors.foreground), wavy: false });
    }
    if empty {
        let scale = crate::preferences::prompt_scale(cx);
        let text = shape(PLACEHOLDER, Font { family: sans.clone(), ..Default::default() }, px(14.) * scale, colors.muted_foreground, false, window);
        let _ = text.paint(origin, px(22.75) * scale, TextAlign::Left, None, window, cx);
    }
    if let Some(caret) = caret {
        // As tall as the letters, not the row.
        let height = (caret.size.height * 0.78).round();
        let at = point(caret.left(), caret.top() + (caret.size.height - height) / 2.);
        window.paint_quad(fill(Bounds::new(at, size(px(1.5), height)), cx.theme().caret));
    }
}

fn rows<'a>(laid: &'a Laid, top: Pixels, bounds: Bounds<Pixels>) -> &'a [Row] {
    let start = laid.rows.partition_point(|row| top + row.top + laid.line_height < bounds.top());
    let end = laid.rows.partition_point(|row| top + row.top < bounds.bottom());
    &laid.rows[start..end.max(start)]
}

struct TextRunData {
    block: usize,
    text: String,
    lengths: Vec<u8>,
    words: Vec<u8>,
    places: Vec<usize>,
    xs: Vec<f32>,
    widths: Vec<f32>,
    bounds: accesskit::Rect,
    /// Whether the row goes on in the next run.
    continues: bool,
}

struct TextRuns {
    runs: Vec<TextRunData>,
    anchor: (usize, usize),
    head: (usize, usize),
}

/// The rows as AccessKit text runs, which screen readers need to read the text, its caret and its selection.
fn text_runs(editor: &Editor, scale: f32) -> TextRuns {
    let selection = editor.draft.selection;
    let origin = editor.origin();
    let mut out = TextRuns { runs: vec![], anchor: (0, 0), head: (0, 0) };
    let mut at = Some((0, 0));
    while let Some(row) = at {
        let (marker, mut characters) = editor.characters(row);
        characters.retain(|(_, part)| part.len() <= RUN);
        let (placed, line) = (&editor.layout.blocks[row.0], editor.layout.row(row));
        let (left, top) = (origin.x + placed.laid.left, origin.y + placed.top + line.top);
        let end = line.range().end;
        let count = characters.len().div_ceil(RUN).max(1);
        for number in 0..count {
            let part = &characters[(number * RUN).min(characters.len())..((number + 1) * RUN).min(characters.len())];
            let first = number * RUN;
            let index = out.runs.len();
            for (place, found) in [(selection.anchor, &mut out.anchor), (selection.head, &mut out.head)] {
                if place.block == row.0 && line.range().start <= place.at && place.at <= end {
                    let character = characters.iter().enumerate().skip(marker).find(|(_, (at, _))| *at >= place.at).map_or(characters.len(), |(index, _)| index);
                    if character >= first && (character < first + RUN || number + 1 == count) {
                        *found = (index, character - first);
                    }
                }
            }
            let xs: Vec<Pixels> = part.iter().map(|(at, _)| line.x(*at)).collect();
            let base = xs.first().copied().unwrap_or(line.width());
            let right = part.iter().zip(xs.iter().skip(1).copied().chain([line.width()])).map(|(_, x)| x);
            out.runs.push(TextRunData {
                block: row.0,
                text: part.iter().map(|(_, text)| *text).collect(),
                lengths: part.iter().map(|(_, text)| text.len() as u8).collect(),
                words: part.iter().enumerate().filter(|(index, (_, text))| !text.trim().is_empty() && (if *index > 0 { part[index - 1].1.trim().is_empty() } else { out.runs.len() > 0 })).map(|(index, _)| index as u8).collect(),
                places: part.iter().map(|(at, _)| *at).chain([end]).collect(),
                widths: xs.iter().zip(right).map(|(x, next)| f32::from((next - *x).max(px(0.))) * scale).collect(),
                xs: xs.iter().map(|x| f32::from(*x - base) * scale).collect(),
                bounds: accesskit::Rect {
                    x0: (f32::from(left + base) * scale).into(),
                    y0: (f32::from(top) * scale).into(),
                    x1: (f32::from(left + line.width().max(base)) * scale).into(),
                    y1: (f32::from(top + placed.laid.line_height) * scale).into(),
                },
                continues: number + 1 < count,
            });
        }
        at = editor.layout.beside(row, true);
    }
    out
}

impl TextRuns {
    fn push(self, places: &Runs, builder: &mut A11ySubtreeBuilder) {
        let ids: Vec<_> = (0..self.runs.len()).map(|index| builder.synthetic_node_id(("text-run", index))).collect();
        let position = |(run, character): (usize, usize)| accesskit::TextPosition { node: ids[run], character_index: character };
        let selection = accesskit::TextSelection { anchor: position(self.anchor), focus: position(self.head) };
        let mut places = places.borrow_mut();
        places.clear();
        let mut continued = false;
        for (index, run) in self.runs.into_iter().enumerate() {
            let mut node = accesskit::Node::new(accesskit::Role::TextRun);
            node.set_text_direction(accesskit::TextDirection::LeftToRight);
            if run.continues {
                node.set_next_on_line(ids[index + 1]);
            }
            if continued {
                node.set_previous_on_line(ids[index - 1]);
            }
            continued = run.continues;
            node.set_value(run.text);
            node.set_character_lengths(run.lengths);
            node.set_word_starts(run.words);
            node.set_character_positions(run.xs);
            node.set_character_widths(run.widths);
            node.set_bounds(run.bounds);
            places.insert(ids[index], (run.block, run.places));
            builder.push_child(ids[index], node);
        }
        builder.parent_node().set_text_selection(selection);
    }
}
