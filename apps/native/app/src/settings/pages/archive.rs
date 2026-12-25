//! Archived threads: bring one back, or delete it.
use super::providers::report;
use crate::{
    live::new_id,
    settings::{Event, Settings, dialogs::confirm, rows::{Line, note, problem, section}, rpc::{ArchivedThreads, Dispatch}, time},
};
use crate::settings::look::{self, Sizes as _};
use gpui_kit::{
    assets::IconName,
    component::{
        Disableable as _, Sizable as _,
        button::{Button, ButtonVariants as _},
        h_flex,
        input::{Input, InputEvent, InputState},
    },
    *,
};
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet};

const PAGE: usize = 50;

#[derive(Default)]
pub struct State {
    asked: HashSet<String>,
    found: HashMap<String, Result<Value, String>>,
    query: Option<(Entity<InputState>, Subscription)>,
    shown: usize,
}

pub fn refresh(this: &mut Settings, cx: &mut Context<Settings>) {
    let ready: Vec<String> = this.hub.read(cx).remotes.iter().filter(|remote| remote.is_connected() && remote.config.is_some()).map(|remote| remote.id.clone()).collect();
    for id in ready {
        if this.pages.archive.asked.insert(id.clone()) {
            load(this, id, cx);
        }
    }
}

fn load(this: &Settings, id: String, cx: &mut Context<Settings>) {
    let work = this.hub.read(cx).call::<ArchivedThreads>(&id, json!({}), cx);
    cx.spawn(async move |this, cx| {
        let result = work.await;
        let _ = this.update(cx, |this, cx| {
            this.pages.archive.found.insert(id, result);
            cx.notify();
        });
    })
    .detach();
}

pub fn render(this: &mut Settings, window: &mut Window, cx: &mut Context<Settings>) -> Vec<AnyElement> {
    if this.pages.archive.query.is_none() {
        let state = cx.new(|cx| InputState::new(window, cx).placeholder("Search archived threads"));
        let typing = cx.subscribe(&state, |this, _, event, cx| if matches!(event, InputEvent::Change) {
            this.pages.archive.shown = PAGE;
            cx.notify();
        });
        this.pages.archive.query = Some((state, typing));
        this.pages.archive.shown = PAGE;
    }
    let Some((input, _)) = &this.pages.archive.query else { return vec![] };
    let input = input.clone();
    let query = input.read(cx).value().trim().to_lowercase();
    let state = &this.pages.archive;
    let many = this.hub.read(cx).remotes.len() > 1;
    let mut problems = Vec::new();
    // Newest first, over all environments.
    let mut threads: Vec<(String, String, String, Value)> = Vec::new();
    for remote in &this.hub.read(cx).remotes {
        match state.found.get(&remote.id) {
            Some(Ok(found)) => {
                let name = |id: &Value| found["projects"].as_array().into_iter().flatten().find(|project| project["id"] == *id).and_then(|project| project["title"].as_str()).unwrap_or("Unknown project").to_owned();
                threads.extend(found["threads"].as_array().into_iter().flatten().filter(|thread| !thread["archivedAt"].is_null()).map(|thread| (remote.id.clone(), remote.label.to_string(), name(&thread["projectId"]), thread.clone())));
            }
            Some(Err(why)) => problems.push(problem(format!("{}: {why}", remote.label), cx)),
            None if remote.is_connected() => problems.push(note(format!("Loading archived threads on {}…", remote.label), cx)),
            None => problems.push(note(format!("{} is offline. Its archived threads show once it is connected.", remote.label), cx)),
        }
    }
    let total = threads.len();
    threads.retain(|(_, label, project, thread)| query.split_whitespace().all(|word| format!("{} {project} {label}", thread["title"].as_str().unwrap_or_default()).to_lowercase().contains(word)));
    threads.sort_by(|a, b| b.3["archivedAt"].as_str().cmp(&a.3["archivedAt"].as_str()));
    let left = threads.len().saturating_sub(state.shown);
    let mut rows = problems;
    if total == 0 && rows.is_empty() {
        return vec![look::empty(IconName::Archive, "No archived threads", "Threads you archive stay here and can be restored at any time.", cx).pt(px(160.)).into_any_element()];
    }
    if threads.is_empty() && total > 0 {
        rows.push(note("No matching archived threads", cx));
    }
    rows.extend(threads.into_iter().take(this.pages.archive.shown).map(|(environment, label, project, thread)| {
        let id = thread["id"].as_str().unwrap_or_default().to_owned();
        let title = thread["title"].as_str().unwrap_or("Untitled").to_owned();
        let may = this.hub.read(cx).remote(&environment).is_some_and(|remote| remote.is_connected() && remote.may("orchestration:operate"));
        let place = if many { format!("{project} · {label} · Archived {}", time::ago(&thread["archivedAt"])) } else { format!("{project} · Archived {}", time::ago(&thread["archivedAt"])) };
        let key: SharedString = format!("{environment}/{id}").into();
        let (back, gone, name) = ((environment.clone(), id.clone()), (environment, id.clone()), title.clone());
        Line::new(format!("archived-{id}"), title.clone(), place)
            .control(
                h_flex()
                    .gap_1()
                    .child(Button::new("open").ghost().sm().label("Open").accessibility_label(format!("Open {title}")).on_click(cx.listener(move |_, _, _, cx| cx.emit(Event::OpenThread(key.clone())))))
                    .child(Button::new("unarchive").outline().sm().icon(IconName::RotateCcw).label("Unarchive").disabled(!may).accessibility_label(format!("Unarchive {title}")).on_click(cx.listener(move |this, _, _, cx| act(this, &back.0, &back.1, "thread.unarchive", "Failed to unarchive thread", cx))))
                    .child(Button::new("delete").ghost().small().icon(IconName::Trash).tooltip("Delete").disabled(!may).accessibility_label(format!("Delete {title}")).on_click(cx.listener(move |_, _, window, cx| {
                        let (view, gone) = (cx.entity(), gone.clone());
                        confirm(format!("Delete thread \"{name}\"?"), "This permanently clears conversation history for this thread.", "Delete", move |_, cx| view.update(cx, |this, cx| act(this, &gone.0, &gone.1, "thread.delete", "Failed to delete thread", cx)), window, cx);
                    }))),
            )
            .into_any_element()
    }));
    if left > 0 {
        rows.push(h_flex().justify_center().py_2().child(Button::new("more").ghost().sm().label(format!("Show {} more", left.min(PAGE))).on_click(cx.listener(|this, _, _, cx| {
            this.pages.archive.shown += PAGE;
            cx.notify();
        }))).into_any_element());
    }
    let search = div().w(px(240.)).child(Input::new(&input).small().min_h(px(28.)).cleanable(true).aria_label("Search archived threads")).into_any_element();
    vec![section("Archived threads", (total > 0).then_some(search), rows, cx)]
}

fn act(this: &mut Settings, environment: &str, thread: &str, kind: &'static str, title: &'static str, cx: &mut Context<Settings>) {
    let work = this.hub.read(cx).call::<Dispatch>(environment, json!({ "type": kind, "commandId": new_id(), "threadId": thread }), cx);
    let (environment, thread) = (environment.to_owned(), thread.to_owned());
    let work = cx.spawn(async move |this, cx| {
        let result = work.await;
        if result.is_ok() {
            let _ = this.update(cx, |this: &mut Settings, _| {
                if let Some(Ok(found)) = this.pages.archive.found.get_mut(&environment)
                    && let Some(threads) = found["threads"].as_array_mut()
                {
                    threads.retain(|held| held["id"] != thread.as_str());
                }
            });
        }
        result
    });
    report(work, title, |_| {}, cx);
}
