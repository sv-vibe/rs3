//! Read-only Markdown for descriptions and comments, from the timeline's parser.
use crate::{
    markdown::{Container, Kind, Row, Style, parse},
    theme::look,
};
use gpui_kit::{
    assets::IconName,
    component::{ActiveTheme as _, Icon, Sizable as _, button::{Button, ButtonVariants as _}, h_flex, v_flex},
    prelude::FluentBuilder as _,
    *,
};
use std::{cell::RefCell, collections::HashMap, ops::Range, rc::Rc};

/// Parsed texts, so that drawing a page again does not parse it again.
#[derive(Default)]
pub struct Prose(RefCell<HashMap<SharedString, Rc<Vec<Row>>>>);

impl Prose {
    fn rows(&self, text: &str) -> Rc<Vec<Row>> {
        if let Some(rows) = self.0.borrow().get(text) {
            return rows.clone();
        }
        let rows = Rc::new(parse(text, false).rows);
        self.0.borrow_mut().insert(text.to_owned().into(), rows.clone());
        rows
    }

    /// `id` tells this text from others of the same view.
    pub fn draw(&self, id: impl Into<SharedString>, text: &str, window: &mut Window, cx: &mut App) -> AnyElement {
        let (id, rows) = (id.into(), self.rows(text));
        let blocks: Vec<_> = rows.iter().enumerate().map(|(index, row)| block(&id, index, row, window, cx)).collect();
        v_flex().id(id).w_full().min_w_0().children(blocks).into_any_element()
    }
}

fn block(id: &SharedString, index: usize, row: &Row, window: &mut Window, cx: &mut App) -> AnyElement {
    let gap = if index == 0 { 0. } else { row.gap };
    let mut element = div().w_full().min_w_0().when(row.shared >= row.containers.len(), |body| body.pt(px(gap))).child(body(id, index, row, window, cx));
    let look = look(cx);
    for (depth, container) in row.containers.iter().enumerate().rev() {
        element = match container {
            Container::Quote => div().w_full().border_l_2().border_color(look.quote).pl(px(12.8)).child(element),
            Container::Item { marker, checked, wide } => {
                let done = checked.map(|done| Icon::new(if done { IconName::SquareCheck } else { IconName::Square }).size(px(14.)));
                let gutter = h_flex().flex_none().w(px(if *wide { 34. } else { 20. })).h(px(22.75)).pr(px(5.)).justify_end().text_sm().text_color(look.prose);
                let gutter = if done.is_some() { gutter.children(done) } else { gutter.children(marker.clone()) };
                div().w_full().flex().child(gutter).child(div().flex_1().min_w_0().child(element))
            }
        };
        if row.shared == depth {
            element = div().w_full().pt(px(gap)).child(element);
        }
    }
    element.into_any_element()
}

fn body(id: &SharedString, index: usize, row: &Row, window: &mut Window, cx: &mut App) -> AnyElement {
    let (look, colors, mono) = (look(cx), cx.theme().colors, cx.theme().mono_font_family.clone());
    let base = div().id(ElementId::from((id.clone(), index))).w_full().min_w_0();
    match &row.kind {
        Kind::Heading(level) => base
            .role(Role::Heading)
            .aria_level(*level as usize)
            .aria_label(row.text.clone())
            .text_size(px([18., 16., 15., 14., 14., 14.][(*level as usize).clamp(1, 6) - 1]))
            .line_height(relative(1.35))
            .font_weight(FontWeight::SEMIBOLD)
            .child(text(id, index, row, 0, window, cx))
            .into_any_element(),
        Kind::Rule => base.role(Role::Splitter).h(px(1.)).bg(colors.border).into_any_element(),
        Kind::Code { code, first, last, .. } => {
            let copied = code.clone();
            base.role(Role::Code)
                .aria_label(row.text.clone())
                .relative()
                .bg(look.code)
                .border_color(look.code_border)
                .border_x_1()
                .when(*first, |frame| frame.rounded_t(px(8.)).border_t_1().pt(px(9.)))
                .when(*last, |frame| frame.rounded_b(px(8.)).border_b_1().pb(px(9.)))
                .child(div().px(px(12.)).font_family(mono).text_size(px(13.)).line_height(px(18.)).child(text(id, index, row, 0, window, cx)))
                .when(*first, |frame| {
                    let copy = Button::new("copy").ghost().xsmall().icon(IconName::Copy).accessibility_label("Copy code").tooltip("Copy code");
                    frame.child(div().absolute().top_1().right_1().child(copy.on_click(move |_, _, cx| {
                        cx.write_to_clipboard(ClipboardItem::new_string(copied.text.to_string()));
                    })))
                })
                .into_any_element()
        }
        Kind::Table { columns, header } => {
            let cells: Vec<_> = (0..row.cells.len())
                .map(|cell| {
                    let share = columns.widths.get(cell).copied().unwrap_or(1.);
                    div()
                        .flex_grow(share)
                        .flex_basis(px(columns.words.get(cell).copied().unwrap_or(0.)))
                        .min_w_0()
                        .py_1()
                        .pr_3()
                        .when(columns.right.get(cell) == Some(&true), |cell| cell.text_right())
                        .child(text(id, index, row, cell, window, cx))
                })
                .collect();
            base.role(Role::Row)
                .aria_label(row.text.clone())
                .flex()
                .text_sm()
                .when(*header, |row| row.font_weight(FontWeight::SEMIBOLD))
                .border_b_1()
                .border_color(colors.border)
                .children(cells)
                .into_any_element()
        }
        _ => base.role(Role::Paragraph).aria_label(row.text.clone()).text_sm().line_height(px(22.75)).text_color(look.prose).child(text(id, index, row, 0, window, cx)).into_any_element(),
    }
}

fn style(style: &Style, chip: Hsla, link: Hsla) -> HighlightStyle {
    HighlightStyle {
        font_weight: style.bold.then_some(FontWeight::BOLD),
        font_style: style.italic.then_some(FontStyle::Italic),
        strikethrough: style.strike.then(|| StrikethroughStyle { thickness: px(1.), color: None }),
        color: style.link.then_some(link),
        background_color: style.code.then_some(chip),
        ..Default::default()
    }
}

fn text(id: &SharedString, index: usize, row: &Row, cell: usize, window: &mut Window, cx: &mut App) -> AnyElement {
    let look = look(cx);
    let range = row.cells[cell].clone();
    let clip = |span: &Range<usize>| (span.start < range.end && range.start < span.end).then(|| span.start.max(range.start) - range.start..span.end.min(range.end) - range.start);
    let content: SharedString = row.text[range.clone()].to_owned().into();
    let mut mono = vec![];
    let highlights: Vec<_> = if let Kind::Code { code, start, .. } = &row.kind {
        if let Some(colors) = code.ask(cx) {
            let (code, view) = (code.clone(), window.current_view());
            cx.spawn(async move |cx| {
                code.set_colors(colors.await);
                cx.update(|cx| cx.notify(view));
            })
            .detach();
        }
        code.colors(*start..start + row.text.len())
    } else {
        let spans = row.spans.iter().filter_map(|(span, style)| Some((clip(span)?, style)));
        spans
            .map(|(span, held)| {
                if held.code {
                    mono.push((span.clone(), cx.theme().mono_font_family.clone()));
                }
                (span, style(held, look.chip, look.link))
            })
            .collect()
    };
    let styled = StyledText::new(content).with_highlights(highlights).with_font_family_overrides(mono);
    let links: Vec<(Range<usize>, SharedString)> = row.links.iter().filter_map(|(span, url)| Some((clip(span)?, url.clone()))).collect();
    if links.is_empty() {
        return styled.into_any_element();
    }
    // The text is one element, so each link gets an empty one to hold focus and its name.
    let names = links.iter().enumerate().map(|(link, (span, url))| {
        let url = url.clone();
        div()
            .id(ElementId::from((SharedString::from(format!("{id}-{index}-{cell}")), link)))
            .absolute()
            .size_0()
            .role(Role::Link)
            .aria_label(row.text[range.start + span.start..range.start + span.end].to_owned())
            .focusable()
            .tab_index(0)
            .on_click(move |_, _, cx| open(&url, cx))
    });
    let names: Vec<_> = names.collect();
    let (ranges, urls): (Vec<_>, Vec<_>) = links.into_iter().unzip();
    let told: Vec<_> = ranges.iter().cloned().zip(urls.iter().cloned()).collect();
    let clickable = InteractiveText::new(ElementId::from((SharedString::from(format!("{id}-{index}")), cell)), styled)
        .on_click(ranges, move |link, _, cx| open(&urls[link], cx))
        .tooltip(move |at, window, cx| told.iter().find(|(range, _)| range.contains(&at)).map(|(_, url)| crate::links::tooltip(url, window, cx)));
    div().relative().children(names).child(clickable).into_any_element()
}

pub use crate::links::open;
