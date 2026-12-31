//! One node with every GPU, its memory and who uses it.
use super::{card::Card, graph::color};
use crate::settings::look as web;
use gpui_kit::{
    component::{ActiveTheme as _, h_flex, v_flex},
    prelude::FluentBuilder as _,
    *,
};
use rs3_core::machines::{amount, gpus, model, percent, share, used};
use rs3_wire::generated::HostGpuSnapshot;

pub struct Details {
    card: Entity<Card>,
}

impl Details {
    pub fn new(card: Entity<Card>, cx: &mut Context<Self>) -> Self {
        cx.observe(&card, |_, _, cx| cx.notify()).detach();
        Self { card }
    }
}

/// A name, a bar and its value.
fn meter(name: &'static str, part: Option<f32>, value: String, tone: Hsla, cx: &App) -> impl IntoElement {
    let colors = cx.theme().colors;
    h_flex()
        .id(name)
        .role(Role::ListItem)
        .aria_label(format!("{name}: {value}"))
        .w_full()
        .gap_3()
        .text_xs()
        .child(div().flex_none().w(px(56.)).text_color(colors.muted_foreground).child(name))
        .child(div().flex_1().h(px(6.)).rounded_full().bg(colors.foreground.opacity(0.08)).children(part.map(|part| div().h_full().rounded_full().w(relative(part.clamp(0., 100.) / 100.)).bg(tone))))
        .child(div().flex_none().w(px(112.)).text_right().child(value))
}

fn row(index: usize, gpu: &HostGpuSnapshot, average: Option<i64>, minutes: f64, cx: &App) -> impl IntoElement {
    let faint = cx.theme().colors.muted_foreground;
    let tone = color(index, cx);
    let busy = gpu.utilization.as_ref().map(|part| part.0 as f32 * 100.);
    let users = gpu.users.iter().map(|user| {
        h_flex().w_full().gap_3().text_xs().child(div().flex_1().min_w_0().truncate().child(user.name.clone())).child(div().flex_none().text_color(faint).child(user.memory_bytes.map(amount).unwrap_or_default()))
    });
    let average = average.map(|average| format!("{average}% on average over {}", span(minutes)));
    v_flex()
        .w_full()
        .px_4()
        .py_3()
        .gap_2()
        .child(
            h_flex()
                .w_full()
                .gap_2()
                .child(div().flex_none().w(px(10.)).h(px(3.)).rounded_full().bg(tone))
                .child(div().flex_none().text_sm().font_weight(FontWeight::MEDIUM).child(format!("GPU {}", gpu.index)))
                .child(div().flex_1().min_w_0().truncate().text_xs().text_color(faint).child(model(gpu).to_owned()))
                .children(average.map(|average| div().flex_none().text_xs().text_color(faint).child(average))),
        )
        .child(meter("Load", busy, percent(busy), tone, cx))
        .child(meter("Memory", share(gpu.used_memory_bytes, gpu.total_memory_bytes), used(gpu.used_memory_bytes, gpu.total_memory_bytes), tone, cx))
        .child(h_flex().w_full().items_start().gap_3().text_xs().child(div().flex_none().w(px(56.)).text_color(faint).child("Users")).child(v_flex().flex_1().min_w_0().gap_1().children(users).when(gpu.users.is_empty(), |list| list.child(div().text_color(faint).child("None")))))
}

fn span(minutes: f64) -> String {
    match minutes.round() as i64 {
        ..=1 => "the last minute".into(),
        minutes => format!("{minutes} min"),
    }
}

impl Render for Details {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let machine = &self.card.read(cx).machine;
        let colors = cx.theme().colors;
        let tone = colors.muted_foreground;
        let away = machine.failure.clone().map(|why| div().id("away").role(Role::Status).aria_label(why.clone()).text_sm().text_color(colors.danger).child(format!("{why} These are its last known figures.")));
        let height = f32::from(crate::titlebar::room(window).height) * 0.65;
        let body = machine.load.as_ref().map(|load| {
            let now = &load.now;
            let cpu = now.cpu_utilization.as_ref().map(|part| part.0 as f32 * 100.);
            let taken = now.total_memory_bytes - now.available_memory_bytes;
            let rows = gpus(load).iter().enumerate().map(|(index, gpu)| web::divided(index, row(index, gpu, load.average.gpus.get(index).copied().flatten(), load.average.minutes.0, cx).into_any_element(), cx).id(("gpu", index)));
            v_flex()
                .w_full()
                .gap_4()
                .child(
                    v_flex()
                        .w_full()
                        .gap_2()
                        .child(meter("CPU", cpu, percent(cpu), tone, cx))
                        .child(meter("Memory", share(Some(taken), Some(now.total_memory_bytes)), used(Some(taken), Some(now.total_memory_bytes)), tone, cx)),
                )
                .map(|body| if gpus(load).is_empty() { body.child(div().text_sm().text_color(tone).child("No GPUs found.")) } else { body.child(web::card(cx).children(rows)) })
        });
        v_flex().id("machine-details").w_full().pt_2().max_h(px(height)).overflow_y_scroll().gap_4().children(away).children(body)
    }
}
