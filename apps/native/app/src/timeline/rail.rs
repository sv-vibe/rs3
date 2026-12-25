//! The marks at the left edge, one for each message of the user's, to see where one is and to jump.
//! Sizes and limits are those of the web's `TimelineMinimap`.
use super::{Deselect, Jump, LineDown, LineUp, Timeline, ToEnd, ToStart, draw::{self, icon}, item::Kind as Of};
use crate::{markdown, theme};
use gpui_kit::{component::{ActiveTheme as _, tooltip::Tooltip}, prelude::FluentBuilder as _, *};
use std::ops::Range;

const SPACING: f32 = 8.;
/// Closer than this, marks would merge into a bar.
const LEAST_SPACING: f32 = 5.;
const LEFT: f32 = 32.;
const WIDEST: f32 = 40.;
/// Room beside the text for the marks to stay. With less they show only under the pointer.
const ROOM: f32 = 48.;
/// Half a button for the previous or next message.
const REACH: f32 = 14.;
/// As much of a message as its preview reads.
const PREVIEW: usize = 1_500;

type Ui<'a> = Context<'a, Timeline>;

/// Where the marks stand, relative to the timeline.
#[derive(Clone, Copy)]
struct Place {
    left: f32,
    top: f32,
    height: f32,
    /// How far to the right the pointer finds them.
    width: f32,
    stays: bool,
}

/// The share of the height at which a mark stands.
fn share(index: usize, count: usize) -> f32 {
    index as f32 / (count.max(2) - 1) as f32
}

/// On a short rail neighbours share a mark: the one an item belongs to.
fn mark_of(index: usize, count: usize, marks: usize) -> usize {
    if marks >= count { index } else { (share(index, count) * (marks - 1) as f32).round() as usize }
}

fn plain(text: &str) -> String {
    let text = &text[..text.floor_char_boundary(PREVIEW)];
    let rows = markdown::parse(text, false).rows;
    rows.iter().flat_map(|row| row.text.split_whitespace()).collect::<Vec<_>>().join(" ")
}

impl Timeline {
    fn rail(&self, window: &Window) -> Option<Place> {
        let view = self.list.viewport_bounds();
        let count = self.marks.len();
        if count < 2 || view.size.width == px(0.) {
            return None;
        }
        let gutter = draw::gutter(self.is_narrow, window);
        let lane = f32::from(view.size.width - self.side) - 2. * gutter;
        let room = (gutter + (lane - theme::CONTENT_WIDTH).max(0.) / 2.).floor();
        let (left, width) = if room < LEFT + REACH { (0., room.min(8.)) } else { (LEFT, (room - LEFT).min(WIDEST)) };
        // Centred between the window's top and the terminal, past the header and the message box.
        let top = -theme::TOPBAR_HEIGHT;
        let bottom = f32::from(crate::titlebar::area(window).bottom() - self.below - view.top());
        let height = ((count - 1) as f32 * SPACING).min((bottom - top - 236.).max(64.));
        Some(Place { left, top: ((top + bottom - height) / 2.).round(), height, width, stays: room >= ROOM })
    }

    /// The user's messages whose turns are on screen, below `inset` from the top.
    fn marks_shown(&self, inset: Pixels) -> Range<usize> {
        let view = self.list.viewport_bounds();
        let drawn = self.drawn.borrow();
        let mut shown = drawn.iter().filter(|(_, row)| row.bounds.bottom() > view.top() + inset && row.bounds.top() < view.bottom()).filter_map(|(row, _)| self.owners.get(*row));
        let Some(first) = shown.next() else { return 0..0 };
        let last = shown.next_back().unwrap_or(first);
        let end = self.marks.partition_point(|mark| mark <= last);
        self.marks.partition_point(|mark| mark <= first).saturating_sub(1).min(end)..end
    }

    /// The first message of the user's on screen, or the one whose answer fills it.
    fn current_mark(&self) -> Option<usize> {
        let range = self.marks_shown(px(25.));
        let view = self.list.viewport_bounds();
        let first = *self.marks.get(range.start)?;
        let is_above = self.drawn.borrow().get(&self.start(first)).is_none_or(|row| row.bounds.bottom() <= view.top() + px(25.));
        Some(if is_above && range.len() > 1 { range.start + 1 } else { range.start })
    }

    fn go_to_mark(&mut self, mark: usize, cx: &mut Ui) {
        if let Some(owner) = self.marks.get(mark) {
            self.list.scroll_to(ListOffset { item_ix: self.start(*owner), offset_in_item: px(0.) });
            cx.notify();
        }
    }

    fn point_at_mark(&mut self, mark: Option<usize>, cx: &mut Ui) {
        if self.mark != mark {
            self.mark = mark;
            cx.notify();
        }
    }

    fn step_mark(&mut self, step: isize, cx: &mut Ui) {
        let from = self.mark.or_else(|| self.current_mark()).unwrap_or(0);
        self.point_at_mark(Some(from.saturating_add_signed(step).min(self.marks.len().saturating_sub(1))), cx);
    }

    /// The start of a message, and of the last answer to it.
    fn preview(&self, mark: usize, cx: &App) -> (String, String) {
        let items = self.model.read(cx).items(&self.thread);
        let turn = self.marks[mark]..self.marks.get(mark + 1).copied().unwrap_or(items.len());
        let turn = items.get(turn).unwrap_or_default();
        let asked = turn.first().map_or(String::new(), |item| if let Of::User(user) = &item.kind { plain(&user.text) } else { String::new() });
        let answer = turn.iter().rev().find_map(|item| if let Of::Reply { text, .. } = &item.kind { Some(&**text).filter(|text| !text.trim().is_empty()) } else { None });
        (if asked.is_empty() { "User message".into() } else { asked }, answer.map(plain).unwrap_or_default())
    }

    pub(super) fn render_rail(&self, window: &Window, cx: &mut Ui) -> Option<impl IntoElement + use<>> {
        let place = self.rail(window)?;
        let colors = cx.theme().colors;
        let count = self.marks.len();
        let marks = count.min(((place.height / LEAST_SPACING) as usize + 1).max(2));
        let has_keyboard = self.rail_focus.is_focused(window) && window.last_input_was_keyboard();
        let active = self.mark.or_else(|| has_keyboard.then(|| self.current_mark()).flatten()).filter(|mark| *mark < count);
        let words = active.map(|mark| self.preview(mark, cx));
        let active_mark = active.map(|mark| mark_of(mark, count, marks));
        let view = cx.entity();
        // The rows are placed before this is painted, so the marks never lag behind them.
        let paint = canvas(
            |_, _, _| (),
            move |bounds, _, window, cx| {
                let shown = view.read(cx).marks_shown(px(0.));
                let shown = if shown.is_empty() { None } else { Some(mark_of(shown.start, count, marks)..=mark_of(shown.end - 1, count, marks)) };
                for mark in 0..marks {
                    let distance = active_mark.map(|active| active.abs_diff(mark));
                    let width = match distance { Some(0) => 24., Some(1) => 16., Some(2) => 10., _ => 8. };
                    let y = (bounds.size.height * share(mark, marks)).round() - px(1.);
                    let line = Bounds::new(bounds.origin + point(px(0.), y), size(px(width), px(2.)));
                    let color = colors.muted_foreground.opacity(if distance == Some(0) { 0.6 } else { 0.25 });
                    window.paint_quad(fill(line, color).corner_radii(px(1.)));
                    if shown.as_ref().is_some_and(|shown| shown.contains(&mark)) {
                        window.paint_quad(fill(line, colors.foreground.opacity(0.55)).corner_radii(px(1.)));
                    }
                }
            },
        );
        let index_at = move |this: &Self, at: Point<Pixels>| {
            let inside = f32::from(at.y - this.list.viewport_bounds().top()) - place.top;
            ((inside / place.height).clamp(0., 1.) * (count - 1) as f32).round() as usize
        };
        let is_seen = place.stays || active.is_some();
        let hits = div()
            .id("message-marks")
            .test_support()
            .role(Role::Button)
            .aria_label(format!("Jump to message: {}", words.as_ref().map_or("User message", |(asked, _)| asked)))
            .track_focus(&self.rail_focus)
            .tab_index(0)
            .cursor_pointer()
            .absolute()
            .left(px(place.left))
            .top(px(place.top - 4.))
            .w(px(place.width))
            .h(px(place.height + 8.))
            .border_1()
            .border_color(transparent_black())
            .focus_visible(|this| this.border_color(colors.ring))
            .on_mouse_down(MouseButton::Left, |_, window, cx| {
                window.prevent_default();
                cx.stop_propagation();
            })
            .on_mouse_move(cx.listener(move |this, event: &MouseMoveEvent, _, cx| {
                if this.drag.is_none() {
                    this.point_at_mark(Some(index_at(this, event.position)), cx);
                }
            }))
            .on_hover(cx.listener(|this, hovered, _, cx| if !hovered { this.point_at_mark(None, cx) }))
            .on_action(cx.listener(|this, _: &LineUp, _, cx| this.step_mark(-1, cx)))
            .on_action(cx.listener(|this, _: &LineDown, _, cx| this.step_mark(1, cx)))
            .on_action(cx.listener(|this, _: &ToStart, _, cx| this.point_at_mark(Some(0), cx)))
            .on_action(cx.listener(|this, _: &ToEnd, _, cx| this.point_at_mark(Some(this.marks.len().saturating_sub(1)), cx)))
            .on_action(cx.listener(|this, _: &Deselect, window, cx| {
                this.point_at_mark(None, cx);
                window.focus(&this.focus, cx);
            }))
            .on_click(cx.listener(|this, _, _, cx| {
                if let Some(mark) = this.mark.or_else(|| this.current_mark()) {
                    this.go_to_mark(mark, cx);
                }
            }));
        let step = |id: &'static str, label: &'static str, name: &'static str, top: f32, jump: Jump| {
            div()
                .id(id)
                .test_support()
                .role(Role::Button)
                .aria_label(label)
                .focusable()
                .tab_index(0)
                .cursor_pointer()
                .absolute()
                .left(px(place.left + 4. - 10.))
                .top(px(top))
                .size(px(20.))
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(4.))
                .border_1()
                .border_color(transparent_black())
                .opacity(0.)
                .hover(|this| this.opacity(1.).bg(colors.accent))
                .focus_visible(|this| this.opacity(1.).border_color(colors.ring))
                .child(icon(name).size(px(16.)).text_color(colors.foreground.opacity(0.9)))
                .tooltip({
                    let jump = jump.clone();
                    move |window, cx| Tooltip::new(label).action(&jump, None).build(window, cx)
                })
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_click(cx.listener(move |this, _, _, cx| this.jump(&jump, cx)))
        };
        let popup = words.zip(active).map(|((asked, answer), mark)| {
            const ROOM: f32 = 160.;
            let words = div()
                .w(px(320.))
                .p_3()
                .rounded(px(12.))
                .border_1()
                .border_color(colors.border)
                .bg(colors.popover)
                .shadow_xl()
                .text_sm()
                .line_height(px(20.))
                .child(div().truncate().font_weight(FontWeight::MEDIUM).child(asked))
                .when(!answer.is_empty(), |words| words.child(div().mt_1().line_clamp(3).text_ellipsis().text_color(colors.muted_foreground).child(answer)));
            let middle = place.top + place.height * share(mark, count);
            // The mark is level with the middle of the words, whose height is not known here.
            deferred(div().absolute().left(px(place.left + 32.)).top(px(middle - ROOM / 2.)).h(px(ROOM)).flex().flex_col().justify_center().child(words))
        });
        let steps = (place.width >= REACH).then(|| {
            [
                step("previous-message", "Previous turn", "chevron-up", place.top - 26., Jump::Previous),
                step("next-message", "Next turn", "chevron-down", place.top + place.height + 6., Jump::Next),
            ]
        });
        Some(
            div()
                .absolute()
                .top_0()
                .left_0()
                .size_0()
                .when(is_seen, |rail| rail.child(paint.absolute().left(px(place.left)).top(px(place.top)).w(px(24.)).h(px(place.height))))
                .child(hits)
                .children(steps.into_iter().flatten())
                .children(popup),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::mark_of;

    /// A long conversation on a short rail: every message keeps a mark, first and last at the ends.
    #[test]
    fn neighbours_share_marks_on_a_short_rail() {
        let shared: Vec<_> = (0..100).map(|index| mark_of(index, 100, 14)).collect();
        assert_eq!((shared[0], shared[99]), (0, 13));
        assert!(shared.windows(2).all(|pair| pair[1] - pair[0] <= 1));
        assert_eq!(mark_of(5, 9, 9), 5);
    }
}
