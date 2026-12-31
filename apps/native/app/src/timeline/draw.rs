//! How each row looks.
use super::{
    Event, Timeline,
    cell::{Cell, Placed},
    folds::FoldRow,
    images::{self, Loaded},
    languages,
    item::{Agent, AgentState, Fold, Item, Kind as Of, Meta, Picture, Source, State, Step, Tone, User},
    time, viewer,
};
use crate::{
    markdown::{Code, Container, Kind, Part, Row, Style},
    model::{now, split},
    theme::{self, Look, look},
};
use gpui_kit::{
    assets::IconName,
    component::{
        ActiveTheme as _, Disableable as _, Icon, Sizable as _,
        button::{Button, ButtonVariants as _},
        h_flex,
        tooltip::Tooltip,
    },
    prelude::FluentBuilder as _,
    *,
};
use rs3_core::workspace::relations;
use std::{ops::Range, rc::Rc};

pub fn summary_label(row: &Row, title: usize, cx: &App) -> StyledText {
    let look = look(cx);
    let heading = (title > 0).then_some((0..title, HighlightStyle { color: Some(look.prose), ..Default::default() }));
    let spans = row.spans.iter().map(|(range, style)| (range.clone(), highlight(style, false, &look)));
    let mono = row.spans.iter().filter(|(_, style)| style.code).map(|(range, _)| (range.clone(), cx.theme().mono_font_family.clone()));
    StyledText::new(row.text.clone()).with_highlights(heading.into_iter().chain(spans)).with_font_family_overrides(mono)
}

/// A line of text, in rems like all sizes here that follow the text.
pub(super) const LINE: f32 = 22.75 / 16.;
const WORK_LINE: Rems = rems(1.75);
/// A step inside an opened group.
const NESTED_LINE: Rems = rems(1.5);
/// Where the words of a line of work start, past its icon.
const WORK_INDENT: f32 = 32.;
const PICTURE_HEIGHT: f32 = 400.;

type Ui<'a> = Context<'a, Timeline>;
#[cfg(not(test))]
type Pressable = Stateful<Div>;
/// Tests find it by its name.
#[cfg(test)]
type Pressable = gpui_kit::base::ObservedElement<Stateful<Div>>;

pub(super) fn icon(name: &str) -> Icon {
    let file = match name {
        "pull-request" => "git-pull-request",
        "rs3-code" => "square-terminal",
        "minimize" => "minimize-2",
        name => name,
    };
    Icon::empty().path(format!("icons/{file}.svg")).size(px(15.)).flex_none()
}

pub(super) fn shift(container: &Container) -> f32 {
    match container {
        Container::Quote => 14.8,
        Container::Item { wide: true, .. } => 34.,
        Container::Item { .. } => 20.,
    }
}

/// Room beside the text column.
pub(super) fn gutter(is_narrow: bool, window: &Window) -> f32 {
    if is_narrow || crate::titlebar::room(window).width < px(640.) { 12. } else { 48. }
}

/// Something to press, light enough to be built for each frame of a scroll.
pub(super) fn pressable(id: impl Into<ElementId>, label: impl Into<SharedString>, cx: &App) -> Pressable {
    let colors = cx.theme().colors;
    plain(id, label, cx).hover(|this| this.bg(colors.accent).text_color(colors.foreground))
}

/// The same without a background under the pointer.
fn plain(id: impl Into<ElementId>, label: impl Into<SharedString>, cx: &App) -> Pressable {
    let colors = cx.theme().colors;
    div()
        .id(id)
        .test_support()
        .role(Role::Button)
        .aria_label(label)
        .focusable()
        .tab_index(0)
        .cursor_pointer()
        .rounded(px(6.))
        .border_1()
        .border_color(transparent_black())
        .focus_visible(|this| this.border_color(colors.ring))
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
}

pub(super) fn icon_button(id: impl Into<ElementId>, name: &str, label: &'static str, edge: f32, cx: &App) -> Pressable {
    pressable(id, label, cx)
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .size(px(24.))
        .text_color(cx.theme().muted_foreground)
        .child(icon(name).size(px(edge)))
        .tooltip(move |window, cx| Tooltip::new(label).build(window, cx))
}

/// The room an icon takes before the words of a line of work.
fn slot(icon: Icon) -> Div {
    h_flex().flex_none().size(px(24.)).justify_center().child(icon.size(px(16.)))
}

/// A line of work: an icon and words, level with those of the lines around it.
fn work_line<E: Styled>(line: E, nested: bool) -> E {
    line.flex().items_center().gap(px(6.)).px(px(1.)).h(if nested { NESTED_LINE } else { WORK_LINE }).max_w_full().text_sm()
}

/// `truncate` stops wrapping but keeps line breaks, and a line of work has a fixed height: a command of
/// several lines would be drawn over its neighbours.
fn on_one_line(text: &SharedString) -> SharedString {
    if text.contains(['\n', '\r']) { rs3_core::state::worklog::one_line(text).into() } else { text.clone() }
}

const WARNING: u32 = 0xfe9a00;

/// The icons of steps are quieter than their words.
fn faded(color: Hsla, cx: &App) -> Hsla {
    if cx.theme().is_dark() { color.opacity(0.7) } else { Hsla { l: color.l * 0.6, ..color }.opacity(0.7) }
}

/// The web's colours for words that warn or report a failure. Its icons use the theme's.
fn alarm(is_warning: bool, cx: &App) -> Hsla {
    rgb(match (is_warning, cx.theme().is_dark()) {
        (true, true) => 0xffb900,
        (true, false) => 0xbb4d00,
        (false, true) => 0xff6467,
        (false, false) => 0xc10007,
    })
    .into()
}

fn hint(text: String) -> impl Fn(&mut Window, &mut App) -> AnyView + 'static {
    move |window, cx| Tooltip::new(text.clone()).max_w(px(560.)).build(window, cx)
}

impl Timeline {
    pub(super) fn render_row(&mut self, index: usize, window: &mut Window, cx: &mut Ui) -> AnyElement {
        let Some(row) = self.rows.get(index).cloned() else { return self.render_end(window, cx) };
        let owner = self.owners[index];
        let fold = self.body_fold_row(index, owner, window, cx);
        if fold == FoldRow::Hidden {
            return div().h_0().into_any_element();
        }
        let is_first = index == 0 || self.owners[index - 1] != owner;
        let is_last = self.owners.get(index + 1) != Some(&owner);
        let model = self.model.clone();
        let kind = model.read(cx).items(&self.thread).get(owner).map(|item| &item.kind);
        let sent = if let Some(Of::User(user)) = kind { Some(user.clone()) } else { None };
        let (is_plan, is_dim) = (matches!(kind, Some(Of::Plan { .. })), matches!(kind, Some(Of::Step(_) | Of::Problem { .. })));
        let is_work = matches!(kind, Some(Of::Step(_) | Of::Problem { .. } | Of::Group { .. } | Of::Thinking { .. } | Of::Divider { .. } | Of::Agent(_) | Of::MoreAgents { .. } | Of::Turn { .. } | Of::Working { .. } | Of::Created { .. }));
        let nested = matches!(kind, Some(Of::Step(step)) if step.nested);
        let look = look(cx);
        let colors = cx.theme().colors;

        let prose = match () {
            _ if is_dim => colors.muted_foreground,
            _ if sent.is_some() => colors.foreground,
            _ => look.prose,
        };
        let body = self.render_body(index, owner, &row, is_dim, prose, window, cx);
        let gap = if is_first { 0. } else { row.gap };
        let scale = f32::from(window.rem_size()) / 16.;
        let shift = |container: &Container| shift(container) * scale;
        let indent: f32 = row.containers.iter().map(shift).sum();
        // What an opened step shows starts below its words, whose container is already in `indent`.
        let part = row_part(&row);
        let start = match part {
            _ if sent.is_some() => 0.,
            Some(_) if is_work => 0.,
            None if is_work => WORK_INDENT - 20. + if nested { 16. } else { 0. },
            _ => 4.,
        };
        let mut x = start;
        let mut marks: Vec<Div> = vec![];
        for (depth, container) in row.containers.iter().enumerate() {
            match container {
                // The bar runs through the space above the row when the row before is in the same quote.
                Container::Quote => marks.push(div().absolute().left(px(x)).top(px(if depth < row.shared { 0. } else { gap })).bottom_0().w(px(2.)).bg(look.quote)),
                Container::Item { marker: None, checked: None, .. } => {}
                Container::Item { marker, checked, .. } => {
                    let gutter = h_flex().absolute().left(px(x)).top(px(gap)).w(px(shift(container))).h(rems(LINE)).justify_end().text_sm().text_color(look.prose).pr(px(7.));
                    marks.push(match checked {
                        Some(done) => gutter.pr(px(4.)).child(checkbox(*done, cx)),
                        None => gutter.children(marker.clone()),
                    });
                }
            }
            x += shift(container);
        }
        let column = div().relative().w_full().max_w(px(theme::CONTENT_WIDTH)).pt(px(gap)).when(!is_work, |column| column.pr_1()).pl(px(start + indent)).children(marks);
        let column = if let Some(user) = sent.filter(|_| part != Some(Part::Meta)) {
            self.render_sent(index, owner, &user, column, body, fold, window, cx)
        } else if is_plan {
            let frame = div().w_full().max_w(px(theme::CONTENT_WIDTH)).px_4().border_color(colors.border).border_x_1().bg(colors.popover);
            let frame = frame.when(is_first, |frame| frame.rounded_t(px(12.)).border_t_1().pt_2()).when(is_last, |frame| frame.rounded_b(px(12.)).border_b_1().pb_4());
            frame.child(column.max_w_full().child(body))
        } else {
            column.child(body)
        };
        let gutter = gutter(self.is_narrow, window);
        let child = div()
            .w_full()
            .flex()
            .justify_center()
            .pl(px(gutter))
            .pr(px(gutter) + self.side)
            .pt(px(self.above(index)))
            .child(column)
            .into_any_element();
        Placed { row: index, drawn: self.drawn.clone(), child }.into_any_element()
    }

    /// A row of a message, on the bubble it shares with the message's other rows.
    fn render_sent(&mut self, index: usize, owner: usize, user: &User, column: Div, body: AnyElement, fold: FoldRow, window: &mut Window, cx: &mut Ui) -> Div {
        let muted = cx.theme().muted_foreground;
        let part = |index: usize| self.rows.get(index).and_then(|row| row_part(row));
        let is_first = index == 0 || self.owners[index - 1] != owner;
        let is_last = fold.ends_body() || self.owners.get(index + 1) != Some(&owner) || part(index + 1) == Some(Part::Meta);
        let lane = div().w_full().max_w(px(theme::CONTENT_WIDTH)).flex().flex_col().items_end().when(is_first, |lane| {
            let is_ours = user.author.as_ref().is_some_and(|author| author == "rs3");
            lane.when(is_ours, |lane| lane.child(div().mr_1().pb_1().text_size(rems(11. / 16.)).line_height(rems(1.)).text_color(muted.opacity(0.7)).child("Sent by rs3")))
                .children(user.delivery.map(|(label, is_wrong)| self.render_delivery(index, label, is_wrong, cx)))
        });
        // What was attached stands above the words as shapes of its own.
        if part(index) == Some(Part::Attachments) {
            return lane.child(div().max_w(relative(0.8)).when(!is_last, |files| files.pb_1()).child(body));
        }
        let is_header = part(index) == Some(Part::Author);
        let after_files = !is_first && part(index - 1) == Some(Part::Attachments);
        let is_first = is_first || after_files;
        let width = match (user.folds(), self.sections[owner].open) {
            (true, false) => Length::Auto,
            (true, true) => relative(0.8).into(),
            _ => self.bubble_width(owner, window, cx).into(),
        };
        let actions = (is_first && self.sections[owner].floats).then(|| {
            div().absolute().right(relative(1.)).top_0().bottom_0().mr_2().max_w(px(140.)).flex().items_center().child(self.render_actions(index, owner, user, window, cx).flex_wrap())
        });
        let bubble = div()
            .relative()
            .w(width)
            .max_w(relative(0.8))
            .min_w_0()
            .bg(look(cx).message)
            .when(is_first, |bubble| bubble.rounded_t(px(16.)).when(after_files || user.after_own, |bubble| bubble.rounded_tr(px(6.))))
            .when(is_last, |bubble| bubble.rounded_b(px(16.)).when(user.before_own, |bubble| bubble.rounded_br(px(6.))))
            .children(actions);
        lane.child(if is_header {
            bubble.child(body)
        } else {
            let content = column.max_w_full().pr_0().child(body);
            bubble.px_3().when(is_first, |bubble| bubble.pt_3()).when(is_last, |bubble| bubble.pb_3())
                .child(self.clip_body(index, fold, content, cx))
                .children(self.body_fold_button(owner, &user.message, fold, cx))
        })
    }

    pub(super) fn render_body(&mut self, index: usize, owner: usize, row: &Rc<Row>, is_dim: bool, prose: Hsla, window: &mut Window, cx: &mut Ui) -> AnyElement {
        let look = look(cx);
        let colors = cx.theme().colors;
        let font = cx.theme().mono_font_family.clone();
        let mono = || font.clone();
        // Without a screen reader the rows need no names, and so no state of their own.
        let named = window.is_a11y_active();
        let name = |element: Div, role: Role| if named { element.id(("row", index)).role(role).aria_label(row.text.clone()).into_any_element() } else { element.into_any_element() };
        match &row.kind {
            Kind::Text => {
                let tallest = row.formulas.iter().fold(0f32, |tallest, (_, formula)| tallest.max(formula.size(window.rem_size() * 0.875).0.height.into()));
                name(div().text_sm().line_height((window.rem_size() * LINE).max(px(tallest + 4.))).text_color(prose).child(self.render_text(index, row, 0, window, cx)), Role::Paragraph)
            }
            Kind::Heading(level) => {
                let text = div()
                    .text_size(rems([20., 18., 16., 14., 14., 14.][(*level as usize).clamp(1, 6) - 1] / 16.))
                    .line_height(relative(1.3))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(if *level == 6 || is_dim { colors.muted_foreground } else { colors.foreground })
                    .child(self.render_text(index, row, 0, window, cx));
                if named { text.id(("row", index)).role(Role::Heading).aria_level(*level as usize).aria_label(row.text.clone()).into_any_element() } else { text.into_any_element() }
            }
            Kind::Name => name(div().font_family(mono()).text_size(cx.theme().mono_font_size * (11. / 13.)).line_height(relative(1.45)).text_color(colors.muted_foreground).child(self.render_text(index, row, 0, window, cx)), Role::Paragraph),
            Kind::Rule => name(div().h(px(1.)).bg(colors.border), Role::Splitter),
            Kind::Code { code, first, last, .. } => {
                let text = self.render_text(index, row, 0, window, cx);
                let frame = div().w_full().bg(look.code).border_color(look.code_border).border_x_1();
                let text = div().px(px(14.4)).font_family(mono()).text_size(cx.theme().mono_font_size).line_height(relative(1.375)).text_color(if code.language == "output" { colors.muted_foreground } else { colors.foreground }).child(text);
                let text = if code.wrapped(cx) {
                    text.into_any_element()
                } else {
                    let (code, inner) = (code.clone(), div().relative().left(px(-code.scrolled.get())).whitespace_nowrap().child(text));
                    let sideways = cx.listener(move |_, event: &ScrollEvent, _, cx| {
                        let delta = event.delta.pixel_delta(px(18.));
                        let by = if event.modifiers.shift && delta.x == px(0.) { delta.y } else { delta.x };
                        if by == px(0.) || delta.y.abs() > by.abs() {
                            return;
                        }
                        let (widest, room) = code.width.get();
                        code.scrolled.set((code.scrolled.get() - f32::from(by)).clamp(0., (widest - room + 24.).max(0.)));
                        cx.stop_propagation();
                        cx.notify();
                    });
                    div().overflow_hidden().on_scroll(sideways).child(inner).into_any_element()
                };
                let frame = frame.when(*first, |frame| frame.rounded_t(px(8.)).border_t_1().child(self.render_code_header(index, code, cx))).child(text);
                name(frame.when(*last, |frame| frame.rounded_b(px(8.)).border_b_1().pb(px(12.8))), Role::Code)
            }
            Kind::Table { columns, header } => {
                let count = row.cells.len();
                let cells: Vec<AnyElement> = (0..count)
                    .map(|cell| {
                        let width = columns.widths.get(cell).copied().unwrap_or(24.);
                        let padding = if cell > 0 { 12. } else { 0. } + if cell + 1 < count { 12. } else { 0. };
                        let element = div()
                            .flex_basis(px(width + padding))
                            .flex_grow(width)
                            .flex_shrink(1.)
                            .min_w(px(columns.words.get(cell).copied().unwrap_or(12.) + padding))
                            .py(px(if *header { 8.8 } else { 7.2 }))
                            .when(cell > 0, |cell| cell.pl_3())
                            .when(cell + 1 < count, |cell| cell.pr_3())
                            .when(columns.right.get(cell) == Some(&true), |cell| cell.flex().justify_end())
                            .child(self.render_text(index, row, cell, window, cx));
                        if named {
                            let role = if *header { Role::ColumnHeader } else { Role::Cell };
                            return element.id(("cell", cell)).role(role).aria_label(row.text[row.cells[cell].clone()].to_owned()).into_any_element();
                        }
                        element.into_any_element()
                    })
                    .collect();
                let line = div().w_full().flex().text_sm().line_height(rems(LINE)).text_color(look.prose).when(*header, |row| row.font_weight(FontWeight::SEMIBOLD).text_color(colors.foreground));
                name(line.border_b_1().border_color(colors.border.opacity(0.6)).children(cells), Role::Row)
            }
            Kind::Formula(formula) => {
                let size = window.rem_size() * 0.875;
                let (extent, _) = formula.size(size);
                let (formula, source) = (formula.clone(), formula.source.clone());
                let paint = canvas(|_, _, _| (), move |bounds, _, window, cx| formula.paint(bounds.origin, size, look.prose, window, cx));
                // One wider than the column is scrolled sideways.
                let inner = div().mx_auto().flex_none().w(extent.width).h(extent.height).child(paint.size_full());
                div().id(("formula", index)).role(Role::Math).aria_label(source).w_full().flex().overflow_x_scroll().py_1().child(inner).into_any_element()
            }
            Kind::Image(picture) => {
                let picture = self.placed(picture);
                h_flex().w_full().child(self.render_picture((index, 0), &picture, vec![picture.clone()], PICTURE_HEIGHT, cx)).into_any_element()
            }
            Kind::Card(card) => self.render_card(index, card, cx),
            Kind::Line(part) => {
                let model = self.model.clone();
                let item = model.read(cx).items(&self.thread).get(owner).cloned_line(*part);
                item.map_or_else(|| div().into_any_element(), |item| self.render_line(index, owner, *part, &item, window, cx))
            }
        }
    }

    /// An image named in a message, with the thread its path belongs to.
    fn placed(&self, picture: &Picture) -> Picture {
        let mut picture = picture.clone();
        if let Source::File { thread, .. } = &mut picture.source
            && thread.is_empty()
        {
            *thread = split(&self.thread).1.to_owned().into();
        }
        picture
    }

    fn render_code_header(&self, index: usize, code: &Rc<Code>, cx: &Ui) -> impl IntoElement + use<> {
        let colors = cx.theme().colors;
        let wraps = code.wrapped(cx);
        let (toggled, copied) = (code.clone(), code.clone());
        let wrap = icon_button(("wrap-code", index), "text-wrap", if wraps { "Disable line wrap" } else { "Wrap lines" }, 12., cx).when(wraps, |button| button.bg(colors.accent).text_color(colors.foreground));
        let name: SharedString = match code.language.as_ref() {
            "output" => "Output".into(),
            "" => "text".into(),
            _ => code.language.clone(),
        };
        let title = match languages::find(&name) {
            Some(language) => div().id(("language", index)).role(Role::Image).aria_label(format!("Language: {name}")).child(language.view()).tooltip(hint(name.to_string())).into_any_element(),
            None => name.into_any_element(),
        };
        h_flex()
            .justify_between()
            .pt(px(6.))
            .pl_3()
            .pr(px(6.))
            .pb(px(12.8))
            .child(div().font_family(cx.theme().mono_font_family.clone()).text_size(cx.theme().mono_font_size * (11. / 13.)).text_color(colors.foreground.opacity(0.72)).child(title))
            .child(
                h_flex()
                    .gap_0p5()
                    .child(wrap.on_click(cx.listener(move |this, _, _, cx| {
                        toggled.wraps.set(Some(!wraps));
                        toggled.scrolled.set(0.);
                        this.remeasure_body_at(index);
                        for (row, data) in this.rows.iter().enumerate() {
                            if matches!(&data.kind, Kind::Code { code, .. } if Rc::ptr_eq(code, &toggled)) {
                                this.list.remeasure_items(row..row + 1);
                            }
                        }
                        cx.notify();
                    })))
                    .child(icon_button(("copy-code", index), "copy", "Copy code", 12., cx).on_click(move |_, _, cx| cx.write_to_clipboard(ClipboardItem::new_string(copied.text.to_string())))),
            )
    }

    /// An image, or what keeps it from being shown. A click opens it large, among `all`.
    fn render_picture(&mut self, id: (usize, usize), picture: &Picture, all: Vec<Picture>, height: f32, cx: &mut Ui) -> AnyElement {
        let colors = cx.theme().colors;
        let muted = colors.muted_foreground;
        let id = ElementId::from((SharedString::from(format!("picture-{}", id.0)), id.1));
        // An image on another host is fetched only when the user asks for it.
        let is_remote = matches!(picture.source, Source::Web(_));
        if !is_remote && !picture.pending {
            images::load(&picture.source, &self.thread.clone(), &self.live.clone(), |this: &mut Self| &mut this.images, self, cx);
        }
        let known = self.images.size(&picture.source).or(picture.size).map(|(width, height)| (width as f32, height as f32));
        let fit = |(wide, high): (f32, f32)| {
            let scale = (height / high.max(1.)).min((theme::CONTENT_WIDTH - 8.) / wide.max(1.)).min(1.);
            (px((wide * scale).max(24.)), px((high * scale).max(24.)))
        };
        let box_size = known.map(fit).unwrap_or((px(height * 1.4), px(height.min(160.))));
        let frame = |text: SharedString, icon_name: &str| {
            h_flex().gap_2().px_3().w(box_size.0).max_w_full().h(box_size.1).justify_center().rounded(px(8.)).border_1().border_color(colors.border).bg(colors.muted).text_sm().text_color(muted).child(icon(icon_name)).child(div().min_w_0().truncate().child(text))
        };
        let source = picture.source.clone();
        match self.images.get(&source) {
            _ if picture.pending => frame("Creating image".into(), "image").into_any_element(),
            Some(Loaded::Ready(image)) => {
                let picture = img(ImageSource::Render(image.clone())).w(box_size.0).max_w_full().h(box_size.1).object_fit(ObjectFit::Contain).rounded(px(8.));
                let name = all[id_index(&id)].name.clone();
                let start = id_index(&id);
                pressable(id, format!("Open image {name}"), cx)
                    .max_w_full()
                    .rounded(px(9.))
                    .child(picture)
                    .tooltip(hint(name.to_string()))
                    .on_click(cx.listener(move |this, _, window, cx| viewer::open(all.clone(), start, this.thread.clone(), this.live.clone(), window, cx)))
                    .into_any_element()
            }
            Some(Loaded::Loading) => frame("Loading image".into(), "image").id(id).role(Role::Image).aria_label("Loading image").into_any_element(),
            Some(Loaded::Failed(reason)) => {
                let reason = reason.clone();
                h_flex()
                    .gap_2()
                    .child(frame("Image unavailable".into(), "image-off").h(px(48.)).w(px(220.)).id(id).role(Role::Image).aria_label(format!("Image unavailable: {}. {reason}", picture.name)).tooltip(hint(format!("{}\n{reason}", picture.name))))
                    .child(Button::new(id_row(&picture.source)).ghost().xsmall().label("Retry").on_click(cx.listener(move |this, _, _, cx| {
                        this.images.forget(&source);
                        if is_remote {
                            images::load(&source, &this.thread.clone(), &this.live.clone(), |this: &mut Self| &mut this.images, this, cx);
                        }
                        cx.notify();
                    })))
                    .into_any_element()
            }
            None => {
                let Source::Web(address) = &picture.source else { return div().into_any_element() };
                let host = address.split("://").nth(1).and_then(|rest| rest.split(['/', '?']).next()).unwrap_or("").to_owned();
                pressable(id, format!("Load image {} from {host}", picture.name), cx)
                    .flex()
                    .items_center()
                    .gap_2()
                    .px_3()
                    .py_1()
                    .border_color(colors.border)
                    .text_sm()
                    .text_color(muted)
                    .child(icon("image"))
                    .child(format!("Load image · {host}"))
                    .tooltip(hint(address.to_string()))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        images::load(&source, &this.thread.clone(), &this.live.clone(), |this: &mut Self| &mut this.images, this, cx);
                        cx.notify();
                    }))
                    .into_any_element()
            }
        }
    }

    fn render_line(&mut self, index: usize, owner: usize, part: Part, item: &Of, window: &mut Window, cx: &mut Ui) -> AnyElement {
        let colors = cx.theme().colors;
        let muted = colors.muted_foreground;
        let words = || h_flex().gap_1().px_1().h(NESTED_LINE).text_sm().text_color(muted);
        let rule = || div().w_full().pt_1().pb_2().border_b_1().border_color(colors.border.opacity(0.6));
        match (part, item) {
            (Part::Author, Of::User(user)) => self.render_author(index, owner, user, cx),
            (Part::Attachments, Of::User(user)) => crate::attachments::sent::view(&user.attachments, &self.thread, &self.attachments, cx),
            (Part::Meta, Of::User(user)) => div().w_full().flex().justify_end().pt_1().child(self.render_actions(index, owner, user, window, cx)).into_any_element(),
            (Part::Meta, Of::Reply { text, meta: Some(meta), .. }) => self.render_meta(index, owner, text.to_string(), meta, false, window, cx),
            (Part::Meta, Of::Meta { text, meta }) => self.render_meta(index, owner, text.to_string(), meta, true, window, cx),
            (_, Of::Plan { text, .. }) => {
                let text = text.to_string();
                h_flex()
                    .justify_between()
                    .pb_2()
                    .child(h_flex().gap_2().text_xs().text_color(muted).child(icon("list-todo")).child("Proposed plan"))
                    .child(icon_button(("copy-plan", index), "copy", "Copy plan", 12., cx).on_click(move |_, _, cx| cx.write_to_clipboard(ClipboardItem::new_string(text.clone()))))
                    .into_any_element()
            }
            (_, Of::Step(step)) => self.render_step(index, owner, step, cx),
            (_, Of::Group { fold, label, icon: name, failed, open, at }) => {
                let state = if *failed { ", tool call failed" } else { "" };
                let line = self.fold_line(("group", index), format!("{label}{state}"), fold, *open, cx);
                line.w_full().child(slot(icon(name).text_color(faded(if *failed { colors.danger } else { muted }, cx)))).child(div().flex_1().min_w_0().truncate().child(on_one_line(label))).children(self.passing_moment(index, owner, *at)).into_any_element()
            }
            (_, Of::Turn { fold, label, open, running, loading, failed }) => {
                let agents = agents(*running);
                let line = self.fold_words(("turn", index), format!("{label}{}", agents.clone().map(|agents| format!(", {agents}")).unwrap_or_default()), fold, *open, cx);
                let line = line.child(label.clone()).child(chevron(*open)).children(agents.map(|agents| div().text_xs().child(agents)));
                let state = match () {
                    _ if *failed && *open => Some(("Couldn’t load work. Click to retry.", colors.danger)),
                    _ if *loading && *open => Some(("Loading work…", muted)),
                    _ => None,
                };
                let line = line.children(state.map(|(text, color)| div().id(("work-state", index)).role(Role::Status).aria_label(text).text_xs().text_color(color).child(text)));
                rule().child(h_flex().child(line)).into_any_element()
            }
            (_, Of::Working { since, compacting, fold, running }) => {
                self.ticks = true;
                let time = time::running(now() - since);
                let label = format!("{} for {time}", if *compacting { "Compacting" } else { "Working" });
                let agents = agents(*running);
                let line = match fold {
                    Some((fold, open)) => self.fold_words(("working", index), label.clone(), fold, *open, cx).child(label).child(chevron(*open)),
                    None => words().id(("working", index)).test_support().role(Role::Status).aria_label(if *compacting { "Compacting" } else { "Working" }).child(label),
                };
                rule().child(h_flex().child(line.children(agents.map(|agents| div().text_xs().child(agents))))).into_any_element()
            }
            (_, Of::Thinking { label, icon: name, fold }) => {
                let text = div().min_w_0().truncate().text_color(look(cx).prose).child(on_one_line(label));
                match fold {
                    Some((fold, open)) => self.fold_line(("thinking", index), format!("{label}, running"), fold, *open, cx).child(slot(icon(name))).child(text).child(chevron(*open)).into_any_element(),
                    None => work_line(div(), false).text_color(muted).id(("thinking", index)).role(Role::Status).aria_label(label.clone()).child(slot(icon(name))).child(text).into_any_element(),
                }
            }
            (_, Of::App { item, label }) => {
                let item = item.clone();
                pressable(("open-app", index), label.clone(), cx).flex().items_center().gap_2().text_sm().child(icon("code")).child(div().truncate().child(label.clone()))
                    .on_click(cx.listener(move |_, _, _, cx| cx.emit(Event::OpenItem(item.clone())))).into_any_element()
            }
            (_, Of::Divider { icon: name_icon, label, detail, failed, thread }) => {
                let color = if *failed { colors.danger } else { muted };
                let text = if detail.is_empty() { label.clone() } else { format!("{label} {detail}").into() };
                let faint = (label.len()..text.len(), HighlightStyle { color: Some(colors.background.blend(color.opacity(0.7))), ..Default::default() });
                let name = format!("{label} {detail}");
                let line = match thread.clone() {
                    Some((thread, action)) => plain(("divider", index), format!("{name}. {action}"), cx).tooltip(hint(action.to_owned())).hover(|line| line.text_color(colors.foreground)).on_click(cx.listener(move |_, _, _, cx| cx.emit(Event::Open(thread.clone())))),
                    None => div().id(("divider", index)).test_support().role(Role::Splitter).aria_label(name).border_1().border_color(transparent_black()),
                };
                let words = div().flex_1().min_w_0().line_height(rems(LINE)).child(StyledText::new(text).with_highlights([faint]));
                line.w_full().flex().gap(px(6.)).p(px(1.)).text_sm().text_color(color).child(slot(icon(if *name_icon == "minimize" && *failed { "circle-alert" } else { name_icon }).text_color(color))).child(words).into_any_element()
            }
            (_, Of::Agent(agent)) => self.render_agent(index, agent, cx),
            (_, Of::MoreAgents { fold, count, open }) => {
                let label = if *open { "Show fewer agents".to_owned() } else { format!("Show {count} more agent{}", if *count == 1 { "" } else { "s" }) };
                self.fold_line(("more-agents", index), label.clone(), fold, *open, cx).pl(px(WORK_INDENT - 1.)).child(label).child(chevron(*open)).into_any_element()
            }
            (_, Of::Created { title, thread }) => {
                let target = thread.clone();
                pressable(("created", index), format!("Open thread {title}"), cx)
                    .flex()
                    .items_center()
                    .gap_2()
                    .px_3()
                    .py_2()
                    .border_color(colors.border)
                    .text_sm()
                    .child(icon("message-circle").text_color(muted))
                    .child(div().min_w_0().truncate().child(on_one_line(title)))
                    .on_click(cx.listener(move |_, _, _, cx| cx.emit(Event::Open(target.clone()))))
                    .into_any_element()
            }
            (_, Of::Problem { label, warning, at, .. }) => {
                h_flex()
                    .id(("problem", index))
                    .role(Role::Alert)
                    .aria_label(label.clone())
                    .items_start()
                    .gap(px(6.))
                    .p(px(2.))
                    .text_sm()
                    .child(slot(icon("circle-alert").text_color(if *warning { rgb(WARNING).into() } else { colors.danger })))
                    .child(div().flex_1().min_w_0().line_height(rems(LINE)).font_weight(FontWeight::MEDIUM).text_color(alarm(*warning, cx)).child(label.clone()))
                    .child(div().flex_none().text_xs().line_height(rems(1.5)).text_color(muted).child(moment(("problem-at", index), *at)))
                    .into_any_element()
            }
            (_, Of::Gap(seam)) => {
                let seam = seam.clone();
                Button::new(("gap", index)).ghost().small().label("Load earlier turns").text_color(muted).on_click(cx.listener(move |this, _, _, cx| this.live.read(cx).load_gap(&this.thread, &seam))).into_any_element()
            }
            _ => {
                let _ = window;
                div().into_any_element()
            }
        }
    }

    /// A line that opens and closes something.
    fn fold_line(&self, id: impl Into<ElementId>, label: String, fold: &Fold, open: bool, cx: &Ui) -> Pressable {
        let fold = fold.clone();
        work_line(plain(id, label, cx), false).hover(|line| line.text_color(cx.theme().foreground)).aria_expanded(open).text_color(cx.theme().muted_foreground).on_click(cx.listener(move |this, _, _, cx| this.toggle(&fold, cx)))
    }

    /// The same without an icon, over the work of a turn.
    fn fold_words(&self, id: impl Into<ElementId>, label: String, fold: &Fold, open: bool, cx: &Ui) -> Pressable {
        self.fold_line(id, label, fold, open, cx).gap_1().px(px(3.)).h(NESTED_LINE)
    }

    /// The time of a line of work, while the pointer is on it.
    fn passing_moment(&self, index: usize, owner: usize, at: i64) -> Option<impl IntoElement + use<>> {
        (at > 0 && self.over == Some(owner)).then(|| div().flex_none().ml_auto().text_xs().child(moment(("line-at", index), at)))
    }

    fn render_step(&self, index: usize, owner: usize, step: &Step, cx: &Ui) -> AnyElement {
        let colors = cx.theme().colors;
        let muted = colors.muted_foreground;
        let is_open = step.body != super::item::Body::Closed;
        let alarming = (step.tone != Tone::Plain).then(|| alarm(step.tone == Tone::Warning, cx));
        let tint = match (step.tone, step.state) {
            (Tone::Danger, _) | (_, State::Failed) => colors.danger,
            (Tone::Warning, _) => rgb(WARNING).into(),
            _ => muted,
        };
        let state = match step.state {
            State::Running => ", running",
            State::Failed if step.tone == Tone::Plain => ", tool call failed",
            _ => "",
        };
        let row = &self.rows[index];
        let label = div().min_w_0().truncate().when_some(alarming, |label, color| label.text_color(color).font_weight(FontWeight::MEDIUM)).when(step.state == State::Running, |label| label.text_color(look(cx).prose)).child(if step.question {
            summary_label(row, 0, cx).into_any_element()
        } else {
            on_one_line(&step.label).into_any_element()
        });
        let name = format!("{}{}{}{state}", row.text, if step.detail.is_empty() { "" } else { ", " }, step.detail);
        let words = [row.text.to_string(), step.detail.to_string(), if step.at > 0 { time::full(step.at) } else { String::new() }].into_iter().filter(|line| !line.is_empty()).collect::<Vec<_>>().join("\n");
        let line = if step.opens {
            self.fold_line(("step", index), name, &step.fold, is_open, cx)
        } else {
            work_line(div().id(("step", index)).test_support().role(Role::ListItem).aria_label(name).border_1().border_color(transparent_black()), false).text_color(muted)
        };
        let line = line
            .when(step.nested, |line| line.h(NESTED_LINE))
            .flex_1()
            .child(slot(icon(step.icon).text_color(faded(tint, cx))))
            .child(label)
            .when(!step.detail.is_empty(), |line| line.child(div().min_w_0().truncate().text_color(if step.question && !is_open { colors.foreground } else { muted.opacity(0.8) }).child(on_one_line(&step.detail))))
            .when_some(self.passing_moment(index, owner, step.at), |line, at| line.child(at))
            .when(step.opens, |line| line.child(h_flex().when(self.over != Some(owner) || step.at == 0, |end| end.ml_auto()).flex_none().size(px(16.)).justify_center().opacity(if is_open || self.over == Some(owner) { 0.7 } else { 0. }).child(chevron(is_open).size(px(12.)))))
            .tooltip(hint(words));
        h_flex()
            .w_full()
            .gap_1()
            .when(step.nested, |row| row.pl(px(16.)))
            .child(line)
            .children(step.diff.clone().map(|item| pressable(("open-diff", index), "Open diff", cx).flex_none().text_xs().child("Open diff").on_click(cx.listener(move |_, _, _, cx| cx.emit(Event::OpenDiff(item.clone()))))))
            .children(step.thread.clone().map(|thread| open_button(("step-thread", index), "Open thread", thread, cx)))
            .into_any_element()
    }

    fn render_agent(&mut self, index: usize, agent: &Agent, cx: &Ui) -> AnyElement {
        let colors = cx.theme().colors;
        let muted = colors.muted_foreground;
        let is_running = agent.state == AgentState::Running;
        self.ticks |= is_running && agent.started.is_some();
        let took = agent.started.and_then(|started| if is_running { Some(now() - started) } else { agent.ended.map(|ended| ended - started) }).map(time::running);
        let (state, color) = match agent.state {
            AgentState::Waiting => ("Waiting", muted),
            AgentState::Running => ("Running", muted),
            AgentState::Idle => ("Idle", muted),
            AgentState::Done => ("Done", colors.success),
            AgentState::Failed => ("Failed", colors.danger),
            AgentState::Stopped => ("Stopped", muted),
        };
        let labels = agent.elsewhere.as_ref().map(|(node, standing)| relations::labels(node, *standing, agent.thread.as_ref().is_some_and(|thread| self.model.read(cx).knows(thread))));
        let place = labels.as_ref().map(|labels| labels.place.clone()).unwrap_or_default();
        let attention = labels.as_ref().and_then(|labels| labels.attention.clone());
        let took = took.filter(|_| attention.is_none());
        let color = if attention.is_some() { crate::theme::warning(cx) } else { color };
        let hints = labels.filter(|_| attention.is_some()).map(|labels| labels.hint);
        let state = attention.as_deref().unwrap_or(state);
        let name = [agent.title.as_ref(), &place, state, agent.detail.as_ref()].into_iter().filter(|part| !part.is_empty()).collect::<Vec<_>>().join(", ");
        let words = [Some(agent.title.to_string()), Some(agent.detail.to_string()), hints].into_iter().flatten().filter(|line| !line.is_empty()).collect::<Vec<_>>().join("\n");
        let line = match agent.thread.clone() {
            Some(thread) => pressable(("agent", index), format!("{name}. Open chat"), cx).on_click(cx.listener(move |_, _, _, cx| cx.emit(Event::Open(thread.clone())))),
            None => div().id(("agent", index)).test_support().role(Role::ListItem).aria_label(name).border_1().border_color(transparent_black()),
        };
        work_line(line, false)
            .w_full()
            .text_color(muted)
            .child(slot(icon("bot")))
            .child(div().flex_none().max_w(relative(0.5)).truncate().text_color(look(cx).prose).child(on_one_line(&agent.title)))
            .when(!place.is_empty(), |line| line.child(div().flex_none().text_xs().child(place)))
            .child(div().flex_1().min_w_0().truncate().text_xs().child(on_one_line(&agent.detail)))
            .child(div().flex_none().text_xs().text_color(color).child(match took {
                Some(took) => format!("{state} · {took}"),
                None => state.to_owned(),
            }))
            .tooltip(hint(words))
            .into_any_element()
    }

    /// Above a message: that it was steered, or did not arrive.
    fn render_delivery(&self, index: usize, label: &'static str, is_wrong: bool, cx: &Ui) -> impl IntoElement + use<> {
        let colors = cx.theme().colors;
        let (steer, rest) = label.split_once(" · ").map_or(if is_wrong { ("", label) } else { (label, "") }, |(steer, rest)| (steer, rest));
        h_flex()
            .id(("delivery", index))
            .role(Role::Status)
            .aria_label(label)
            .mr_1()
            .pb_1()
            .gap_1()
            .text_xs()
            .line_height(rems(0.75))
            .text_color(colors.muted_foreground)
            .when(!steer.is_empty(), |line| line.child(icon("redo-2").size(px(12.))).child(steer))
            .when(!steer.is_empty() && !rest.is_empty(), |line| line.child("·"))
            .when(!rest.is_empty(), |line| line.child(div().when(is_wrong, |rest| rest.text_color(colors.danger)).child(rest)))
    }

    /// A message another agent sent, as one line until it is opened.
    fn render_author(&self, index: usize, owner: usize, user: &User, cx: &Ui) -> AnyElement {
        let colors = cx.theme().colors;
        let muted = colors.muted_foreground;
        let is_open = self.sections[owner].open;
        let author = user.author.clone().unwrap_or_default();
        let preview = user.text.lines().find(|line| !line.trim().is_empty()).unwrap_or("").trim().to_owned();
        let label = match user.from.clone() {
            Some(thread) => plain(("author-thread", index), "Open chat", cx).hover(|label| label.text_color(colors.foreground)).text_color(muted).child(author.clone()).tooltip(hint("Open chat".into())).on_click(cx.listener(move |_, _, _, cx| {
                cx.stop_propagation();
                cx.emit(Event::Open(thread.clone()));
            })).into_any_element(),
            None => div().text_color(muted).child(author.clone()).into_any_element(),
        };
        plain(("author", index), format!("Message from {author}: {preview}"), cx)
            .aria_expanded(is_open)
            .w_full()
            .h(px(36.))
            .flex()
            .items_center()
            .gap(px(6.))
            .px(px(11.))
            .rounded(px(16.))
            .text_sm()
            .child(icon(if author == "Automation" { "calendar-clock" } else { "messages-square" }).size(px(16.)).text_color(muted))
            .child(div().flex_none().child(label))
            .child(div().flex_1().min_w_0().truncate().child(preview))
            .child(chevron(true).text_color(muted))
            .on_click(cx.listener(move |this, _, _, cx| this.unfold(owner, cx)))
            .into_any_element()
    }

    /// Holds the buttons of a message. They keep their room, and show while the pointer is over the
    /// message or the keyboard is among them.
    fn revealed(&self, index: usize, owner: usize, always: bool, window: &mut Window, cx: &mut Ui) -> Stateful<Div> {
        let focus = window.use_keyed_state(("actions", index), cx, |_, cx| cx.focus_handle()).read(cx).clone();
        let shows = always || self.over == Some(owner) || focus.contains_focused(window, cx);
        h_flex().id(("actions", index)).track_focus(&focus).opacity(if shows { 1. } else { 0. }).gap_x_2().min_h(px(24.)).text_xs().text_color(cx.theme().muted_foreground)
    }

    /// The time of a message of the user's, and what can be done with it.
    fn render_actions(&self, index: usize, owner: usize, user: &User, window: &mut Window, cx: &mut Ui) -> Stateful<Div> {
        let (text, message) = (user.text.clone(), user.message.clone());
        let edit = (!self.rewinding && self.rewinds.contains(&message)).then(|| icon_button(("edit-from", index), "pencil", "Edit from here", 12., cx).on_click(cx.listener(move |_, _, _, cx| cx.emit(Event::EditFrom(message.clone())))));
        let copy = icon_button(("copy-message", index), "copy", "Copy message", 12., cx).on_click(move |_, _, cx| cx.write_to_clipboard(ClipboardItem::new_string(text.to_string())));
        self.revealed(index, owner, false, window, cx).justify_end().pr_1().child(moment(("asked-at", index), user.at)).child(h_flex().gap_0p5().children(edit).child(copy))
    }

    fn render_meta(&self, index: usize, owner: usize, text: String, meta: &Meta, always: bool, window: &mut Window, cx: &mut Ui) -> AnyElement {
        let colors = cx.theme().colors;
        let fork = meta.fork.clone().map(|(source, run)| {
            icon_button(("fork", index), "git-fork", "Fork from this response", 12., cx).on_click(cx.listener(move |this, _, window, cx| {
                let thread = this.thread.clone();
                this.live.update(cx, |live, cx| live.fork(window.window_handle(), &thread, &source, &run, cx));
            }))
        });
        let badge = meta.status.clone().map(|status| {
            let mono = cx.theme().mono_font_family.clone();
            div().id(("reply-state", index)).role(Role::Status).aria_label(status.clone()).flex_none().px_1p5().py_0p5().rounded_full().border_1().border_color(colors.border.opacity(0.7)).font_family(mono).text_size(rems(10. / 16.)).line_height(rems(14. / 16.)).text_color(colors.muted_foreground).child(status)
        });
        // Work follows a reply that was cut short, and the badge alone says why.
        let (lasting, badge) = if meta.at > 0 { (None, badge) } else { (badge, None) };
        let buttons = self
            .revealed(index, owner, always, window, cx)
            .children(badge)
            .child(icon_button(("copy-reply", index), "copy", "Copy message", 12., cx).on_click(move |_, _, cx| cx.write_to_clipboard(ClipboardItem::new_string(text.clone()))))
            .children(fork)
            .children(self.reply_button(index, owner, cx))
            .when(meta.at > 0, |line| line.child(moment(("replied-at", index), meta.at)));
        h_flex().gap_2().pt(px(if always { 2. } else { 6. })).children(lasting).child(buttons).into_any_element()
    }

    /// One cell of a row, with its selection and chips painted behind the text.
    fn render_text(&self, index: usize, row: &Rc<Row>, cell: usize, window: &mut Window, cx: &mut Ui) -> AnyElement {
        let look = look(cx);
        let range = row.cells[cell].clone();
        let clip = |span: &Range<usize>| {
            let clipped = span.start.max(range.start)..span.end.min(range.end);
            (clipped.start < clipped.end).then(|| clipped.start - range.start..clipped.end - range.start)
        };
        let text: SharedString = if row.cells.len() == 1 { row.text.clone() } else { row.text[range.clone()].to_owned().into() };
        let mut mono = Vec::new();
        let mut code_block = None;
        let highlights: Vec<_> = match &row.kind {
            Kind::Code { code, start, .. } => {
                code_block = Some(code.clone());
                if let Some(colors) = code.ask(cx) {
                    let code = code.clone();
                    cx.spawn(async move |this, cx| {
                        code.set_colors(colors.await);
                        this.update(cx, |_, cx| cx.notify())
                    })
                    .detach_and_log_err(cx);
                }
                code.colors(*start..start + row.text.len())
            }
            _ => row
                .spans
                .iter()
                .filter_map(|(span, style)| {
                    let local = clip(span)?;
                    if style.code {
                        mono.push((local.clone(), cx.theme().mono_font_family.clone()));
                    }
                    Some((local, highlight(style, self.is_hovered(index, span, row), &look)))
                })
                .collect(),
        };
        let chips = row.spans.iter().filter(|(_, style)| style.code || style.chip).filter_map(|(span, _)| clip(span)).collect();
        let links: Vec<_> = row.links.iter().enumerate().filter(|(_, (span, _))| clip(span).is_some()).collect();
        let icons = links.iter().filter_map(|(_, (span, url))| {
            let at = clip(span)?.start;
            if !text[at..].starts_with(crate::markdown::CHIP_SPACE) {
                return None;
            }
            let icon = match crate::markdown::target(url) {
                crate::markdown::Target::Thread(_) => IconName::MessageCircle,
                crate::markdown::Target::Chip if url.contains("/folder/") => IconName::Folder,
                crate::markdown::Target::Chip if url.contains("/skill/") => IconName::CodeXml,
                crate::markdown::Target::Chip if url.contains("/thread/") => IconName::MessageCircle,
                _ => IconName::File,
            };
            Some((at, icon))
        }).collect();
        let mut focused = None;
        let targets: Vec<_> = links
            .into_iter()
            .filter(|(_, (_, url))| !matches!(crate::markdown::target(url), crate::markdown::Target::Chip | crate::markdown::Target::Unknown))
            .map(|(link, (span, _))| {
                // The text is one element, so each link gets an empty one to hold focus and its name.
                let id = ElementId::from((SharedString::from(format!("link-{index}")), link));
                let focus = window.use_keyed_state(id.clone(), cx, |_, cx| cx.focus_handle()).read(cx).clone();
                let place = (index, span.start);
                if focus.is_focused(window) && window.last_input_was_keyboard() {
                    focused = clip(span);
                }
                div().id(id).test_support().absolute().size_0().role(Role::Link).aria_label(row.text[span.clone()].trim_start().to_owned()).track_focus(&focus.tab_stop(true)).on_click(cx.listener(move |this, _, window, cx| {
                    // A click with the mouse is answered where the text is.
                    if window.last_input_was_keyboard() {
                        let at = this.point_of(place).unwrap_or_default() + point(px(0.), window.rem_size() * LINE);
                        this.follow_link(place, at, window, cx);
                    }
                }))
            })
            .collect();
        let cell = Cell {
            text: StyledText::new(text).with_highlights(highlights).with_font_family_overrides(mono),
            row: index,
            start: range.start,
            drawn: self.drawn.clone(),
            look,
            ring: cx.theme().ring,
            chips,
            icons,
            marks: self.find.as_ref().map_or(vec![], |find| find.marks(index, row).into_iter().filter_map(|(span, current)| Some((clip(&span)?, current))).collect()),
            selected: self.selection.and_then(|selection| selection.within(index, &row.text)).and_then(|span| clip(&span)),
            focused,
            formulas: row.formulas.iter().filter_map(|(span, formula)| Some((clip(span)?, formula.clone()))).collect(),
            code: code_block,
        };
        if targets.is_empty() { cell.into_any_element() } else { div().relative().w_full().min_w_0().children(targets).child(cell).into_any_element() }
    }

    fn is_hovered(&self, index: usize, span: &Range<usize>, row: &Row) -> bool {
        let Some((_, at)) = self.hovered.filter(|(row, _)| *row == index) else { return false };
        row.links.iter().any(|(link, _)| link.start == at && link.start <= span.start && span.end <= link.end)
    }

    /// A bubble is drawn as separate rows, so they need one width: the widest row's.
    pub(super) fn bubble_width(&mut self, owner: usize, window: &mut Window, cx: &App) -> Pixels {
        if let Some(width) = self.sections[owner].bubble {
            return width;
        }
        let mut widest = px(0.);
        for row in &self.sections[owner].rows {
            if matches!(row.kind, Kind::Line(_)) {
                continue;
            }
            let (text, room) = match &row.kind { Kind::Card(card) => (card.widest(), 22.), Kind::Code { .. } => (row.text.clone(), 32.), _ => (row.text.clone(), 0.) };
            if text.len() > 400 || !matches!(row.kind, Kind::Code { .. } | Kind::Text | Kind::Heading(_) | Kind::Card(_)) {
                widest = px(theme::CONTENT_WIDTH);
                break;
            }
            let mono = cx.theme().mono_font_family.clone();
            let code = matches!(row.kind, Kind::Code { .. });
            let mut style = window.text_style();
            style.font_size = if code { cx.theme().mono_font_size.into() } else { rems(14. / 16.).into() };
            if code {
                style.font_family = mono.clone();
            }
            if let Kind::Heading(_) = row.kind {
                style.font_size = rems(20. / 16.).into();
                style.font_weight = FontWeight::SEMIBOLD;
            }
            let size = style.font_size.to_pixels(window.rem_size());
            let mut runs = Vec::new();
            let mut at = 0;
            for (span, look) in &row.spans {
                let mut styled = style.clone();
                if look.code {
                    styled.font_family = mono.clone();
                }
                if look.bold {
                    styled.font_weight = FontWeight::BOLD;
                }
                runs.extend([style.to_run(span.start - at), styled.to_run(span.len())]);
                at = span.end;
            }
            runs.push(style.to_run(text.len() - at));
            runs.retain(|run| run.len > 0);
            let extra = window.rem_size() * (row.containers.iter().map(shift).sum::<f32>() / 16.) + px(room);
            if let Ok(lines) = window.text_system().shape_text(text, size, &runs, None, None) {
                widest = lines.iter().fold(widest, |widest, line| widest.max(line.width() + extra));
            }
        }
        let width = (widest + window.rem_size() * 1.5 + px(1.)).ceil();
        self.sections[owner].bubble = Some(width);
        width
    }

    /// Over the rows rather than among them, so it moves nothing when it comes and goes.
    pub(super) fn render_history(&self, following: bool, cx: &mut Ui) -> Option<Div> {
        let details = self.model.read(cx).details(&self.thread)?;
        let fits = self.list.max_offset_for_scrollbar().y == px(0.);
        let at_start = self.list.logical_scroll_top().item_ix == 0;
        let shows = details.loading_earlier || details.history_error.is_some() || details.has_earlier && at_start && (fits || !following);
        let label = match &details.history_error {
            _ if !shows => return None,
            _ if details.loading_earlier => "Loading earlier turns…".to_owned(),
            Some(error) => format!("{error} Retry"),
            None => "Load earlier turns".to_owned(),
        };
        let button = Button::new("earlier").outline().small().label(label).rounded(px(99.)).bg(cx.theme().colors.popover).disabled(details.loading_earlier);
        Some(h_flex().absolute().top_3().left_0().right_0().justify_center().child(button.on_click(cx.listener(|this, _, _, cx| this.live.read(cx).load_earlier(&this.thread)))))
    }

    /// The way back to the end while the reader is elsewhere.
    pub(super) fn render_to_end(&self, cx: &mut Ui) -> impl IntoElement + use<> {
        let colors = cx.theme().colors;
        let queued = self.model.read(cx).details(&self.thread).map_or(0, |details| details.queue.len());
        let button = plain("to-end", "Scroll to end", cx)
            .flex()
            .items_center()
            .gap_1p5()
            .h(px(24.))
            .px(px(7.))
            .rounded_full()
            .border_color(colors.border.opacity(0.6))
            .bg(colors.popover)
            .shadow_sm()
            .text_xs()
            .font_weight(FontWeight::MEDIUM)
            .hover(|this| this.border_color(colors.border))
            .child(icon("chevron-down").size(px(14.)).text_color(colors.muted_foreground))
            .child("Scroll to end")
            .when(queued > 0, |this| this.child(div().text_color(colors.muted_foreground).child(format!("· {queued} queued"))));
        div().absolute().bottom_0().left_0().right_0().pr(self.side).flex().justify_center().child(button.on_click(cx.listener(|this, _, _, cx| this.follow(cx))))
    }
}

/// What a line shows, without the parts that can be long: opened output and the text of messages.
trait Lines {
    fn cloned_line(self, part: Part) -> Option<Of>;
}

impl Lines for Option<&Item> {
    fn cloned_line(self, _: Part) -> Option<Of> {
        Some(match &self?.kind {
            Of::Step(step) => {
                let body = if step.body == super::item::Body::Closed { super::item::Body::Closed } else { super::item::Body::Loading };
                Of::Step(Step { diff: step.diff.clone(), fold: step.fold.clone(), label: step.label.clone(), detail: step.detail.clone(), thread: step.thread.clone(), origin: step.origin.clone(), body, ..*step })
            }
            kind => kind.clone(),
        })
    }
}

fn row_part(row: &Row) -> Option<Part> {
    if let Kind::Line(part) = row.kind { Some(part) } else { None }
}

fn id_index(id: &ElementId) -> usize {
    if let ElementId::NamedInteger(_, index) = id { *index as usize } else { 0 }
}

fn id_row(source: &Source) -> SharedString {
    format!("retry-{source:?}").into()
}

fn open_button(id: (&'static str, usize), label: &'static str, thread: SharedString, cx: &Ui) -> Pressable {
    pressable(id, label, cx).flex_none().px_2().text_xs().text_color(cx.theme().muted_foreground).child(label).on_click(cx.listener(move |_, _, _, cx| cx.emit(Event::Open(thread.clone()))))
}

fn moment(id: impl Into<ElementId>, at: i64) -> impl IntoElement {
    let text = time::short(at);
    div().id(id).role(Role::Time).aria_label(text.clone()).child(text).tooltip(hint(time::full(at)))
}

fn agents(running: usize) -> Option<String> {
    (running > 0).then(|| format!("{running} active agent{}", if running == 1 { "" } else { "s" }))
}

pub(super) fn chevron(open: bool) -> Icon {
    Icon::new(if open { IconName::ChevronDown } else { IconName::ChevronRight }).size(px(14.)).flex_none()
}

fn highlight(style: &Style, hovered: bool, look: &Look) -> HighlightStyle {
    HighlightStyle {
        font_weight: style.bold.then_some(FontWeight::BOLD),
        font_style: style.italic.then_some(FontStyle::Italic),
        strikethrough: style.strike.then(|| StrikethroughStyle { thickness: px(1.), color: None }),
        color: (style.link && !style.chip).then_some(look.link),
        underline: hovered.then(|| UnderlineStyle { thickness: px(1.), color: Some(if style.chip { look.prose } else { look.link }), wavy: false }),
        ..Default::default()
    }
}

fn checkbox(done: bool, cx: &App) -> impl IntoElement {
    let colors = cx.theme().colors;
    let square = h_flex().size(px(13.)).justify_center().rounded(px(3.)).border_1();
    if done {
        square.border_color(colors.primary).bg(colors.primary).child(Icon::new(IconName::Check).size(px(10.)).text_color(colors.primary_foreground))
    } else {
        square.border_color(colors.muted_foreground)
    }
}
