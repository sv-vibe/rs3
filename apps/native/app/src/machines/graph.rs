//! A graph of percentages over time, with one line per series and nothing where a value is missing.
use gpui_kit::{
    component::{ActiveTheme as _, chart::LineChart, h_flex, v_flex},
    prelude::FluentBuilder as _,
    *,
};
use rs3_core::machines::{Series, lines};
use std::{cell::Cell, rc::Rc};

const HEIGHT: f32 = 84.;
const LABELS: f32 = 26.;

/// Colours that stay apart for colour-blind readers too, in this order and on both backgrounds.
/// More lines than these are grey.
pub fn color(index: usize, cx: &App) -> Hsla {
    const LIGHT: [u32; 8] = [0x257de0, 0xf47230, 0x00b894, 0xf2a600, 0xee7fac, 0x008a17, 0x6a4ce2, 0xec4647];
    const DARK: [u32; 8] = [0x338ced, 0xe76624, 0x00a888, 0xd28e05, 0xe24d8b, 0x0aac23, 0x9887ef, 0xeb6263];
    let colors = if cx.theme().is_dark() { DARK } else { LIGHT };
    colors.get(index).map_or(cx.theme().muted_foreground, |color| rgb(*color).into())
}

/// `on_point` hears the step under the pointer, or `None` when the pointer leaves.
pub fn graph(id: &'static str, label: String, series: &[&Series], point: Option<usize>, on_point: impl Fn(Option<usize>, &mut App) + 'static, cx: &App) -> Div {
    let colors = cx.theme().colors;
    let count = series.first().map_or(0, |series| series.len());
    let last = count.saturating_sub(1).max(1) as f32;
    // The first series is drawn last, over the others.
    let drawn = series.iter().enumerate().rev().flat_map(|(index, values)| {
        let runs = lines(values).into_iter().enumerate().map(|(part, run)| {
            // Off its run a line has no place. The charts join what lies on both sides of a hole,
            // so each run is a chart. They stand in one place in the code and need their own names.
            let points: Vec<f32> = values.iter().enumerate().map(|(step, value)| value.filter(|_| run.contains(&step)).unwrap_or(f32::NAN)).collect();
            LineChart::new(points)
                .id(ElementId::Name(format!("{id}-{index}-{part}").into()))
                .x(|_| "")
                .y(|value| *value)
                .y_domain(0., 100.)
                .y_padding(0., 0.)
                .linear()
                .stroke(color(index, cx))
                .when(run.len() == 1, LineChart::dot)
                .x_axis(false)
                .grid(false)
                .interactive(false)
                .appear(false)
        });
        runs.collect::<Vec<_>>()
    });
    let grid = [0., 0.5, 1.].map(|at| div().absolute().left_0().right_0().top(relative(at)).h(px(1.)).bg(colors.border.opacity(0.7)));
    let marks = point.into_iter().flat_map(|step| {
        let x = step as f32 / last;
        let line = div().absolute().top_0().bottom_0().left(relative(x)).w(px(1.)).bg(colors.muted_foreground.opacity(0.6));
        let dots = series.iter().enumerate().rev().filter_map(move |(index, values)| {
            let value = (*values.get(step)?)?;
            Some(div().absolute().left(relative(x)).top(relative(1. - value / 100.)).ml(px(-4.)).mt(px(-4.)).size(px(8.)).rounded_full().border_1().border_color(cx.theme().background).bg(color(index, cx)))
        });
        std::iter::once(line).chain(dots).collect::<Vec<_>>()
    });
    let bounds = Rc::new(Cell::new(Bounds::default()));
    let (measured, on_point) = (bounds.clone(), Rc::new(on_point));
    let left = on_point.clone();
    let plot = div()
        .id(id)
        .role(Role::Image)
        .aria_label(label)
        .relative()
        .flex_1()
        .min_w_0()
        .h_full()
        .child(canvas(move |bounds, _, _| measured.set(bounds), |_, _, _, _| ()).absolute().inset_0())
        .children(grid)
        .children(drawn.map(|chart| div().absolute().inset_0().child(chart)))
        .children(marks)
        .on_mouse_move(move |event, _, cx| {
            let bounds: Bounds<Pixels> = bounds.get();
            if bounds.contains(&event.position) && count > 0 {
                let part = (event.position.x - bounds.left()) / bounds.size.width;
                on_point(Some((part * last).round() as usize), cx);
            }
        })
        .on_hover(move |is_over, _, cx| if !is_over { left(None, cx) });
    let scale = v_flex().flex_none().w(px(LABELS)).h_full().justify_between().my(px(-6.)).h(px(HEIGHT + 12.)).pr_2().text_size(px(10.)).line_height(px(12.)).text_right().text_color(colors.muted_foreground).children(["100", "50", "0"]);
    h_flex().w_full().h(px(HEIGHT)).items_start().child(scale).child(plot)
}

/// What stands below a graph: how far back it goes.
pub fn axis(from: &'static str, cx: &App) -> impl IntoElement {
    h_flex().w_full().pl(px(LABELS)).justify_between().text_size(px(10.)).line_height(px(12.)).text_color(cx.theme().colors.muted_foreground).child(format!("{from} ago")).child("now")
}
