//! One node: its figures now or at the moment pointed at, and what led there.
use super::graph::{axis, color, graph};
use crate::model::now;
use gpui_kit::{
    component::{ActiveTheme as _, h_flex, v_flex},
    prelude::FluentBuilder as _,
    *,
};
use rs3_core::machines::{Graphs, Machine, Range, Series, Window as Steps, ago, gpus, models, percent, share, used};
use rs3_wire::generated::NodeLoadReading;

const CPU: usize = 0;
const GPU: usize = 1;
/// A node samples every 15 seconds. Older figures than this are not from now.
const OLD: i64 = 60_000;

pub enum Event {
    Point { graph: usize, step: usize },
    Leave { graph: usize },
}

pub struct Card {
    pub machine: Machine,
    /// The environment that told of it last.
    pub through: SharedString,
    graphs: Graphs,
    range: Range,
    point: Option<usize>,
    focus: FocusHandle,
}

impl EventEmitter<Event> for Card {}

/// Percentages at one moment.
struct Figures {
    cpu: Option<f32>,
    memory: Option<f32>,
    /// Load and memory in use.
    gpus: Vec<(Option<f32>, Option<f32>)>,
}

impl Card {
    pub fn new(reading: NodeLoadReading, through: &SharedString, range: Range, steps: &Steps, cx: &mut Context<Self>) -> Self {
        let mut this = Self { machine: Machine::default(), through: through.clone(), graphs: Graphs::default(), range, point: None, focus: cx.focus_handle() };
        this.hear(reading, through, steps, cx);
        this
    }

    pub fn hear(&mut self, reading: NodeLoadReading, through: &SharedString, steps: &Steps, cx: &mut Context<Self>) {
        self.through = through.clone();
        self.machine.hear(reading, now());
        self.graphs = self.machine.graphs(steps);
        cx.notify();
    }

    /// Nobody can say how it is doing.
    pub fn lose(&mut self, why: String, cx: &mut Context<Self>) {
        self.machine.failure = Some(why);
        cx.notify();
    }

    pub fn lay_out(&mut self, range: Range, steps: &Steps, point: Option<usize>, cx: &mut Context<Self>) {
        (self.range, self.point, self.graphs) = (range, point, self.machine.graphs(steps));
        cx.notify();
    }

    pub fn point_at(&mut self, step: Option<usize>, cx: &mut Context<Self>) {
        self.point = step;
        cx.notify();
    }

    fn figures(&self) -> Figures {
        if let Some(step) = self.point {
            let at = |series: &Series| series.get(step).copied().flatten();
            return Figures { cpu: at(&self.graphs.cpu), memory: at(&self.graphs.memory), gpus: self.graphs.gpus.iter().map(|gpu| (at(&gpu.load), at(&gpu.memory))).collect() };
        }
        let Some(load) = self.machine.load.as_ref().filter(|_| self.machine.failure.is_none()) else {
            return Figures { cpu: None, memory: None, gpus: self.graphs.gpus.iter().map(|_| (None, None)).collect() };
        };
        let whole = |part: &Option<rs3_wire::Num>| part.as_ref().map(|part| part.0 as f32 * 100.);
        let total = load.now.total_memory_bytes;
        Figures {
            cpu: whole(&load.now.cpu_utilization),
            memory: share(Some(total - load.now.available_memory_bytes), Some(total)),
            gpus: gpus(load).iter().map(|gpu| (whole(&gpu.utilization), share(gpu.used_memory_bytes, gpu.total_memory_bytes))).collect(),
        }
    }

    fn graph(&self, id: &'static str, index: usize, label: String, series: &[&Series], card: &Entity<Self>, cx: &App) -> Div {
        let card = card.clone();
        graph(id, label, series, self.point, move |step, cx| card.update(cx, |_, cx| cx.emit(match step {
            Some(step) => Event::Point { graph: index, step },
            None => Event::Leave { graph: index },
        })), cx)
    }
}

impl Render for Card {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let colors = cx.theme().colors;
        let faint = colors.muted_foreground;
        let (machine, figures) = (&self.machine, self.figures());
        let from = Range::ALL.iter().find(|(range, _)| *range == self.range).map_or("", |(_, name)| name);
        let is_away = machine.failure.is_some();
        let small = |text: String| div().min_w_0().truncate().text_xs().text_color(faint).child(text);
        let heading = |name: &'static str, about: String, value: String| h_flex().w_full().gap_2().items_baseline().child(div().flex_none().text_sm().font_weight(FontWeight::MEDIUM).child(name)).child(small(about).flex_1()).child(div().flex_none().text_base().font_weight(FontWeight::SEMIBOLD).child(value));
        let load = machine.load.as_ref();
        let threads = load.filter(|_| !is_away).map(|load| match load.running_threads {
            0 => "No threads running".to_owned(),
            1 => "1 thread running".to_owned(),
            count => format!("{count} threads running"),
        });
        let old = machine.age(now()).filter(|age| *age > OLD).map(ago);
        let title = h_flex()
            .w_full()
            .gap_2()
            .child(div().flex_none().size(px(7.)).rounded_full().bg(if is_away { colors.danger } else { colors.success }))
            .child(div().flex_1().min_w_0().truncate().text_base().font_weight(FontWeight::SEMIBOLD).child(machine.label.clone()))
            .children(threads.map(|threads| small(threads).flex_none()));
        let note = match (&machine.failure, old) {
            (Some(why), Some(age)) => Some(format!("{why} Last seen {age}.")),
            (Some(why), None) => Some(why.clone()),
            (None, Some(age)) => Some(format!("Its last sample is from {age}.")),
            _ => None,
        };
        let about = |series: &Series| {
            let most = series.iter().flatten().copied().reduce(f32::max);
            format!("over the last {from}, at most {}", percent(most))
        };
        let card = cx.entity();
        let cx: &App = cx;
        let loads: Vec<&Series> = self.graphs.gpus.iter().map(|gpu| &gpu.load).collect();
        let parts = load.map(|load| {
            let all = gpus(load);
            let cores = format!("{} cores", load.now.cpu_count);
            let memory = match self.point {
                Some(_) => percent(figures.memory),
                None if is_away => "–".into(),
                None => used(Some(load.now.total_memory_bytes - load.now.available_memory_bytes), Some(load.now.total_memory_bytes)),
            };
            let chips = figures.gpus.iter().enumerate().map(|(index, (busy, memory))| {
                h_flex()
                    .gap_2()
                    .text_xs()
                    .child(div().flex_none().w(px(10.)).h(px(3.)).rounded_full().bg(color(index, cx)))
                    .child(div().flex_none().w(px(16.)).text_color(faint).child(all.get(index).map_or(index as i64, |gpu| gpu.index).to_string()))
                    .child(div().flex_none().w(px(36.)).text_right().font_weight(FontWeight::MEDIUM).child(percent(*busy)))
                    .child(div().flex_1().min_w_0().truncate().text_color(faint).child(format!("{} mem", percent(*memory))))
            });
            let known: Vec<f32> = figures.gpus.iter().filter_map(|(busy, _)| *busy).collect();
            let average = (!known.is_empty()).then(|| known.iter().sum::<f32>() / known.len() as f32);
            v_flex()
                .w_full()
                .gap_3()
                .child(heading("CPU", cores, percent(figures.cpu)))
                .child(self.graph("cpu", CPU, format!("CPU load {}", about(&self.graphs.cpu)), &[&self.graphs.cpu], &card, cx))
                .when(all.is_empty(), |parts| parts.child(axis(from, cx)))
                .child(heading("Memory", String::new(), memory))
                .when(!all.is_empty(), |parts| {
                    parts
                        .child(heading(if all.len() == 1 { "GPU" } else { "GPUs" }, models(all), if all.len() == 1 || average.is_none() { percent(average) } else { format!("{} avg", percent(average)) }))
                        .child(self.graph("gpu", GPU, self.graphs.gpus.iter().enumerate().map(|(index, gpu)| format!("GPU {index} load {}", about(&gpu.load))).collect::<Vec<_>>().join("; "), &loads, &card, cx))
                        .child(axis(from, cx))
                        .child(div().w_full().grid().grid_cols(2).gap_x_4().gap_y_1().children(chips))
                })
        });
        v_flex()
            .id("machine")
            .role(Role::Button)
            .aria_label(format!("{}, show details", machine.label))
            .track_focus(&self.focus)
            .tab_index(0)
            .w_full()
            .p_4()
            .gap_3()
            .rounded(px(12.))
            .border_1()
            .border_color(colors.border)
            .bg(colors.popover.opacity(0.4))
            .cursor_pointer()
            .hover(|card| card.border_color(colors.ring.opacity(0.5)))
            .focus_visible(|card| card.border_color(colors.ring))
            .on_click(move |_, window, cx| super::open(&card, window, cx))
            .child(title)
            .children(note.map(|note| div().w_full().text_xs().text_color(if is_away { colors.danger } else { faint }).child(note)))
            .children(parts.map(|parts| parts.when(is_away && self.point.is_none(), |parts| parts.opacity(0.6))))
    }
}
