//! The review guide: an agent's walk through the change, in the order it is best read.
use super::Request;
use crate::forge::widgets::{ago, amber, chip, empty, failure, muted};
use gpui_kit::{
    assets::IconName,
    component::{
        ActiveTheme as _, Disableable as _, Icon, Sizable as _,
        button::{Button, ButtonVariants as _},
        h_flex, v_flex,
    },
    prelude::FluentBuilder as _,
    *,
};
use rs3_core::diff::Kind as Change;
use rs3_wire::{
    generated::{PullRequestDetail as Detail, PullRequestReviewGuideExcerpt as Excerpt, PullRequestReviewGuideRun as Run, PullRequestReviewGuideStop as Stop},
    methods::{PullRequestsGenerateReviewGuide, PullRequestsReviewGuide},
};
use serde_json::json;
use std::time::Duration;

const POLL: Duration = Duration::from_secs(4);

impl Request {
    pub(super) fn load_guide(&mut self, cx: &mut Context<Self>) {
        self.guide.is_loading = true;
        if self.files.is_empty() && !self.diff_state.is_loading {
            // The excerpts are cut from the diff.
            self.load_diff(cx);
        }
        self.read::<PullRequestsReviewGuide>(|this, answer, cx| {
            this.guide.take(answer);
            this.watch_guide(cx);
        }, cx);
    }

    fn is_writing(&self) -> bool {
        self.guide.value.as_ref().is_some_and(|guide| matches!(guide.run, Some(Run::Running(_))))
    }

    /// Looks again while an agent writes the guide.
    fn watch_guide(&mut self, cx: &mut Context<Self>) {
        if self.is_writing() {
            self.guide_wait = Some(cx.spawn(async move |this, cx| {
                cx.background_executor().timer(POLL).await;
                let _ = this.update(cx, |this, cx| this.load_guide(cx));
            }));
        }
    }

    fn write_guide(&mut self, cx: &mut Context<Self>) {
        self.guide.is_loading = true;
        let answer = self.ask::<PullRequestsGenerateReviewGuide>(json!({}), cx);
        self.guide_wait = Some(cx.spawn(async move |this, cx| {
            let answer = answer.await;
            let _ = this.update(cx, |this, cx| {
                this.guide.take(answer);
                this.watch_guide(cx);
                cx.notify();
            });
        }));
        cx.notify();
    }

    fn render_excerpt(&self, excerpt: &Excerpt, cx: &App) -> AnyElement {
        let new = excerpt.side.as_str() == "new";
        let range = excerpt.start as usize..=excerpt.end as usize;
        let file = self.files.iter().map(|file| &file.diff).find(|file| if new { file.path == excerpt.path } else { file.previous_path.as_ref().unwrap_or(&file.path) == &excerpt.path });
        let lines: Vec<_> = file.iter().flat_map(|file| rs3_core::diff::review_lines(file, None)).filter(|line| if new { line.new } else { line.old }.is_some_and(|number| range.contains(&number))).collect();
        let colors = cx.theme().colors;
        let rows = lines.iter().map(|line| {
            let tone = match line.kind {
                Change::Added => Some(colors.success),
                Change::Removed => Some(colors.danger),
                Change::Context => None,
            };
            let number = if new { line.new } else { line.old };
            h_flex().items_start().when_some(tone, |row, tone| row.bg(tone.opacity(0.1))).child(div().flex_none().w(px(44.)).pr_2().text_right().text_color(colors.muted_foreground).child(number.unwrap_or(0).to_string())).child(div().flex_1().min_w_0().child(SharedString::from(line.text.replace('\t', "    "))))
        });
        v_flex()
            .w_full()
            .rounded(px(8.))
            .border_1()
            .border_color(colors.border)
            .overflow_hidden()
            .child(h_flex().px_3().py_1().gap_2().bg(colors.accent).text_xs().child(div().font_weight(FontWeight::MEDIUM).child(format!("{}:{}", excerpt.path, excerpt.start))).child(div().min_w_0().truncate().text_color(colors.muted_foreground).child(excerpt.caption.clone())))
            .when(lines.is_empty(), |card| card.child(muted("These lines are not in the loaded diff.", cx).text_xs().px_3().py_2()))
            .child(v_flex().font_family(cx.theme().mono_font_family.clone()).text_size(px(12.)).line_height(px(19.)).children(rows))
            .into_any_element()
    }

    fn render_stop(&self, index: usize, stop: &Stop, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let title = format!("{}. {}", index + 1, stop.title);
        let excerpts: Vec<_> = stop.excerpts.iter().map(|excerpt| self.render_excerpt(excerpt, cx)).collect();
        let files = stop.files.iter().enumerate().map(|(at, file)| {
            let path = file.path.clone();
            h_flex()
                .gap_2()
                .child(Button::new(ElementId::Name(format!("stop-{index}-file-{at}").into())).ghost().xsmall().icon(IconName::File).label(file.path.clone()).tooltip("Show in the diff").on_click(cx.listener(move |this, _, _, cx| {
                    this.select_tab(super::Tab::Code, cx);
                    this.diff.update(cx, |diff, cx| diff.reveal(&path, cx));
                })))
                .children(file.note.clone().map(|note| muted(note, cx).text_xs()))
        });
        let files: Vec<_> = files.collect();
        let notes: Vec<_> = stop.notes.iter().enumerate().map(|(at, note)| v_flex().gap_1().child(div().text_sm().font_weight(FontWeight::MEDIUM).child(format!("{} · {}:{}", note.title, note.path, note.line))).child(self.prose.draw(format!("stop-{index}-note-{at}"), &note.body, window, cx))).collect();
        let questions = stop.questions.iter().enumerate().map(|(at, question)| {
            let text = question.clone();
            Button::new(ElementId::Name(format!("stop-{index}-question-{at}").into())).outline().small().icon(IconName::MessageSquare).label(question.clone()).tooltip("Ask this in a thread").on_click(cx.listener(move |this, _, _, cx| this.ask_question(&text, cx)))
        });
        let questions: Vec<_> = questions.collect();
        v_flex()
            .w_full()
            .gap_3()
            .child(h_flex().gap_2().child(div().id(("stop", index)).role(Role::Heading).aria_level(3).aria_label(title.clone()).text_base().font_weight(FontWeight::SEMIBOLD).child(title)).children(stop.attention.as_ref().map(|attention| chip(attention.kind.as_str(), Some("#f59e0b"), cx))))
            .child(self.prose.draw(format!("stop-{index}"), &stop.summary, window, cx))
            .children(stop.attention.as_ref().map(|attention| h_flex().items_start().gap_2().text_sm().child(Icon::new(IconName::TriangleAlert).size_4().flex_none().text_color(amber(cx))).child(div().min_w_0().child(attention.note.clone()))))
            .children(excerpts)
            .children(notes)
            .children(files)
            .when(!questions.is_empty(), |stop| stop.child(v_flex().items_start().gap_1().child(muted("Worth asking", cx).text_xs()).children(questions)))
            .into_any_element()
    }

    pub(super) fn render_guide(&self, detail: &Detail, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        if let Some(error) = &self.guide.error {
            return failure("guide-failed", error.clone(), cx, cx.listener(|this, _, _, cx| this.load_guide(cx))).into_any_element();
        }
        let Some(result) = self.guide.value.clone() else { return empty("Loading the guide…", "", cx).into_any_element() };
        if self.is_writing() {
            return empty("Writing a review guide", "Reading the change...", cx).into_any_element();
        }
        let write = |label: &'static str| Button::new("write-guide").primary().small().label(label).loading(self.guide.is_loading).disabled(self.guide.is_loading).on_click(cx.listener(|this, _, _, cx| this.write_guide(cx)));
        let failed = match &result.run {
            Some(Run::Failed(run)) => Some(run.detail.clone()),
            _ => None,
        };
        let Some(guide) = result.guide else {
            let page = match failed {
                Some(detail) => empty("The guide could not be written", detail, cx).child(div().pt_3().child(write("Try again"))),
                None => empty("No review guide yet", "An agent reads the change and walks you through it, in the order it is best read.", cx).child(div().pt_3().child(write("Write guide"))),
            };
            return page.into_any_element();
        };
        let stale = result.current_head_sha.as_ref().or(detail.head_sha.as_ref()).is_some_and(|head| *head != guide.head_sha);
        let rewrite = Button::new("rewrite").outline().small().label("Rewrite").loading(self.guide.is_loading).on_click(cx.listener(|this, _, _, cx| this.write_guide(cx)));
        let stops: Vec<_> = guide.stops.iter().enumerate().map(|(index, stop)| self.render_stop(index, stop, window, cx)).collect();
        v_flex()
            .w_full()
            .gap_6()
            .child(h_flex().gap_3().child(muted(if stale { "Written before the latest push.".to_owned() } else { format!("Written {}", ago(&guide.generated_at)) }, cx).flex_1()).child(rewrite))
            .children(failed.map(|failed| muted(failed, cx).text_color(cx.theme().danger)))
            .children(stops)
            .into_any_element()
    }
}
