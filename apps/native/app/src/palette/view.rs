//! How the palette looks.
use super::{Palette, Row, rows::{Act, Item, Place}};
use crate::{keys, sidebar::icon, theme::look};
use gpui_kit::{
    assets::IconName,
    component::{ActiveTheme as _, Disableable as _, Icon, Sizable as _, button::{Button, ButtonVariants as _}, h_flex, input::Input, v_flex},
    prelude::FluentBuilder as _,
    *,
};
use rs3_core::{search::{byte_ranges, highlights}, state::list::Status};
use std::ops::Range;

/// Text with some of it emphasized.
fn marked(text: SharedString, ranges: Vec<Range<usize>>, color: Hsla) -> StyledText {
    let style = HighlightStyle { font_weight: Some(FontWeight::SEMIBOLD), color: Some(color), ..Default::default() };
    StyledText::new(text).with_highlights(ranges.into_iter().map(|range| (range, style)).collect::<Vec<_>>())
}

fn keycap(label: impl IntoElement, color: Hsla) -> Div {
    h_flex().flex_none().justify_center().min_w(px(20.)).h(px(20.)).px_1().rounded(px(4.)).text_color(color).text_xs().line_height(px(16.)).font_weight(FontWeight::MEDIUM).child(label)
}

/// A shortcut as one keycap for each key.
pub fn keycaps(parts: &[String], cx: &App) -> Div {
    let colors = cx.theme().colors;
    h_flex().flex_none().gap_1().children(parts.iter().map(|part| keycap(part.clone(), colors.muted_foreground).bg(colors.foreground.opacity(0.07))))
}

/// A key in the footer, which stands out from the words beside it.
fn footer_key(label: impl IntoElement, cx: &App) -> Div {
    let color = cx.theme().foreground;
    keycap(label, color).bg(color.opacity(0.08))
}

/// What the palette says of a thread's state, in a few more words than the thread list.
fn status_line(status: Status, cx: &App) -> impl IntoElement + use<> {
    let (dark, muted) = (cx.theme().is_dark(), look(cx).sidebar_muted);
    let pick = |light: u32, night: u32| -> Hsla { if dark { Hsla::from(rgb(night)).opacity(0.9) } else { rgb(light).into() } };
    let (label, dot, text) = match status {
        Status::Approval => ("Pending Approval", pick(0xfe9a00, 0xffd230), pick(0xe17100, 0xffd230)),
        Status::Input => ("Awaiting Input", pick(0x615fff, 0xa3b3ff), pick(0x4f39f6, 0xa3b3ff)),
        Status::NeedsYou => ("Needs you", pick(0x615fff, 0xa3b3ff), pick(0x4f39f6, 0xa3b3ff)),
        Status::Failed | Status::Limited => ("Failed", pick(0xfb2c36, 0xffa2a2), pick(0xe7000b, 0xffa2a2)),
        Status::Done => ("Completed", pick(0x00bc7d, 0x5ee9b5), pick(0x009966, 0x5ee9b5)),
        Status::Working | Status::Goal | Status::SettingUp => ("Working", pick(0x00a6f4, 0x74d4ff), pick(0x0084d1, 0x74d4ff)),
        other => (other.label(), muted, muted),
    };
    h_flex().flex_none().gap_1().text_size(px(10.)).text_color(text).child(div().size(px(6.)).rounded_full().bg(dot)).child(label)
}

/// Where a thread works: project, environment, branch and agent.
fn place_line(place: &Place, cx: &App) -> impl IntoElement + use<> {
    let muted = cx.theme().muted_foreground;
    let small = |icon: IconName| Icon::new(icon).size_3().flex_none().text_color(muted.opacity(0.7)).into_any_element();
    let text = |text: SharedString| div().min_w_0().truncate().child(text).into_any_element();
    let project = (!place.project.is_empty()).then(|| [place.mark.as_ref().map(|mark| icon::render(mark, px(12.), cx)), Some(text(place.project.clone()))]);
    let branch = place.branch.clone().map(|branch| [Some(small(if place.is_worktree { IconName::FolderGit2 } else { IconName::Folder })), Some(text(branch))]);
    let parts = [project, Some([Some(text(place.environment.clone())), None]), branch, Some([Some(crate::theme::provider_icon(px(12.), cx).opacity(0.7).into_any_element()), None]), place.is_open.then(|| [Some(text("Current thread".into())), None])];
    let dot = |at: usize| (at > 0).then(|| div().flex_none().text_color(muted.opacity(0.5)).child("·").into_any_element());
    h_flex().min_w_0().gap_1().children(parts.into_iter().flatten().enumerate().flat_map(|(at, part)| [dot(at)].into_iter().chain(part).flatten().collect::<Vec<_>>()))
}

/// How far the results fade out where more of them follow.
pub const FADE: f32 = 24.;
/// Above the first row and below the last.
pub const PADDING: f32 = 8.;

pub fn scrolled(list: &ListState, heights: &[f32]) -> f32 {
    let start = list.logical_scroll_top();
    heights[..start.item_ix.min(heights.len())].iter().sum::<f32>() + f32::from(start.offset_in_item)
}

impl Row {
    pub(super) fn height(&self, at: usize) -> f32 {
        match self {
            Row::Label(_) => if at == 0 { 28. } else { 34. },
            // Why it cannot be chosen takes more lines.
            Row::Item(item) if item.is_disabled && item.is_tall => 74.,
            Row::Item(item) if item.is_tall || item.hint.is_some() || item.message.is_some() => 50.,
            Row::Item(_) => 32.,
        }
    }
}

impl Palette {
    fn row(&self, at: usize, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let colors = cx.theme().colors;
        match self.rows.get(at) {
            None => div().into_any_element(),
            Some(Row::Label(label)) => div().px_2().pb(px(6.)).pt(px(if at == 0 { 6. } else { 12. })).text_xs().line_height(px(16.)).font_weight(FontWeight::MEDIUM).text_color(colors.muted_foreground).child(label.clone()).into_any_element(),
            Some(Row::Item(item)) => self.item(at, item, window, cx).into_any_element(),
        }
    }

    fn item(&self, at: usize, item: &Item, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let colors = cx.theme().colors;
        let (dark, muted) = (cx.theme().is_dark(), colors.muted_foreground);
        let is_chosen = self.chosen == Some(at);
        let typed = self.messages_for.clone();
        let place = item.thread.as_ref().map(|thread| [thread.project.as_deref(), thread.environment.as_deref()].into_iter().flatten().collect::<Vec<_>>().join(" · ")).filter(|place| !place.is_empty());
        // The second line says why it was found, else what it is.
        let (below, context) = match (&item.message, &item.hint) {
            (Some(message), _) => {
                let text = message.snippet.split_whitespace().collect::<Vec<_>>().join(" ");
                let who = if message.by_user { "You: " } else { "" };
                let ranges = highlights(&text, &typed).into_iter().map(|range| range.start + who.len()..range.end + who.len()).collect();
                (Some(marked(format!("{who}{text}").into(), ranges, colors.foreground).into_any_element()), place)
            }
            (None, Some(hint)) => {
                let ranges = byte_ranges(&hint.text, &hint.ranges).into_iter().map(|range| range.start + hint.label.len() + 2..range.end + hint.label.len() + 2).collect();
                (Some(marked(format!("{}: {}", hint.label, hint.text).into(), ranges, colors.foreground).into_any_element()), place.filter(|place| *place != hint.text))
            }
            _ if item.place.is_some() => (item.place.as_ref().map(|place| place_line(place, cx).into_any_element()), None),
            _ => (item.description.clone().filter(|_| item.is_tall).map(IntoElement::into_any_element), item.description.clone().filter(|_| !item.is_tall).map(Into::into)),
        };
        let shortcut = item.command.as_ref().and_then(|command| keys::shortcuts(command, cx).into_iter().next());
        let is_menu = matches!(item.act, Act::Menu(_));
        let spoken = [Some(item.title.to_string()), item.description.as_ref().map(|text| text.to_string()), item.message.as_ref().map(|message| message.snippet.clone()), item.time.as_ref().map(|time| time.to_string()), item.is_current.then(|| "current".into())];
        h_flex()
            .id(("palette-row", at))
            .test_support()
            .role(Role::ListBoxOption)
            .aria_label(spoken.into_iter().flatten().collect::<Vec<_>>().join(", "))
            .aria_selected(is_chosen)
            .when_some(shortcut.as_ref(), |row, parts| row.aria_keyshortcuts(parts.join("+")))
            .when(is_chosen, |row| row.aria_active_descendant().bg(if dark { colors.foreground.opacity(0.08) } else { colors.accent }))
            .when(item.is_disabled, |row| row.opacity(0.64))
            .when(!item.is_disabled, |row| {
                row.cursor_pointer().on_mouse_move(cx.listener(move |this, _, _, cx| {
                    if this.chosen != Some(at) {
                        this.chosen = Some(at);
                        cx.notify();
                    }
                }))
            })
            // The field keeps the keyboard.
            .on_mouse_down(MouseButton::Left, |_, window, _| window.prevent_default())
            .on_click(cx.listener(move |this, _, window, cx| {
                this.chosen = Some(at);
                if let Some(item) = this.chosen_item() {
                    this.run(&item, window, cx);
                }
            }))
            .w_full()
            .min_h(px(32.))
            .gap_2()
            .px_2()
            .py(px(6.))
            .rounded(px(8.))
            .text_sm()
            .line_height(px(20.))
            .child(div().flex_none().self_start().h(px(20.)).flex().items_center().child(match &item.mark {
                Some(mark) => icon::render(mark, px(16.), cx),
                None => Icon::new(item.icon).size_4().text_color(muted).into_any_element(),
            }))
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .child(
                        h_flex()
                            .gap(px(6.))
                            .min_w_0()
                            .children(item.place.as_ref().and_then(|place| place.status).map(|status| status_line(status, cx)))
                            .child(div().min_w_0().truncate().child(match item.strong_from {
                                Some(from) => marked(item.title.clone(), vec![from..item.title.len()], colors.foreground).into_any_element(),
                                None => item.title.clone().into_any_element(),
                            }))
                            .when_some(context, |line, context: String| line.child(div().flex_shrink_0().max_w(relative(0.45)).min_w_0().truncate().text_xs().text_color(muted.opacity(0.7)).child(context))),
                    )
                    .when_some(below, |lines, below| lines.child(div().w_full().text_xs().line_height(px(18.)).text_color(muted.opacity(0.7)).map(|line| if item.is_disabled { line } else { line.truncate() }).child(below))),
            )
            .when(item.is_current, |row| row.child(div().flex_none().text_xs().text_color(muted).child("Current")))
            .when_some(item.time.clone(), |row, time| row.child(div().flex_none().min_w(px(48.)).text_right().text_xs().text_color(muted.opacity(0.7)).child(time)))
            .when_some(shortcut, |row, parts| row.child(keycaps(&parts, cx)))
            .when(is_menu, |row| row.child(Icon::new(IconName::ChevronRight).size_4().flex_none().mr(px(-2.)).text_color(muted.opacity(0.7))))
    }

    fn footer(&self, submit: Option<(&'static str, bool)>, cx: &App) -> impl IntoElement + use<> {
        let colors = cx.theme().colors;
        let hint = |key: &'static str, text: &'static str| h_flex().gap_1().child(footer_key(key, cx)).child(text);
        let arrow = |icon: IconName| footer_key(Icon::new(icon).size_3(), cx);
        let enter = match submit {
            Some((label, false)) => label,
            _ => "Select",
        };
        let in_step = !self.views.is_empty();
        let is_searching = self.searching.is_some() && self.message_query(&self.text(cx), cx).is_some() && !self.rows.is_empty();
        h_flex()
            .flex_none()
            .justify_between()
            .gap_2()
            .px_4()
            .py(px(10.))
            .border_t_1()
            .border_color(colors.foreground.opacity(0.07))
            .bg(colors.foreground.opacity(0.025))
            .text_sm()
            .line_height(px(20.))
            .font_weight(FontWeight::MEDIUM)
            .text_color(colors.muted_foreground)
            .child(
                h_flex()
                    .gap_3()
                    .child(h_flex().gap_1().child(arrow(IconName::ArrowUp)).child(arrow(IconName::ArrowDown)).child("Navigate"))
                    .child(hint("Enter", enter))
                    .when(in_step, |hints| hints.child(hint("Backspace", "Back")))
                    .child(hint("Esc", if in_step { "Back" } else { "Close" })),
            )
            .when(is_searching, |footer| footer.child(div().id("palette-status").role(Role::Status).aria_label("Searching messages…").text_xs().child("Searching messages…")))
    }
}

impl Render for Palette {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if !self.is_open {
            return div().into_any_element();
        }
        let (colors, is_dark) = (cx.theme().colors, cx.theme().is_dark());
        let typed = self.text(cx);
        let submit = self.submit_button(&typed, cx);
        let summary = self.summary(&typed, cx);
        let height = crate::titlebar::room(window).height;
        let top = (height * 0.25).min(height * 0.9 - px(420.)).max(height * 0.1);
        // Without the borders, the field and the footer.
        let room = (height - top - height * 0.1).min(px(420.)) - px(if summary.is_some() { 165. } else { 91. });
        let in_step = !self.views.is_empty();
        let submit_shown = submit.as_ref().map(|submit| (submit.label, submit.needs_modifier));
        let button = submit.map(|submit| {
            let keys = if submit.needs_modifier { "Ctrl Enter" } else { "Enter" };
            Button::new("palette-submit").outline().xsmall().disabled(!submit.is_ready).accessibility_label(format!("{} ({keys})", submit.label)).child(h_flex().gap_1().child(submit.label).child(footer_key(keys, cx))).on_click(cx.listener(|this, _, window, cx| {
                this.submit(window, cx);
            }))
        });
        let before = if in_step {
            Button::new("palette-back").ghost().xsmall().icon(Icon::new(IconName::ArrowLeft).size_4()).accessibility_label("Back").on_click(cx.listener(|this, _, window, cx| this.pop(window, cx))).into_any_element()
        } else {
            Icon::new(IconName::Search).size_4().text_color(colors.muted_foreground).into_any_element()
        };
        let is_empty = self.rows.is_empty();
        let empty = is_empty.then(|| {
            let text = self.empty_text(&typed, cx);
            div().id("palette-empty").role(Role::Status).aria_label(text.clone()).py(px(40.)).px_4().text_center().text_sm().text_color(colors.muted_foreground).child(text)
        });
        let this = cx.weak_entity();
        // The list wants a height, and a short one should not leave a gap.
        let heights: Vec<f32> = self.rows.iter().enumerate().map(|(at, row)| row.height(at)).collect();
        let whole = heights.iter().sum::<f32>() + PADDING * 2.;
        let above = scrolled(&self.list, &heights);
        self.height = whole.min(f32::from(room));
        let fade = |angle: f32| div().absolute().left_0().right_0().h(px(FADE)).bg(linear_gradient(angle, linear_color_stop(colors.background, 0.), linear_color_stop(colors.background.opacity(0.), 1.)));
        let results = list(self.list.clone(), move |at, window, cx| this.update(cx, |this, cx| this.row(at, window, cx)).unwrap_or_else(|_| div().into_any_element())).size_full().p(px(PADDING));
        let panel = v_flex()
            .id("palette")
            .test_support()
            .role(Role::Dialog)
            .aria_label("Command palette")
            .occlude()
            .w_full()
            .max_w(px(576.))
            .rounded(px(16.))
            .overflow_hidden()
            .border_1()
            .border_color(if is_dark { colors.border } else { colors.foreground.opacity(0.1) })
            .bg(colors.background)
            .text_color(colors.foreground)
            .shadow(vec![BoxShadow { color: hsla(0., 0., 0., if is_dark { 0.9 } else { 0.65 }), offset: point(px(0.), px(24.)), blur_radius: px(64.), spread_radius: px(-24.), inset: false }])
            .child(
                h_flex()
                    .flex_none()
                    .gap(px(7.))
                    .pl(px(18.))
                    .pr(px(14.))
                    .h(px(48.))
                    .child(before)
                    .child(div().flex_1().min_w_0().child(Input::new(&self.input).appearance(false).px_0().aria_label("Command palette")))
                    .children(button),
            )
            .children(summary.map(|summary| {
                v_flex().flex_none().px_2().when_some(summary.heading, |part, heading| part.child(div().px_2().py(px(6.)).text_xs().font_weight(FontWeight::MEDIUM).text_color(colors.muted_foreground).child(heading))).child(
                    h_flex().gap_2().px_2().py(px(6.)).child(Icon::new(summary.icon).size_4().flex_none().text_color(colors.muted_foreground)).child(
                        v_flex().min_w_0().flex_1().text_sm().child(div().truncate().child(summary.title)).child(div().truncate().text_xs().text_color(colors.muted_foreground).child(summary.text)),
                    ),
                )
            }))
            .children(empty)
            .when(!is_empty, |panel| panel.child(
                div()
                    .id("palette-results")
                    .role(Role::ListBox)
                    .aria_label("Results")
                    .relative()
                    .flex_none()
                    .w_full()
                    .h(px(self.height))
                    .child(results)
                    .when(above > 1., |list| list.child(fade(180.).top_0()))
                    .when(above + self.height < whole - 1., |list| list.child(fade(0.).bottom_0())),
            ))
            .child(self.footer(submit_shown, cx));
        div()
            .id("palette-backdrop")
            .absolute()
            .inset_0()
            .occlude()
            .flex()
            .justify_center()
            .items_start()
            .px_4()
            .pt(top)
            .bg(colors.background.opacity(if is_dark { 0.64 } else { 0.6 }))
            .on_mouse_down(MouseButton::Left, cx.listener(|this, _, window, cx| {
                window.prevent_default();
                this.close(window, cx);
            }))
            .child(panel.on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation()))
            .into_any_element()
    }
}
