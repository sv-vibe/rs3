//! The pages that take the place of the conversation, merge requests and issues, and the usage dialog.
pub(crate) mod api;
mod diff;
mod issue;
mod issues;
mod lines;
mod link;
pub use link::link_dialog;
pub mod linked;
mod prose;
mod request;
mod requests;
pub mod tab;
mod usage;
pub use usage::{Usage, limit};
pub mod widgets;

use crate::{live::Live, model::Model, settings::look, theme::TOPBAR_HEIGHT};
pub use api::{IssueTarget, Target};
use gpui_kit::{
    assets::IconName,
    component::{
        button::{Button, ButtonVariants as _},
        h_flex, v_flex,
    },
    prelude::FluentBuilder as _,
    *,
};
use issue::Issue;
use issues::Issues;
use request::Request;
use requests::Requests;

actions!(forge, [GoBack, Refresh]);

#[derive(Clone, Debug, PartialEq)]
pub enum Page {
    Requests,
    Request(Target),
    Issues,
    Issue(IssueTarget),
}

impl Page {
    pub const LISTS: [(Page, &'static str, IconName, &'static str); 2] = [
        (Page::Requests, "Pull requests", IconName::GitPullRequestArrow, "action:pull-requests"),
        (Page::Issues, "Issues", IconName::CircleDot, "action:issues"),
    ];

    /// The list this page belongs to.
    fn list(&self) -> Page {
        match self {
            Page::Request(_) => Page::Requests,
            Page::Issue(_) => Page::Issues,
            page => page.clone(),
        }
    }
}

pub enum Event {
    Go(Page),
    OpenThread(SharedString),
    Prepared { thread: SharedString, text: String },
    /// Start a thread in a project with this written in its message box.
    StartThread { project: SharedString, text: String },
}

pub fn init(cx: &mut App) {
    crate::keys::local("forge:back", "alt+arrowleft", "Forge", GoBack, cx);
    crate::keys::local("forge:refresh", "mod+r", "Forge", Refresh, cx);
    usage::init(cx);
}

/// One page and the way back from it.
pub struct Forge {
    live: Entity<Live>,
    model: Entity<Model>,
    page: Page,
    back: Vec<Page>,
    requests: Option<Entity<Requests>>,
    issues: Option<Entity<Issues>>,
    request: Option<Entity<Request>>,
    issue: Option<Entity<Issue>>,
    focus: FocusHandle,
    /// The thread list is hidden, so the header has the button that shows it.
    pub is_alone: bool,
}

impl EventEmitter<Event> for Forge {}

impl Forge {
    pub fn new(live: Entity<Live>, model: Entity<Model>, page: Page, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let mut this = Self { live, model, page: page.clone(), back: vec![], requests: None, issues: None, request: None, issue: None, focus: cx.focus_handle(), is_alone: false };
        this.show(page, window, cx);
        this
    }

    pub fn page(&self) -> &Page {
        &self.page
    }

    pub fn go(&mut self, page: Page, window: &mut Window, cx: &mut Context<Self>) {
        if page == self.page {
            return self.refresh(window, cx);
        }
        self.back.push(std::mem::replace(&mut self.page, page.clone()));
        self.show(page, window, cx);
    }

    fn go_back(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // A page that was opened directly still has its list to go back to.
        let page = self.back.pop().unwrap_or_else(|| self.page.list());
        self.page = page.clone();
        self.show(page, window, cx);
    }

    fn show(&mut self, page: Page, window: &mut Window, cx: &mut Context<Self>) {
        self.request = None;
        self.issue = None;
        let (live, model) = (self.live.clone(), self.model.clone());
        match page {
            Page::Requests => {
                let list = self.requests.get_or_insert_with(|| {
                    let list = cx.new(|cx| Requests::new(live, model, window, cx));
                    cx.subscribe_in(&list, window, Self::pass).detach();
                    list
                });
                list.clone().update(cx, |list, cx| list.focus(window, cx));
            }
            Page::Issues => {
                let list = self.issues.get_or_insert_with(|| {
                    let list = cx.new(|cx| Issues::new(live, model, window, cx));
                    cx.subscribe_in(&list, window, Self::pass).detach();
                    list
                });
                list.clone().update(cx, |list, cx| list.focus(window, cx));
            }
            Page::Request(target) => {
                let request = cx.new(|cx| Request::new(live, model, target, window, cx));
                cx.subscribe_in(&request, window, Self::pass).detach();
                request.focus_handle(cx).focus(window, cx);
                self.request = Some(request);
            }
            Page::Issue(target) => {
                let issue = cx.new(|cx| Issue::new(live, model, target, window, cx));
                cx.subscribe_in(&issue, window, Self::pass).detach();
                issue.focus_handle(cx).focus(window, cx);
                self.issue = Some(issue);
            }
        }
        cx.notify();
    }

    fn pass<T: EventEmitter<Event>>(&mut self, _: &Entity<T>, event: &Event, window: &mut Window, cx: &mut Context<Self>) {
        match event {
            Event::Go(page) => self.go(page.clone(), window, cx),
            Event::OpenThread(thread) => cx.emit(Event::OpenThread(thread.clone())),
            Event::Prepared { thread, text } => cx.emit(Event::Prepared { thread: thread.clone(), text: text.clone() }),
            Event::StartThread { project, text } => cx.emit(Event::StartThread { project: project.clone(), text: text.clone() }),
        }
    }

    pub fn refresh(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        match &self.page {
            Page::Requests => drop(self.requests.as_ref().map(|list| list.update(cx, |list, cx| list.refresh(cx)))),
            Page::Issues => drop(self.issues.as_ref().map(|list| list.update(cx, |list, cx| list.refresh(cx)))),
            Page::Request(_) => drop(self.request.as_ref().map(|request| request.update(cx, |request, cx| request.refresh(cx)))),
            Page::Issue(_) => drop(self.issue.as_ref().map(|issue| issue.update(cx, |issue, cx| issue.refresh(cx)))),
        }
    }

    pub fn title(&self) -> SharedString {
        match &self.page {
            Page::Request(target) => format!("{} !{}", target.repository, target.number).into(),
            Page::Issue(target) => format!("{} #{}", target.scope, target.key).into(),
            page => Page::LISTS.iter().find(|(list, ..)| list == page).map_or("", |(_, label, ..)| label).into(),
        }
    }
}

impl Focusable for Forge {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for Forge {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let is_list = self.page.list() == self.page;
        let title = self.title();
        let list = (!is_list).then(|| self.page.list()).and_then(|list| Page::LISTS.into_iter().find(|(page, ..)| *page == list)).map(|(page, label, ..)| (page, label));
        let body = match &self.page {
            Page::Requests => self.requests.clone().map(Into::into),
            Page::Issues => self.issues.clone().map(Into::into),
            Page::Request(_) => self.request.clone().map(Into::into),
            Page::Issue(_) => self.issue.clone().map(Into::<AnyView>::into),
        };
        v_flex()
            .id("forge")
            .key_context("Forge")
            .track_focus(&self.focus)
            .on_action(cx.listener(|this, _: &GoBack, window, cx| this.go_back(window, cx)))
            .on_action(cx.listener(|this, _: &Refresh, window, cx| this.refresh(window, cx)))
            .size_full()
            .child(
                h_flex()
                    .flex_none()
                    .h(px(TOPBAR_HEIGHT))
                    .pl(px(if self.is_alone { 10. } else { 20. }))
                    .pr(px(12.) + crate::titlebar::controls_width(window, cx))
                    .relative()
                    .children(crate::titlebar::handle(window))
                    .gap_2()
                    .when(self.is_alone, |bar| bar.child(crate::titlebar::control(crate::sidebar::collapse_button(cx).on_click(|_, window, cx| crate::keys::run("sidebar.toggle", window, cx)))))
                    .when(!is_list || !self.back.is_empty(), |bar| bar.child(crate::titlebar::control(look::icon_button("back", IconName::ArrowLeft, "Back").tooltip_with_action("Back", &GoBack, Some("Forge")).on_click(cx.listener(|this, _, window, cx| this.go_back(window, cx)))).ml(px(if self.is_alone { 0. } else { -6. }))))
                    .children(list.map(|(page, label)| {
                        h_flex().occlude().flex_none().gap_2().child(Button::new("list").ghost().h(px(28.)).px_1().ml(px(-4.)).child(look::crumb(label, false, cx)).on_click(cx.listener(move |this, _, window, cx| this.go(page.clone(), window, cx)))).child(look::slash(cx))
                    }))
                    .child(div().id("page-title").role(Role::Heading).aria_level(1).aria_label(title.clone()).min_w_0().child(look::crumb(title, true, cx))),
            )
            .child(div().flex_1().min_h_0().children(body))
    }
}
