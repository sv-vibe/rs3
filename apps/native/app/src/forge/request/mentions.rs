use super::{Request, ask};
use gpui_kit::{
    component::{Sizable as _, button::Button, h_flex, input::TextareaState},
    *,
};
use rs3_core::forge::{list::fold, query::mention};
use rs3_wire::methods::PullRequestsFilterOptions;
use serde_json::json;
use std::time::Duration;

#[derive(Default)]
pub(super) struct Mentions {
    input: Option<Entity<TextareaState>>,
    choices: Vec<String>,
    search: Option<Task<()>>,
}

impl Request {
    pub(super) fn complete(&mut self, input: &Entity<TextareaState>, cx: &mut Context<Self>) {
        self.mentions = Mentions::default();
        if !self.detail.value.as_ref().is_some_and(|detail| detail.capabilities.mentions == Some(true)) {
            return;
        }
        let state = input.read(cx);
        let text = state.value();
        let Some(range) = mention(&text, state.cursor()) else { return };
        let query = text[range][1..].chars().take(100).collect::<String>();
        self.mentions.input = Some(input.clone());
        self.mentions.search = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(Duration::from_millis(200)).await;
            let Ok(answer) = this.update(cx, |page, cx| {
                let mut input = json!({ "kind": "authors", "projectId": page.target.project });
                if !query.is_empty() { input["query"] = json!(query); }
                ask::<PullRequestsFilterOptions>(&page.live, &page.target.environment, input, cx)
            }) else { return };
            let Ok(answer) = answer.await else { return };
            let needle = fold(&query);
            let _ = this.update(cx, |page, cx| {
                page.mentions.choices = answer.authors.into_iter()
                    .filter(|person| fold(&person.login).contains(&needle) || person.name.as_ref().is_some_and(|name| fold(name).contains(&needle)))
                    .take(8).map(|person| person.login).collect();
                cx.notify();
            });
        }));
    }

    pub(super) fn suggestions(&self, input: &Entity<TextareaState>, cx: &mut Context<Self>) -> Option<Div> {
        if self.mentions.input.as_ref() != Some(input) || self.mentions.choices.is_empty() { return None; }
        let buttons = self.mentions.choices.iter().enumerate().map(|(index, login)| {
            let input = input.clone();
            let token = format!("@{login}");
            Button::new(("mention", index)).small().outline().label(token.clone()).on_click(cx.listener(move |this, _, window, cx| {
                input.update(cx, |state, cx| {
                    let text = state.value();
                    let Some(range) = mention(&text, state.cursor()) else { return };
                    let suffix = if text[range.end..].is_empty() || text[range.end..].starts_with('\n') { " " } else { "" };
                    state.set_selected_range(range, cx);
                    state.replace(format!("{token}{suffix}"), window, cx);
                });
                input.focus_handle(cx).focus(window, cx);
                this.mentions = Mentions::default();
                cx.notify();
            }))
        });
        Some(h_flex().flex_wrap().gap_1().children(buttons.collect::<Vec<_>>()))
    }
}
