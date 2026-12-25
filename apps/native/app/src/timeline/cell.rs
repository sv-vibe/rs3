//! One piece of text in a row, with what is painted behind and over it. A single element, because
//! the list builds every visible row anew for each frame of a scroll.
use super::math::Formula;
use crate::{markdown::Code, theme::Look};
use gpui_kit::*;
use std::{cell::RefCell, collections::BTreeMap, ops::Range, rc::Rc};

/// Where a row was painted in the last frame.
#[derive(Default)]
pub struct Painted {
    pub bounds: Bounds<Pixels>,
    pub text_bottom: Option<Pixels>,
    /// Each text's offset in the row's text, and its layout.
    pub cells: Vec<(usize, TextLayout)>,
}

pub type Drawn = Rc<RefCell<BTreeMap<usize, Painted>>>;

/// Notes where a row is painted.
pub struct Placed {
    pub row: usize,
    pub drawn: Drawn,
    pub child: AnyElement,
}

impl Element for Placed {
    type RequestLayoutState = ();
    type PrepaintState = ();

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static std::panic::Location<'static>> {
        None
    }

    fn request_layout(&mut self, _: Option<&GlobalElementId>, _: Option<&InspectorElementId>, window: &mut Window, cx: &mut App) -> (LayoutId, ()) {
        (self.child.request_layout(window, cx), ())
    }

    fn prepaint(&mut self, _: Option<&GlobalElementId>, _: Option<&InspectorElementId>, bounds: Bounds<Pixels>, _: &mut (), window: &mut Window, cx: &mut App) {
        // Only painted rows have a position; the list also builds rows just to measure them.
        self.drawn.borrow_mut().entry(self.row).or_default().bounds = bounds;
        self.child.prepaint(window, cx);
    }

    fn paint(&mut self, _: Option<&GlobalElementId>, _: Option<&InspectorElementId>, _: Bounds<Pixels>, _: &mut (), _: &mut (), window: &mut Window, cx: &mut App) {
        self.child.paint(window, cx);
    }
}

pub struct Cell {
    pub text: StyledText,
    pub row: usize,
    pub start: usize,
    pub drawn: Drawn,
    pub look: Look,
    pub ring: Hsla,
    pub chips: Vec<Range<usize>>,
    pub icons: Vec<(usize, assets::IconName)>,
    /// Places that match what is searched for, and whether it is the current one.
    pub marks: Vec<(Range<usize>, bool)>,
    pub selected: Option<Range<usize>>,
    pub focused: Option<Range<usize>>,
    pub formulas: Vec<(Range<usize>, Rc<Formula>)>,
    /// Set for code, which remembers how wide its lines are.
    pub code: Option<Rc<Code>>,
}

impl Element for Cell {
    type RequestLayoutState = ();
    type PrepaintState = ();

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static std::panic::Location<'static>> {
        None
    }

    fn request_layout(&mut self, id: Option<&GlobalElementId>, inspector: Option<&InspectorElementId>, window: &mut Window, cx: &mut App) -> (LayoutId, ()) {
        self.text.request_layout(id, inspector, window, cx)
    }

    fn prepaint(&mut self, id: Option<&GlobalElementId>, inspector: Option<&InspectorElementId>, bounds: Bounds<Pixels>, state: &mut (), window: &mut Window, cx: &mut App) {
        self.text.prepaint(id, inspector, bounds, state, window, cx);
        self.drawn.borrow_mut().entry(self.row).or_default().cells.push((self.start, self.text.layout().clone()));
        if let Some(code) = self.code.as_ref().filter(|code| !code.wrapped(cx)) {
            let widest = self.text.layout().line_layouts().iter().fold(0f32, |widest, line| widest.max(line.unwrapped_layout.width.into()));
            code.width.set((code.width.get().0.max(widest), bounds.size.width.into()));
        }
    }

    fn paint(&mut self, id: Option<&GlobalElementId>, inspector: Option<&InspectorElementId>, bounds: Bounds<Pixels>, state: &mut (), prepaint: &mut (), window: &mut Window, cx: &mut App) {
        let layout = self.text.layout().clone();
        for rect in self.chips.iter().flat_map(|chip| rects(&layout, chip)) {
            let bounds = Bounds::from_corners(rect.origin + point(px(-2.), px(2.)), rect.bottom_right() + point(px(2.), px(-2.)));
            window.paint_quad(fill(bounds, self.look.chip).corner_radii(px(4.)));
        }
        for (mark, is_current) in &self.marks {
            let color = hsla(if *is_current { 28. } else { 48. } / 360., 0.95, 0.55, if *is_current { 0.75 } else { 0.35 });
            rects(&layout, mark).into_iter().for_each(|rect| window.paint_quad(fill(rect, color).corner_radii(px(2.))));
        }
        for rect in self.selected.iter().flat_map(|selected| rects(&layout, selected)) {
            window.paint_quad(fill(rect, self.look.selection));
        }
        self.text.paint(id, inspector, bounds, state, prepaint, window, cx);
        for rect in self.focused.iter().flat_map(|span| rects(&layout, span)) {
            window.paint_quad(outline(rect.dilate(px(2.)), self.ring, BorderStyle::Solid).corner_radii(px(3.)));
        }
        let style = window.text_style();
        let size = style.font_size.to_pixels(window.rem_size());
        for (start, icon) in &self.icons {
            if let Some(at) = layout.position_for_index(*start) {
                let edge = size * 0.88;
                let bounds = Bounds::new(at + point(px(0.), (layout.line_height() - edge) / 2.), gpui_kit::size(edge, edge));
                let _ = window.paint_svg(bounds, icon.path(), None, TransformationMatrix::unit(), style.color, cx);
            }
        }
        for (place, formula) in &self.formulas {
            let (Some(at), Some(line)) = (layout.position_for_index(place.start), layout.line_layout_for_index(place.start)) else { continue };
            let room = rects(&layout, place).first().map_or(px(0.), |rect| rect.size.width);
            let text = &line.unwrapped_layout;
            let baseline = at.y + (layout.line_height() - text.ascent - text.descent) / 2. + text.ascent;
            let (extent, above) = formula.size(size);
            formula.paint(point(at.x + (room - extent.width) / 2., baseline - above), size, style.color, window, cx);
        }
    }
}

/// The parts of the drawn lines that a range of text covers.
pub fn rects(layout: &TextLayout, range: &Range<usize>) -> Vec<Bounds<Pixels>> {
    let height = layout.line_height();
    let mut origin = layout.bounds().origin;
    let mut start = 0;
    let mut found = Vec::new();
    for line in layout.line_layouts() {
        let glyphs = &line.unwrapped_layout;
        let mut from = 0;
        let cuts = line.wrap_boundaries.iter().map(|cut| glyphs.runs[cut.run_ix].glyphs[cut.glyph_ix].index).chain([line.len()]);
        for to in cuts {
            let (a, b) = (range.start.max(start + from), range.end.min(start + to));
            let past_end = to == line.len() && range.start <= start + to && range.end > start + to;
            if a < b || past_end {
                let x = |at: usize| origin.x + glyphs.x_for_index(at - start) - glyphs.x_for_index(from);
                let right = if a < b { x(b) } else { x(start + to) };
                // A selected line break shows as a sliver, so empty lines are visible too.
                let right = if past_end { right + px(4.) } else { right };
                found.push(Bounds::from_corners(point(x(a.min(start + to)), origin.y), point(right, origin.y + height)));
            }
            from = to;
            origin.y += height;
        }
        start += line.len() + 1;
    }
    found
}
