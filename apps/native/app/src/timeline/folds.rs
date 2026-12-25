//! A clipped body keeps its text rows for selection and find. Only their layout is folded.
use super::{Timeline, draw::{LINE, gutter, pressable, shift}};
use crate::{markdown::Kind, selection::Place, theme::{self, look}};
use gpui_kit::{component::ActiveTheme as _, *};
use std::ops::Range;

#[derive(Default)]
pub(super) struct BodyFold {
    pub rows: Range<usize>,
    pub measured: Option<Measurement>,
    expanded: bool,
}

pub(super) struct Measurement {
    width: Pixels,
    rem: Pixels,
    cut: Option<Cut>,
    image_revision: Option<u64>,
}

#[derive(Clone, Copy)]
struct Cut {
    row: usize,
    height: Pixels,
}

#[derive(Clone, Copy, PartialEq)]
pub(super) enum FoldRow {
    Full,
    Hidden,
    Cut(Pixels),
    ExpandedEnd,
}

impl FoldRow {
    pub fn ends_body(self) -> bool {
        matches!(self, Self::Cut(_) | Self::ExpandedEnd)
    }
}

impl Timeline {
    pub(super) fn body_fold_row(&mut self, index: usize, owner: usize, window: &mut Window, cx: &mut Context<Self>) -> FoldRow {
        if self.sections[owner].body_fold.rows.is_empty() {
            return FoldRow::Full;
        }
        let start = self.owners.partition_point(|other| *other < owner);
        let at = index - start;
        if !self.sections[owner].body_fold.rows.contains(&at) {
            return FoldRow::Full;
        }
        let rem = window.rem_size();
        let lane = (self.fold_width.get() - px(gutter(self.is_narrow, window) * 2.) - self.side).clamp(px(0.), px(theme::CONTENT_WIDTH));
        let width = (self.bubble_width(owner, window, cx).min(lane * 0.8) - rem * 1.5).max(px(0.));
        if self.sections[owner].body_fold.measured.as_ref().is_none_or(|m| m.width != width || m.rem != rem || m.image_revision.is_some_and(|revision| revision != self.images.revision)) {
            let mut height = px(0.);
            let mut cut = None;
            let rows = self.sections[owner].body_fold.rows.clone();
            let gap = |at, gap| if at == 0 { px(0.) } else { px(gap) };
            // Explicit lines already establish a lower bound before wrapping at this width.
            let mut minimum = px(0.);
            for local in rows.clone() {
                let row = &self.rows[start + local];
                let line = match row.kind {
                    Kind::Text => rem * LINE,
                    Kind::Code { .. } => cx.theme().mono_font_size * 1.375,
                    _ => px(0.),
                };
                minimum += gap(local, row.gap).floor() + line.floor() * row.text.lines().count() as f32;
                if minimum >= rem * 22. {
                    break;
                }
            }
            let prose = cx.theme().foreground;
            let mut has_image = false;
            for local in rows {
                let row = self.rows[start + local].clone();
                has_image |= matches!(row.kind, Kind::Image(_));
                let indent = rem * (row.containers.iter().map(shift).sum::<f32>() / 16.);
                let mut body = self.render_body(start + local, owner, &row, false, prose, window, cx);
                let layout = body.layout_as_root(size(AvailableSpace::Definite((width - indent).max(px(0.))), AvailableSpace::MinContent), window, cx);
                let next = height + layout.height + gap(local, row.gap);
                if cut.is_none() && next >= rem * 11. {
                    cut = Some(Cut { row: local, height: rem * 11. - height });
                }
                height = next;
                if height >= rem * 22. || cut.is_some() && minimum >= rem * 22. {
                    break;
                }
            }
            let image_revision = has_image.then_some(self.images.revision);
            let cut = cut.filter(|_| height.max(minimum) >= rem * 22.);
            self.sections[owner].body_fold.measured = Some(Measurement { width, rem, cut, image_revision });
        }
        let body = &self.sections[owner].body_fold;
        let Some(cut) = body.measured.as_ref().and_then(|m| m.cut) else { return FoldRow::Full };
        match () {
            _ if body.expanded && at + 1 == body.rows.end => FoldRow::ExpandedEnd,
            _ if body.expanded || at < cut.row => FoldRow::Full,
            _ if at == cut.row => FoldRow::Cut(cut.height),
            _ => FoldRow::Hidden,
        }
    }

    pub(super) fn clip_body(&self, index: usize, fold: FoldRow, content: Div, cx: &App) -> AnyElement {
        let FoldRow::Cut(height) = fold else { return content.into_any_element() };
        let drawn = self.drawn.clone();
        let fill = look(cx).message;
        div().relative().h(height).w_full().overflow_hidden().flex().flex_col()
            .child(content.flex_none())
            .child(canvas(move |bounds, _, _| {
                drawn.borrow_mut().entry(index).or_default().text_bottom = Some(bounds.bottom());
            }, move |bounds, _, window, _| {
                let fade = bounds.size.height.min(window.rem_size() * 1.75);
                let bounds = Bounds::from_corners(point(bounds.left(), bounds.bottom() - fade), bounds.bottom_right());
                window.paint_quad(gpui_kit::fill(bounds, linear_gradient(180., linear_color_stop(fill.opacity(0.), 0.), linear_color_stop(fill, 1.))));
            }).absolute().size_full())
            .into_any_element()
    }

    pub(super) fn body_fold_button(&self, owner: usize, id: &SharedString, fold: FoldRow, cx: &Context<Self>) -> Option<Div> {
        if !fold.ends_body() {
            return None;
        }
        let expanded = fold == FoldRow::ExpandedEnd;
        let label = if expanded { "Show less" } else { "Show full message" };
        let button = pressable(SharedString::from(format!("body-fold-{id}")), label, cx).aria_expanded(expanded)
            .px_2().py_1().text_xs().text_color(cx.theme().muted_foreground).child(label)
            .on_click(cx.listener(move |this, _, _, cx| this.set_body_expanded(owner, !expanded, cx)));
        Some(div().flex().justify_end().pt_1().child(button))
    }

    fn set_body_expanded(&mut self, owner: usize, expanded: bool, cx: &mut Context<Self>) {
        let start = self.start(owner);
        let body = &mut self.sections[owner].body_fold;
        body.expanded = expanded;
        let cut = body.measured.as_ref().and_then(|m| m.cut);
        let range = start + body.rows.start..start + body.rows.end;
        // Anchor before pausing a tail-aligned list. On close the old top may disappear.
        if let Some((row, bounds)) = self.first_visible() {
            let offset = (self.list.viewport_bounds().top() - bounds.top()).max(px(0.));
            if let Some(cut) = cut.filter(|cut| !expanded && range.contains(&row)
                && (row > start + cut.row || row == start + cut.row && offset >= cut.height))
            {
                self.list.scroll_to(ListOffset { item_ix: start + cut.row, offset_in_item: px(0.) });
            } else if expanded && self.list.is_following_tail() {
                self.list.scroll_to(ListOffset { item_ix: row, offset_in_item: offset });
            }
        }
        self.list.remeasure_items(range);
        cx.notify();
    }

    pub(super) fn remeasure_body_at(&mut self, index: usize) {
        let Some(&owner) = self.owners.get(index) else { return };
        let start = self.start(owner);
        let body = &mut self.sections[owner].body_fold;
        if body.rows.contains(&(index - start)) {
            body.measured = None;
            self.list.remeasure_items(start + body.rows.start..start + body.rows.end);
        }
    }

    pub(super) fn reveal_body_at(&mut self, place: Place, cx: &mut Context<Self>) -> bool {
        let Some(&owner) = self.owners.get(place.0) else { return false };
        let body = &self.sections[owner].body_fold;
        if body.expanded || body.rows.is_empty() {
            return false;
        }
        let at = place.0 - self.start(owner);
        if body.rows.contains(&at) && body.measured.as_ref().is_none_or(|m| m.cut.is_some_and(|cut| {
            at > cut.row || at == cut.row && self.point_of(place).is_none()
        })) {
            self.set_body_expanded(owner, true, cx);
            return true;
        }
        false
    }
}
