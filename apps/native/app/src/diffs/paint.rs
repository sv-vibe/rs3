//! Draws the rows of a diff.
use super::{
    colors::{Palette, overlay},
    rows::{Row, shown, to_shown},
    view::{Clear, CommentOnLines, DiffView, Drawn, Event, ExtendDown, ExtendUp, Find, FindNext, FindPrevious, GAP, HEADER, LINE, LineDown, LineUp, Load, PageDown, PageUp, Reveal, ShiftLeft, ShiftRight, Side, ToEnd, ToStart},
};
use crate::theme::look;
use gpui_kit::{
    assets::IconName,
    component::{
        ActiveTheme as _, Disableable as _, Icon, Sizable as _,
        button::{Button, ButtonVariants as _},
        h_flex,
        input::{Input, Textarea},
        scroll::Scrollbar,
        v_flex,
    },
    prelude::FluentBuilder as _,
    *,
};
use rs3_core::diff::{Change, Kind};

const TEXT: f32 = 13.;

/// `+12 −3`, or nothing.
pub fn counts(added: usize, removed: usize, palette: &Palette) -> Div {
    h_flex()
        .flex_none()
        .gap_1()
        .text_size(px(11.))
        .font_weight(FontWeight::MEDIUM)
        .when(added > 0 || removed == 0, |counts| counts.child(div().text_color(palette.added_text).child(format!("+{}", grouped(added)))))
        .when(removed > 0 || added == 0, |counts| counts.child(div().text_color(palette.removed_text).child(format!("-{}", grouped(removed)))))
}

pub fn grouped(number: usize) -> String {
    let digits = number.to_string();
    let mut out = String::new();
    for (index, digit) in digits.chars().enumerate() {
        if index > 0 && (digits.len() - index) % 3 == 0 {
            out.push(',');
        }
        out.push(digit);
    }
    out
}

/// A change in one letter, as Git writes it, with its word and colour.
pub fn status(change: Change, palette: &Palette, cx: &App) -> (&'static str, &'static str, Hsla) {
    match change {
        Change::Added => ("A", "Added", palette.added_text),
        Change::Deleted => ("D", "Deleted", palette.removed_text),
        Change::Modified => ("M", "Modified", cx.theme().link),
        Change::Renamed | Change::RenamedAndModified => ("R", "Renamed", cx.theme().link),
    }
}

impl DiffView {
    fn gutter(&self) -> Pixels {
        self.advance * self.digits as f32 + px(26.)
    }

    fn render_row(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let Some((file, at)) = self.at(index) else { return Empty.into_any_element() };
        let row = self.files[file].rows[at].clone();
        match row {
            Row::Header => self.render_header(file, false, cx).into_any_element(),
            Row::Line(line) => self.render_line(index, file, &[(Side::Both, Some(line))], window, cx),
            Row::Pair(old, new) => self.render_line(index, file, &[(Side::Old, old), (Side::New, new)], window, cx),
            Row::Gap { at, hidden, up, down } => self.render_gap(index, file, at, hidden, up, down, cx),
            Row::Notice(text) => div().id(("notice", index)).role(Role::Note).aria_label(text.clone()).px_3().py_2().text_xs().text_color(cx.theme().muted_foreground).child(text).into_any_element(),
            Row::Image => self.render_image(file, cx),
            Row::Comment(at) => match &self.review {
                Some(review) => (review.draw)(&review.notes[at].key, window, cx),
                None => self.render_comment(index, at, cx),
            },
            Row::Draft => self.render_draft(cx),
            Row::End => div().h(px(8.)).into_any_element(),
        }
    }

    fn render_header(&self, file: usize, is_pinned: bool, cx: &mut Context<Self>) -> Stateful<Div> {
        let colors = cx.theme().colors;
        let palette = Palette::new(self.options.is_colorblind, cx);
        let shown = &self.files[file];
        let (path, key) = (SharedString::from(shown.path().to_owned()), shown.file.key.clone());
        let is_folded = !shown.is_open();
        let is_waiting = shown.file.load == Load::Waiting && !shown.folded;
        let id = |name: &'static str| ElementId::from((SharedString::from(format!("{name}{}", if is_pinned { "-pinned" } else { "" })), file));
        let muted = |icon: IconName| Icon::new(icon).size(px(14.)).text_color(colors.muted_foreground);
        let (letter, word, color) = status(shown.file.diff.change, &palette, cx);
        let name = match &shown.file.diff.previous_path {
            Some(previous) => format!("{previous} → {path}").into(),
            None => path.clone(),
        };
        let (added, removed) = shown.file.counts;
        let label = format!("{word}: {name}, {added} added, {removed} removed");
        let (opened, copied, retried) = (key.clone(), path.clone(), key);
        h_flex()
            .id(id("file"))
            .role(Role::Heading)
            .aria_level(2)
            .aria_label(label)
            .w_full()
            .h(px(HEADER))
            .gap(px(6.))
            .pl(px(6.))
            .pr_3()
            .bg(colors.background)
            .border_b_1()
            .border_color(colors.border)
            .text_xs()
            .cursor_pointer()
            .hover(|header| header.bg(colors.accent))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_click(cx.listener(move |this, _, _, cx| this.toggle_fold(file, cx)))
            .child(
                Button::new(id("fold"))
                    .ghost()
                    .xsmall()
                    .icon(muted(if is_folded { IconName::ChevronRight } else { IconName::ChevronDown }))
                    .accessibility_label(format!("{} {path}", if is_folded { "Expand" } else { "Collapse" }))
                    .tooltip(if is_folded { "Expand diff" } else { "Collapse diff" })
                    .on_click(cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        this.toggle_fold(file, cx);
                    })),
            )
            .when_some(self.review.as_ref().and_then(|review| review.viewed.as_ref().map(|paths| (paths.contains(path.as_ref()), review.toggle.clone()))), |row, (viewed, toggle)| {
                let file = path.to_string();
                row.child(Button::new(id("viewed")).xsmall().ghost().label(if viewed { "Viewed" } else { "Mark viewed" }).on_click(move |_, _, cx| {
                    cx.stop_propagation();
                    toggle(file.clone(), !viewed, cx);
                }))
            })
            .child(div().id(id("status")).flex_none().w(px(12.)).font_weight(FontWeight::SEMIBOLD).text_color(color).child(letter))
            .child(
                div()
                    .id(id("open"))
                    .role(Role::Link)
                    .aria_label(format!("Open {path}"))
                    .min_w_0()
                    .truncate()
                    .font_weight(FontWeight::MEDIUM)
                    .hover(|name| name.underline())
                    .on_click(cx.listener(move |_, _, _, cx| {
                        cx.stop_propagation();
                        cx.emit(Event::Open(opened.clone()));
                    }))
                    .child(name),
            )
            .child(
                Button::new(id("copy"))
                    .ghost()
                    .xsmall()
                    .icon(muted(IconName::Copy).size(px(12.)))
                    .accessibility_label(format!("Copy path of {path}"))
                    .tooltip("Copy path")
                    .on_click(move |_, _, cx| {
                        cx.stop_propagation();
                        cx.write_to_clipboard(ClipboardItem::new_string(copied.to_string()));
                    }),
            )
            .when(shown.file.load == Load::Failed, |header| {
                header.child(Button::new(id("retry")).ghost().xsmall().icon(muted(IconName::RefreshCw).size(px(12.))).accessibility_label("Retry loading diff").tooltip("Retry loading diff").on_click(cx.listener(move |_, _, _, cx| {
                    cx.stop_propagation();
                    cx.emit(Event::Retry(retried.clone()));
                })))
            })
            .when(shown.file.load == Load::Cut, |header| {
                header.child(Button::new(id("cut")).ghost().xsmall().icon(muted(IconName::Info).size(px(12.))).accessibility_label("Partial diff preview").tooltip("This file is too large to show in full. Counts include all changes."))
            })
            .child(div().flex_1())
            .when(is_waiting, |header| header.child(div().flex_none().text_color(colors.muted_foreground).child("Loading…")))
            .when(added + removed > 0, |header| header.child(counts(added, removed, &palette)))
    }

    #[allow(clippy::too_many_arguments)]
    fn render_gap(&self, index: usize, file: usize, gap: usize, hidden: Option<usize>, up: bool, down: bool, cx: &mut Context<Self>) -> AnyElement {
        let palette = Palette::new(self.options.is_colorblind, cx);
        let muted = cx.theme().muted_foreground;
        let can_expand = self.files[file].file.can_expand || self.files[file].contents.is_some();
        let text: SharedString = match hidden {
            Some(1) => "1 unmodified line".into(),
            Some(count) => format!("{} unmodified lines", grouped(count)).into(),
            None => "Show the lines below".into(),
        };
        let step = |name: &'static str, icon: IconName, label: &'static str, reveal: Reveal| {
            Button::new((name, index)).ghost().xsmall().icon(Icon::new(icon).size(px(12.)).text_color(muted)).accessibility_label(label).tooltip(label).on_click(cx.listener(move |this, _, _, cx| this.reveal_gap(file, gap, reveal, cx)))
        };
        let is_long = hidden.is_none_or(|hidden| hidden > super::rows::STEP);
        h_flex()
            .id(("gap", index))
            .h(px(GAP))
            .w_full()
            .bg(palette.gap)
            .text_size(px(11.))
            .text_color(muted)
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(
                h_flex()
                    .w(self.gutter())
                    .flex_none()
                    .justify_center()
                    // Up reveals what stands right above the next lines, down what follows the last ones.
                    .when(can_expand && is_long && up, |steps| steps.child(step("gap-down", IconName::ArrowDown, "Show more lines below", Reveal::Top)))
                    .when(can_expand && is_long && down, |steps| steps.child(step("gap-up", IconName::ArrowUp, "Show more lines above", Reveal::Bottom))),
            )
            .child(match can_expand {
                true => Button::new(("gap-all", index)).link().xsmall().label(text).text_color(muted).tooltip("Show all of them").on_click(cx.listener(move |this, _, _, cx| this.reveal_gap(file, gap, Reveal::All, cx))).into_any_element(),
                false => div().px_2().child(text).into_any_element(),
            })
            .into_any_element()
    }

    fn render_line(&mut self, index: usize, file: usize, sides: &[(Side, Option<usize>)], window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        self.ask_colors(file, cx);
        let is_split = sides.len() == 2;
        let cells: Vec<AnyElement> = sides.iter().map(|(side, line)| self.render_cell(index, file, *side, *line, window, cx)).collect();
        h_flex().id(("line", index)).w_full().min_h(px(LINE)).items_stretch().when(is_split, |row| row.gap(px(1.))).children(cells).into_any_element()
    }

    fn render_cell(&self, index: usize, file: usize, side: Side, line: Option<usize>, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let palette = Palette::new(self.options.is_colorblind, cx);
        let colors = cx.theme().colors;
        let drawn = self.drawn.clone();
        let half = side != Side::Both;
        let base = div().flex().min_w_0().when(half, |cell| cell.w(relative(0.5))).when(!half, |cell| cell.w_full());
        let record = move |layout: Option<TextLayout>| {
            canvas(move |bounds, _, _| drop(drawn.borrow_mut().insert((index, side), Drawn { layout, bounds })), |_, _, _, _| ()).absolute().inset_0()
        };
        let Some(line) = line else {
            return base.child(div().relative().size_full().bg(palette.blank).child(record(None))).into_any_element();
        };
        let shown_file = &self.files[file];
        let excerpt = self.excerpt(file, line);
        let number = if side == Side::Old { excerpt.old } else { excerpt.new.or(excerpt.old) };
        let (row_color, number_color, bar, word_color) = match excerpt.kind {
            Kind::Added => (palette.added_row, palette.added_number, Some(palette.added), palette.added_word),
            Kind::Removed => (palette.removed_row, palette.removed_number, Some(palette.removed), palette.removed_word),
            Kind::Context => (colors.background, colors.background, None, transparent_black()),
        };
        let picked = self.picked.filter(|picked| picked.file == file).map(|picked| picked.lines());
        let is_picked = picked.as_ref().is_some_and(|lines| lines.contains(&line));
        let ends_pick = picked.is_some_and(|lines| lines.end == line + 1);

        let text = excerpt.text.as_str();
        let (code, code_end) = shown(text);
        let mut layers = Vec::new();
        let coloured = shown_file.colors.as_ref();
        if let Some(found) = coloured {
            layers.extend(found.words[line].iter().map(|range| (range.clone(), word_color)));
        }
        if self.finder.is_open {
            layers.extend(self.hits_in(file, line).map(|(range, is_current)| (to_shown(text, range.start)..to_shown(text, range.end), if is_current { palette.active_hit } else { palette.hit })));
        }
        let selected = self.selection.filter(|(own, _)| *own == side).and_then(|(_, selection)| {
            let range = selection.range()?;
            (range.0.0..=range.1.0).contains(&index).then(|| selection.within(index, text)).map(|part| (part, range.1.0 > index))
        });
        let mut blank_selected = false;
        match &selected {
            Some((Some(range), _)) => {
                let end = if range.end == text.len() { code.len() } else { to_shown(text, range.end) };
                layers.push((to_shown(text, range.start)..end, look(cx).selection));
            }
            Some((None, goes_on)) => blank_selected = *goes_on && text.is_empty(),
            None => {}
        }
        let mut spans = overlay(coloured.map_or(&vec![], |found| &found.code[line]), &layers, code.len());
        if code_end < code.len() {
            spans.retain(|(range, _)| range.end <= code_end);
            spans.push((code_end..code.len(), HighlightStyle { color: Some(colors.muted_foreground), font_style: Some(FontStyle::Italic), ..Default::default() }));
        }
        let styled = StyledText::new(code).with_highlights(spans);
        let layout = styled.layout().clone();
        let word = match excerpt.kind {
            Kind::Added => "Added ",
            Kind::Removed => "Removed ",
            Kind::Context => "",
        };
        let is_read_aloud = window.is_a11y_active();
        let group = SharedString::from(format!("line-{index}-{}", side as u8));
        let plus = Button::new(("comment", index * 3 + side as usize))
            .primary()
            .xsmall()
            .icon(Icon::new(IconName::Plus).size(px(12.)))
            .size(px(18.))
            .p_0()
            .tab_stop(false)
            .accessibility_label(format!("Comment on line {}", number.unwrap_or(0)))
            .on_click(cx.listener(move |this, _, window, cx| this.start_comment(file, line, window, cx)));
        base.id(("cell", index * 3 + side as usize))
            .when(is_read_aloud, |cell| cell.role(Role::ListItem).aria_label(format!("{word}line {}: {text}", number.unwrap_or(0))))
            .group(group.clone())
            .relative()
            .child(
                div()
                    .id(("number", index * 3 + side as usize))
                    .relative()
                    .flex_none()
                    .w(self.gutter())
                    .pr(px(8.))
                    .bg(number_color)
                    .when(is_picked, |gutter| gutter.bg(palette.picked))
                    .text_right()
                    .font_family(cx.theme().mono_font_family.clone())
                    .text_size(px(12.))
                    .line_height(px(LINE))
                    .text_color(if is_picked || bar.is_some() { colors.foreground } else { palette.number })
                    .cursor_pointer()
                    .on_mouse_down(MouseButton::Left, cx.listener(move |this, event, window, cx| this.press_number(file, line, event, window, cx)))
                    .children(bar.map(|bar| div().absolute().left_0().top_0().bottom_0().w(px(4.)).bg(bar)))
                    .child(number.unwrap_or(0).to_string()),
            )
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_w_0()
                    .overflow_hidden()
                    .bg(row_color)
                    .when(is_picked, |cell| cell.child(div().absolute().inset_0().bg(palette.picked)))
                    .cursor(CursorStyle::IBeam)
                    .child(record(Some(layout)))
                    .child(
                        div()
                            .relative()
                            .pl(px(12.))
                            .font_family(cx.theme().mono_font_family.clone())
                            .text_size(px(TEXT))
                            .line_height(px(LINE))
                            .map(|code| if self.options.wrap { code.pr_2().w_full() } else { code.whitespace_nowrap().ml(-self.shift) })
                            .when(blank_selected, |code| code.child(div().absolute().top_0().h(px(LINE)).w(px(6.)).bg(look(cx).selection)))
                            .min_h(px(LINE))
                            .child(styled),
                    ),
            )
            // On the gutter's edge, and above both parts of the line.
            .when(self.draft.is_none() && self.review.as_ref().is_none_or(|review| review.can_comment), |cell| {
                cell.child(
                    div()
                        .absolute()
                        .left(self.gutter() - px(9.))
                        .top(px(1.))
                        .when(!ends_pick, |button| button.invisible().group_hover(group, |button| button.visible()))
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .child(plus),
                )
            })
            .into_any_element()
    }

    fn render_image(&mut self, file: usize, cx: &mut Context<Self>) -> AnyElement {
        let shown = &mut self.files[file];
        if !std::mem::replace(&mut shown.asked_image, true) {
            let key = shown.file.key.clone();
            let view = cx.entity();
            cx.defer(move |cx| view.update(cx, |_, cx| cx.emit(Event::Image(key))));
        }
        let shown = &self.files[file];
        let muted = cx.theme().muted_foreground;
        let words = |text: &'static str| div().text_xs().text_color(muted).child(text).into_any_element();
        let picture = match &shown.image {
            Some(Some(image)) => img(image.clone()).max_w_full().max_h(px(480.)).object_fit(ObjectFit::ScaleDown).into_any_element(),
            Some(None) => words("The image could not be loaded."),
            None => words("Loading image…"),
        };
        div().id(("image", file)).role(Role::Image).aria_label(shown.path().to_owned()).w_full().flex().justify_center().p_3().child(picture).into_any_element()
    }

    fn render_comment(&self, index: usize, at: usize, cx: &mut Context<Self>) -> AnyElement {
        let Some(comment) = self.comments.get(at) else { return Empty.into_any_element() };
        let colors = cx.theme().colors;
        let id = SharedString::from(comment.context_id.clone());
        let group = SharedString::from(format!("comment-{index}"));
        h_flex()
            .id(("comment-card", index))
            .role(Role::Note)
            .aria_label(format!("Comment on {}: {}", comment.range_label, comment.text))
            .group(group.clone())
            .relative()
            .w_full()
            .items_start()
            .gap(px(10.))
            .px_3()
            .py(px(10.))
            .border_l_2()
            .border_color(colors.primary.opacity(0.55))
            .bg(colors.primary.opacity(0.06))
            .text_sm()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(Icon::new(IconName::MessageCircle).size(px(14.)).mt(px(3.)).text_color(colors.primary.opacity(0.8)))
            .child(div().flex_1().min_w_0().line_height(px(20.)).child(comment.text.clone()))
            .child(Button::new(("delete-comment", index)).ghost().xsmall().icon(Icon::new(IconName::Trash).size(px(12.)).text_color(colors.muted_foreground)).accessibility_label("Delete comment").tooltip("Delete comment").on_click(cx.listener(move |_, _, _, cx| cx.emit(Event::RemoveComment(id.clone())))))
            .into_any_element()
    }

    fn render_draft(&self, cx: &mut Context<Self>) -> AnyElement {
        let Some(draft) = &self.draft else { return Empty.into_any_element() };
        let colors = cx.theme().colors;
        let is_empty = draft.input.read(cx).value().trim().is_empty();
        let label = self.files.iter().find(|shown| shown.file.key == draft.key).map(|shown| rs3_core::diff::range_label(&shown.lines.all[draft.lines.clone()])).unwrap_or_default();
        let shortcut = if cfg!(target_os = "macos") { "⌘ + Enter to send" } else { "Ctrl + Enter to send" };
        v_flex()
            .id("draft-comment")
            .test_support()
            .role(Role::Form)
            .aria_label(format!("Comment on lines {label}"))
            .w_full()
            .px_3()
            .py_2()
            .gap(px(6.))
            .bg(colors.background)
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .capture_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                if event.keystroke.key == "escape" {
                    cx.stop_propagation();
                    this.cancel_comment(window, cx);
                }
            }))
            .child(Textarea::new(&draft.input).aria_label(format!("Comment on lines {label}")))
            .child(
                h_flex()
                    .gap_1()
                    .flex_wrap()
                    .when(self.code_width > px(290.), |row| row.child(div().flex_1().text_size(px(10.)).text_color(colors.muted_foreground).child(shortcut)))
                    .child(Button::new("cancel-comment").ghost().xsmall().label("Cancel").on_click(cx.listener(|this, _, window, cx| this.cancel_comment(window, cx))))
                    .child(Button::new("quote").outline().xsmall().icon(Icon::new(IconName::Quote).size(px(12.))).label("Quote").on_click(cx.listener(|this, _, window, cx| this.submit(true, window, cx))))
                    .child(Button::new("send-comment").primary().xsmall().label("Comment").disabled(is_empty).on_click(cx.listener(|this, _, window, cx| this.submit(false, window, cx)))),
            )
            .into_any_element()
    }

    fn render_finder(&self, cx: &mut Context<Self>) -> Option<impl IntoElement> {
        if !self.finder.is_open {
            return None;
        }
        let colors = cx.theme().colors;
        let count = self.finder.hits.len();
        let has_words = !self.finder.input.read(cx).value().is_empty();
        let found: SharedString = match count {
            0 if has_words => "No results".into(),
            0 => "".into(),
            _ => format!("{} of {}", grouped(self.finder.at + 1), grouped(count)).into(),
        };
        let button = |id: &'static str, icon: IconName, label: &'static str| Button::new(id).ghost().xsmall().icon(Icon::new(icon).size(px(14.))).accessibility_label(label).tooltip(label);
        Some(
            h_flex()
                .id("find-in-diff")
                .role(Role::Search)
                .aria_label("Find in diff")
                .flex_none()
                .gap_1()
                .px_2()
                .py_1()
                .border_b_1()
                .border_color(colors.border)
                .child(div().flex_1().min_w_0().child(Input::new(&self.finder.input).small().aria_label("Find in diff")))
                .child(div().id("hits").role(Role::Status).aria_label(found.clone()).flex_none().px_1().text_xs().text_color(colors.muted_foreground).child(found))
                .child(button("previous-hit", IconName::ChevronUp, "Previous match").disabled(count == 0).on_click(cx.listener(|this, _, _, cx| this.next_hit(-1, cx))))
                .child(button("next-hit", IconName::ChevronDown, "Next match").disabled(count == 0).on_click(cx.listener(|this, _, _, cx| this.next_hit(1, cx))))
                .child(button("close-find", IconName::Close, "Close find").on_click(cx.listener(|this, _, window, cx| this.clear(&Clear, window, cx)))),
        )
    }

    /// The header of the file at the top of the viewport stays there; the next one pushes it out.
    fn render_pinned(&self, cx: &mut Context<Self>) -> Option<impl IntoElement> {
        let top = self.list.logical_scroll_top();
        let (file, row) = self.at(top.item_ix)?;
        if row == 0 && top.offset_in_item <= px(0.) || !self.files[file].is_open() {
            return None;
        }
        let next = self.list.bounds_for_item(self.start_of(file + 1)).map_or(px(HEADER), |next| next.top() - self.list.viewport_bounds().top());
        Some(div().absolute().left_0().right_0().top((next - px(HEADER)).min(px(0.))).child(self.render_header(file, true, cx)))
    }
}

impl Render for DiffView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.drawn.borrow_mut().clear();
        let font = cx.text_system().resolve_font(&font(cx.theme().mono_font_family.clone()));
        self.advance = cx.text_system().ch_advance(font, px(TEXT)).unwrap_or(px(8.));
        let width = self.list.viewport_bounds().size.width;
        self.code_width = (if self.options.split { width / 2. } else { width } - self.gutter()).max(px(1.));
        self.shift = self.shift.min(self.furthest_shift());
        let was = width;
        cx.defer_in(window, move |this, _, cx| {
            if this.list.viewport_bounds().size.width != was {
                cx.notify();
            }
            let wanted = this.wanted();
            if !wanted.is_empty() {
                cx.emit(Event::Load(wanted));
            }
        });
        let colors = cx.theme().colors;
        let dragging = self.is_dragging();
        let view = cx.entity();
        let page = |this: &Self| this.list.viewport_bounds().size.height - px(HEADER + LINE);
        let furthest = self.furthest_shift();
        let thumb = self.thumb();
        let thumb_left = if furthest > px(0.) { (width - thumb) * (self.shift / furthest) } else { px(0.) };
        let bar = (furthest > px(1.)).then(|| {
            div().absolute().bottom(px(1.)).left_0().right_0().h(px(8.)).child(
                div().id("shift-thumb").absolute().left(thumb_left).w(thumb).h(px(6.)).rounded(px(3.)).bg(cx.theme().scrollbar_thumb).hover(|thumb| thumb.bg(cx.theme().scrollbar_thumb_hover)).on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                        let left = this.list.viewport_bounds().left() + thumb_left;
                        this.press_bar(event.position, left, cx);
                    }),
                ),
            )
        });
        let label = format!("Diff of {} files", self.files.len());
        let rows = list(self.list.clone(), cx.processor(Self::render_row)).size_full();
        let body = div()
            .id("diff")
            .test_support()
            .relative()
            .flex_1()
            .min_h_0()
            .w_full()
            .overflow_hidden()
            .key_context("Diff")
            .track_focus(&self.focus)
            .tab_index(0)
            .role(Role::Document)
            .aria_label(label)
            .on_action(cx.listener(Self::copy))
            .on_action(cx.listener(Self::select_all))
            .on_action(cx.listener(|this, _: &LineUp, _, cx| this.scroll(px(-LINE * 2.), cx)))
            .on_action(cx.listener(|this, _: &LineDown, _, cx| this.scroll(px(LINE * 2.), cx)))
            .on_action(cx.listener(|this, _: &ShiftLeft, _, cx| this.shift_by(px(-40.), cx)))
            .on_action(cx.listener(|this, _: &ShiftRight, _, cx| this.shift_by(px(40.), cx)))
            .on_action(cx.listener(move |this, _: &PageUp, _, cx| this.scroll(-page(this), cx)))
            .on_action(cx.listener(move |this, _: &PageDown, _, cx| this.scroll(page(this), cx)))
            .on_action(cx.listener(|this, _: &ToStart, _, cx| {
                this.list.scroll_to(ListOffset::default());
                this.seeks_end = false;
                cx.notify();
            }))
            .on_action(cx.listener(|this, _: &ToEnd, _, cx| {
                this.list.scroll_to_end();
                this.seeks_end = true;
                cx.notify();
            }))
            .on_action(cx.listener(|this, _: &ExtendUp, _, cx| this.extend(-1, cx)))
            .on_action(cx.listener(|this, _: &ExtendDown, _, cx| this.extend(1, cx)))
            .on_action(cx.listener(|this, _: &CommentOnLines, window, cx| match this.picked {
                Some(picked) if this.draft.is_none() => this.start_comment(picked.file, picked.head, window, cx),
                _ => cx.propagate(),
            }))
            .on_mouse_down(MouseButton::Left, cx.listener(Self::press))
            .on_scroll(cx.listener(|this, event: &ScrollEvent, _, cx| {
                this.seeks_end = false;
                let delta = event.delta.pixel_delta(px(LINE));
                let sideways = if event.modifiers.shift && delta.x == px(0.) { delta.y } else { delta.x };
                if sideways != px(0.) {
                    this.shift_by(-sideways, cx);
                }
            }))
            .child(rows)
            .children(self.render_pinned(cx))
            .child(Scrollbar::vertical(&self.list))
            .children(bar)
            // Follows the pointer outside the list, and outside the window, until release.
            .when(dragging, |body| {
                let (moved, released) = (view.clone(), view);
                body.child(
                    canvas(|_, _, _| (), move |_, _, window, _| {
                        window.on_mouse_event(move |event: &MouseMoveEvent, phase, window, cx| {
                            if phase == DispatchPhase::Capture {
                                // A tap can end before this is there to hear of it.
                                moved.update(cx, |this, cx| if event.pressed_button.is_none() { this.release(cx) } else { this.drag_to(event.position, window, cx) });
                            }
                        });
                        window.on_mouse_event(move |_: &MouseUpEvent, phase, _, cx| {
                            if phase == DispatchPhase::Capture {
                                released.update(cx, |this, cx| this.release(cx));
                            }
                        });
                    })
                    .absolute()
                    .size_0(),
                )
            });
        v_flex()
            .key_context("DiffSurface")
            .size_full()
            .min_w_0()
            .bg(colors.background)
            .text_color(colors.foreground)
            .on_action(cx.listener(|this, _: &Find, window, cx| this.open_finder(window, cx)))
            .on_action(cx.listener(|this, _: &FindNext, _, cx| this.next_hit(1, cx)))
            .on_action(cx.listener(|this, _: &FindPrevious, _, cx| this.next_hit(-1, cx)))
            .on_action(cx.listener(Self::clear))
            .children(self.render_finder(cx))
            .child(body)
    }
}
