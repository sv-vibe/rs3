//! A merge request as a tab beside the conversation.
use super::{Event, Page, Refresh, Target, request::Request};
use crate::{app::Shell, live::Live, model::{Model, split}, panel::{Kind, Panel, TabView, ThreadKey}};
use gpui_kit::{assets::IconName, component::Icon, *};
use rs3_core::panel::Surface;
use rs3_wire::generated::{ThreadLinkedPullRequest, ThreadPullRequestLink};
use serde_json::{Value, json};
use std::rc::Rc;

const NAME: &str = "pull-request";

struct Tab {
    request: Entity<Request>,
}

impl Focusable for Tab {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.request.focus_handle(cx)
    }
}

impl TabView for Tab {
    fn title(&self, cx: &App) -> SharedString {
        format!("#{}", self.request.read(cx).target().number).into()
    }

    fn icon(&self, cx: &App) -> Icon {
        let (icon, tone) = self.request.read(cx).mark(cx);
        Icon::new(icon).text_color(tone)
    }
}

impl Render for Tab {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div().size_full().pt_3().key_context("Forge").on_action(cx.listener(|this, _: &Refresh, _, cx| this.request.update(cx, |request, cx| request.refresh(cx)))).child(self.request.clone())
    }
}

/// The tab of one merge request. `data` names its project, host, repository, number and address.
pub fn surface(data: Value) -> Surface {
    let text = |key: &str| data[key].as_str().unwrap_or_default().to_lowercase();
    Surface::new(format!("{NAME}:{}:{}:{}", text("host"), text("repository"), data["number"]), NAME, data)
}

fn target(thread: &str, surface: &Surface) -> Target {
    let text = |key: &str| surface.text(key).unwrap_or_default().to_owned();
    Target {
        environment: surface.text("environmentId").unwrap_or(split(thread).0).to_owned().into(),
        project: text("projectId"),
        host: text("host"),
        repository: text("repository"),
        number: surface.data.get("number").and_then(Value::as_i64).unwrap_or_default(),
    }
}

/// The merge request of a thread: the one it was given, that of its branch, or the first it links.
fn linked(live: &Live, thread: &str) -> Option<Surface> {
    let remote = live.remote(thread)?;
    let state = remote.shell.lock().unwrap();
    let thread = state.shell()?.threads.iter().find(|held| held.id == split(thread).1)?;
    let one = |link: &ThreadLinkedPullRequest| {
        let host = link.url.split_once("://").and_then(|(_, rest)| rest.split('/').next()).unwrap_or_default();
        json!({ "projectId": link.project_id, "host": host, "repository": link.repository, "number": link.number, "url": link.url })
    };
    let first = |link: &ThreadPullRequestLink| json!({ "projectId": thread.project_id, "host": link.host, "repository": link.repository, "number": link.number, "url": link.url });
    let given = thread.linked_pull_request.iter().chain(&thread.branch_pull_request).flatten().next().map(one);
    given.or_else(|| thread.pull_requests.iter().flatten().next().map(first)).map(surface)
}

pub fn register(panel: &Entity<Panel>, live: Entity<Live>, model: Entity<Model>, cx: &mut Context<Shell>) {
    let shell = cx.weak_entity();
    let (asked, chosen) = (live.clone(), live.clone());
    panel.update(cx, |panel, _| panel.register(Kind {
        name: NAME,
        label: "Pull request",
        icon: IconName::GitPullRequest,
        letter: Some('P'),
        refused: Rc::new(move |thread, cx| linked(asked.read(cx), thread).is_none().then(|| "No pull request on this branch yet.".into())),
        new: Rc::new(move |thread, cx| linked(chosen.read(cx), thread).unwrap_or_else(|| Surface::single(NAME))),
        build: Rc::new(move |thread: &ThreadKey, surface, window, cx| {
            let request = cx.new(|cx| Request::new(live.clone(), model.clone(), target(thread, surface), window, cx));
            let shell = shell.clone();
            Rc::new(cx.new(|cx| {
                cx.observe(&request, |_, _, cx| cx.notify()).detach();
                cx.subscribe_in(&request, window, move |_, _, event: &Event, window, cx| {
                    let _ = shell.update(cx, |shell, cx| match event {
                        // Another merge request opens in a tab of its own.
                        Event::Go(Page::Request(target)) => shell.show_beside(surface_of(target), window, cx),
                        Event::Go(page) => shell.show_page(page.clone(), window, cx),
                        event => shell.hear_forge(event, window, cx),
                    });
                })
                .detach();
                Tab { request }
            }))
        }),
    }));
}

fn surface_of(target: &Target) -> Surface {
    surface(target.with(json!({ "environmentId": target.environment.as_ref() })))
}
