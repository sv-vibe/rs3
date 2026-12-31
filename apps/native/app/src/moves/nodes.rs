//! The nodes a thread can go to and how busy each one is, for as long as the user can see them.
use crate::{
    live::{Live, Loads},
    model::{Change, Model, split},
};
use futures::StreamExt as _;
use gpui_kit::{
    component::{ActiveTheme as _, h_flex, v_flex},
    prelude::FluentBuilder as _,
    *,
};
use rs3_core::machines::{EVERY, figures, gpu_figure, gpus, models, part, used};
use rs3_wire::generated::{HostGpuSnapshot, NodeLoadReading, NodeLoadReadingResult as Reading, NodeLoadsReadInput, ThreadHandoffOption as Choice, ThreadHandoffOptions as Options};
use std::{collections::HashMap, time::Duration};

pub struct Nodes {
    live: Entity<Live>,
    thread: SharedString,
    /// What the server said last.
    pub options: Option<Options>,
    pub failure: Option<SharedString>,
    asking: Option<Task<()>>,
    loads: HashMap<String, NodeLoadReading>,
    /// The read itself failed, so no node will answer.
    has_failed: bool,
    reading: Option<Task<()>>,
    /// Changes when what keeps the thread from moving may have.
    stamp: String,
}

impl Nodes {
    pub fn new(live: &Entity<Live>, model: &Entity<Model>, thread: SharedString, window: &mut Window, cx: &mut Context<Self>) -> Self {
        cx.observe_window_activation(window, |this, window, cx| this.read(window.is_window_active(), cx)).detach();
        cx.subscribe(model, |this, _, change, cx| {
            if matches!(change, Change::Threads) && this.live.read(cx).move_stamp(&this.thread) != this.stamp {
                this.ask(cx);
            }
        })
        .detach();
        let mut this =
            Self { live: live.clone(), thread, options: None, failure: None, asking: None, loads: HashMap::new(), has_failed: false, reading: None, stamp: String::new() };
        this.ask(cx);
        this.read(window.is_window_active(), cx);
        this
    }

    pub fn is_asking(&self) -> bool {
        self.asking.is_some()
    }

    /// Asks where the thread can go now.
    pub fn ask(&mut self, cx: &mut Context<Self>) {
        self.stamp = self.live.read(cx).move_stamp(&self.thread);
        let options = self.live.read(cx).move_options(&self.thread, cx);
        self.asking = Some(cx.spawn(async move |this, cx| {
            let options = options.await;
            let _ = this.update(cx, |this, cx| {
                this.asking = None;
                match options {
                    Ok(options) => (this.options, this.failure) = (Some(options), None),
                    Err(refused) => this.failure = Some(refused.text),
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    /// Reads the load, and every few seconds again while the window is active: each read asks every
    /// node.
    fn read(&mut self, is_active: bool, cx: &mut Context<Self>) {
        self.reading = Some(cx.spawn(async move |this, cx| {
            loop {
                let Ok(mut answers) = this.update(cx, |this, cx| this.live.read(cx).loads(split(&this.thread).0, NodeLoadsReadInput::new(Default::default(), false))) else { return };
                let mut has_failed = true;
                while let Some(answer) = answers.next().await {
                    let Loads::Node(reading) = answer else { continue };
                    has_failed = false;
                    let heard = this.update(cx, |this, cx| {
                        this.loads.insert(reading.environment_id.clone(), *reading);
                        cx.notify();
                    });
                    if heard.is_err() {
                        return;
                    }
                }
                let told = this.update(cx, |this, cx| {
                    this.has_failed = has_failed;
                    cx.notify();
                });
                if told.is_err() || !is_active {
                    return;
                }
                cx.background_executor().timer(Duration::from_millis(EVERY as u64)).await;
            }
        }));
    }

    /// What the row of a node says to those who cannot see it.
    pub fn spoken(&self, choice: &Choice) -> String {
        match &choice.reason {
            Some(reason) => format!("{}. {reason}", choice.label),
            None => format!("{}. {}", choice.label, self.words(&choice.environment_id)),
        }
    }

    fn words(&self, node: &str) -> String {
        match self.loads.get(node).map(|reading| &reading.result) {
            Some(Reading::Ok(ok)) => figures(&ok.load).into_iter().chain([gpu_figure(&ok.load)]).collect::<Vec<_>>().join(" · "),
            Some(Reading::Unreachable(why)) => why.message.clone(),
            _ if self.has_failed => "Its load could not be read.".into(),
            _ => "Reading its load…".into(),
        }
    }

    /// Its name over one line about it: why it cannot take the thread, or its load.
    pub fn line(&self, choice: &Choice, cx: &App) -> Div {
        let faint = cx.theme().muted_foreground;
        let about = choice.reason.clone().unwrap_or_else(|| self.words(&choice.environment_id));
        v_flex().min_w_0().gap(px(2.)).child(div().truncate().child(choice.label.clone())).child(div().text_xs().text_color(faint).child(about))
    }

    /// Its load with every GPU.
    pub fn load(&self, node: &str, cx: &App) -> Div {
        let faint = cx.theme().muted_foreground;
        let block = v_flex().w_full().min_w_0().gap_2().text_xs().text_color(faint);
        let Some(Reading::Ok(ok)) = self.loads.get(node).map(|reading| &reading.result) else { return block.child(self.words(node)) };
        let all = gpus(&ok.load);
        let names = if all.is_empty() { "No GPUs".into() } else { models(all) };
        block
            .child(figures(&ok.load).into_iter().chain([names]).collect::<Vec<_>>().join(" · "))
            .when(!all.is_empty(), |block| block.child(div().id("gpus").role(Role::List).w_full().grid().grid_cols(4).gap_x_4().gap_y(px(10.)).children(all.iter().map(|gpu| tile(gpu, cx)))))
    }
}

/// One GPU: its load as a bar, its memory and whose processes use it.
fn tile(gpu: &HostGpuSnapshot, cx: &App) -> impl IntoElement + use<> {
    let colors = cx.theme().colors;
    let mut users: Vec<&str> = vec![];
    gpu.users.iter().for_each(|user| if !users.contains(&user.name.as_str()) { users.push(&user.name) });
    let users = users.join(", ");
    let busy = gpu.utilization.as_ref().map(|busy| busy.0);
    let memory = (gpu.used_memory_bytes.is_some() || gpu.total_memory_bytes.is_some()).then(|| used(gpu.used_memory_bytes, gpu.total_memory_bytes));
    let spoken = [Some(format!("GPU {}", gpu.index)), Some(part(busy)), memory.clone(), (!users.is_empty()).then(|| users.clone())].into_iter().flatten().collect::<Vec<_>>().join(", ");
    v_flex()
        .id(("gpu", gpu.index as u64))
        .role(Role::ListItem)
        .aria_label(spoken)
        .min_w_0()
        .gap_1()
        .child(h_flex().justify_between().gap_2().child(format!("GPU {}", gpu.index)).child(div().text_color(colors.foreground).child(part(busy))))
        .child(
            div().h(px(3.)).w_full().rounded_full().bg(colors.muted_foreground.opacity(0.25)).children(busy.map(|busy| {
                div().h_full().rounded_full().w(relative(busy.clamp(0., 1.) as f32)).bg(colors.foreground.opacity(0.7))
            })),
        )
        .children(memory.map(|memory| div().truncate().child(memory)))
        .when(!users.is_empty(), |tile| tile.child(div().truncate().child(users)))
}
