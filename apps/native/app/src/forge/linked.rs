use super::{Event, IssueTarget, Page, Refresh, api::command, issue::Issue, link_dialog, tab, widgets::{keep, kept, told}};
use crate::{app::Shell, live::{Live, on_thread}, model::{Change, Model, split}, panel::{Kind, Panel, TabView}};
use gpui_kit::{
    assets::IconName,
    component::{ActiveTheme as _, Icon, Sizable as _, button::{Button, ButtonVariants as _}, h_flex, menu::{DropdownMenu as _, PopupMenuItem}, v_flex},
    prelude::FluentBuilder as _,
    *,
};
use rs3_core::{forge::{link::Repository, linked::{self, Line, Sort}}, panel::Surface};
use rs3_wire::generated::{PullRequestState as State, ThreadIssueLink, ThreadPullRequestLink as Link, ThreadPullRequestLinkSource as Source};
use serde_json::{Value, json};
use std::rc::Rc;

const NAME: &str = "pull-requests";
const UNAVAILABLE: &str = "No linked items available.";
const ROW_HEIGHT: f32 = 56.;
const OPERATE: &str = "orchestration:operate";

pub fn surface() -> Surface { Surface::single(NAME) }

pub fn issue_surface(link: &ThreadIssueLink, environment: &str) -> Surface {
    let encode = |text: &str| text.bytes().map(|b| {
        if b.is_ascii_alphanumeric() || b"-_.!~*'()".contains(&b) { (b as char).to_string() } else { format!("%{b:02X}") }
    }).collect::<String>();
    let host = link.host.to_lowercase();
    let id = format!("issue:{}:{}:{}:{}:{}:{}", encode(environment), encode(&link.project_id), link.tracker, encode(&host), encode(&link.scope.to_lowercase()), encode(&link.key));
    Surface::new(id, "issue", json!({
        "environmentId": environment, "projectId": link.project_id, "tracker": link.tracker,
        "host": host, "scope": link.scope, "key": link.key, "url": link.url,
    }))
}

struct IssueTab {
    issue: Entity<Issue>,
    title: SharedString,
}

impl Focusable for IssueTab {
    fn focus_handle(&self, cx: &App) -> FocusHandle { self.issue.focus_handle(cx) }
}

impl TabView for IssueTab {
    fn title(&self, _: &App) -> SharedString { self.title.clone() }
    fn icon(&self, _: &App) -> Icon { Icon::new(IconName::CircleDot) }
}

impl Render for IssueTab {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div().size_full().pt_3().key_context("Forge").on_action(cx.listener(|this, _: &Refresh, _, cx| this.issue.update(cx, |issue, cx| issue.refresh(cx)))).child(self.issue.clone())
    }
}

pub fn register(panel: &Entity<Panel>, live: Entity<Live>, model: Entity<Model>, cx: &mut Context<Shell>) {
    let shell = cx.weak_entity();
    let (asked, source, followed, owner) = (live.clone(), live.clone(), model.clone(), shell.clone());
    panel.update(cx, |panel, _| {
        panel.register(Kind {
            name: NAME, label: "Linked items", icon: IconName::Link, letter: Some('L'),
            refused: Rc::new(move |key, cx| data(&asked, key, cx).is_none().then(|| UNAVAILABLE.into())),
            new: Rc::new(|_, _| surface()),
            build: Rc::new(move |key, _, _window, cx| {
                let (live, key, shell) = (source.clone(), key.clone(), owner.clone());
                let view = cx.new(|cx| {
                    cx.subscribe(&followed, |this: &mut Linked, _, change, cx| match change {
                        Change::Details(key) if *key == this.key => this.reload(cx),
                        Change::Threads | Change::Environments => this.reload(cx),
                        _ => {}
                    }).detach();
                    let sort = saved_sort(&live, cx);
                    let mut view = Linked { shell, data: None, lines: vec![], sort, live, key, focus: cx.focus_handle(), scroll: UniformListScrollHandle::new() };
                    view.reload(cx);
                    view
                });
                Rc::new(view)
            }),
        });
        panel.register(Kind {
            name: "issue", label: "Issue", icon: IconName::CircleDot, letter: None,
            refused: Rc::new(|_, _| Some("Open a linked issue first.".into())),
            new: Rc::new(|_, _| Surface::single("issue")),
            build: Rc::new(move |thread, surface, window, cx| {
                let text = |name| surface.text(name).unwrap_or_default().to_owned();
                let key = text("key");
                let title = if key.bytes().all(|b| b.is_ascii_digit()) { format!("#{key}") } else { key.clone() };
                let target = IssueTarget { environment: surface.text("environmentId").unwrap_or(split(thread).0).to_owned().into(), project: text("projectId"), tracker: text("tracker"), host: text("host"), scope: text("scope"), key };
                let issue = cx.new(|cx| Issue::new(live.clone(), model.clone(), target, window, cx));
                let shell = shell.clone();
                Rc::new(cx.new(|cx| {
                    cx.observe(&issue, |_, _, cx| cx.notify()).detach();
                    cx.subscribe_in(&issue, window, move |_, _, event: &Event, window, cx| {
                        let shell = shell.clone();
                        let event = match event {
                            Event::Go(page) => Event::Go(page.clone()),
                            Event::OpenThread(thread) => Event::OpenThread(thread.clone()),
                            Event::Prepared { thread, text } => Event::Prepared { thread: thread.clone(), text: text.clone() },
                            Event::StartThread { project, text } => Event::StartThread { project: project.clone(), text: text.clone() },
                        };
                        window.defer(cx, move |window, cx| {
                            let _ = shell.update(cx, |shell, cx| match &event {
                                Event::Go(Page::Request(target)) => shell.show_beside(tab::surface(target.with(json!({"environmentId": target.environment}))), window, cx),
                                Event::Go(page) => shell.show_page(page.clone(), window, cx),
                                event => shell.hear_forge(event, window, cx),
                            });
                        });
                    }).detach();
                    IssueTab { issue, title: title.into() }
                }))
            }),
        });
    });
}

#[derive(PartialEq)]
struct Data {
    project: String,
    repositories: Vec<Repository>,
    issues: Vec<ThreadIssueLink>,
    links: Vec<Link>,
    may: bool,
    offers_issues: bool,
    watch: bool,
    start_watch: bool,
    configured: bool,
}

fn data(live: &Entity<Live>, key: &str, cx: &App) -> Option<Data> {
    let remote = live.read(cx).remote(key)?;
    let may = remote.may(OPERATE);
    let watch = remote.can("threadPullRequestWatch");
    let offers_issues = remote.can("issues");
    let configured = remote.facts.lock().unwrap().capabilities.is_object();
    let state = remote.shell.lock().unwrap();
    let shell = state.shell()?;
    let thread = shell.threads.iter().find(|thread| thread.id == split(key).1)?;
    let links = thread.pull_requests.clone().unwrap_or_else(|| thread.linked_pull_request.iter().flatten().map(|old| Link {
        host: old.url.split_once("://").and_then(|(_, rest)| rest.split('/').next()).unwrap_or("unknown").to_lowercase(),
        repository: old.repository.clone(), number: old.number, url: old.url.clone(),
        source: Source::Manual, linked_at: "1970-01-01T00:00:00.000Z".into(), snapshot: None, stack: None,
        ended_watch: None, repository_web_url: None, review_target: None, watch: None,
    }).collect());
    let start_watch = thread.archived_at.is_none() && thread.settled_at.is_none()
        && !thread.settled_override.as_ref().is_some_and(|value| value.as_str() == "settled")
        && thread.lineage.relationship_to_parent.as_ref().is_none_or(|value| value.as_str() != "subagent");
    let mut repositories: Vec<_> = shell.projects.iter().filter_map(|project| {
        let identity = project.repository_identity.as_ref()?.as_ref()?;
        Repository::from_identity(project.id.clone(), identity)
    }).collect();
    repositories.sort_by_key(|repo| repo.project != thread.project_id);
    Some(Data { project: thread.project_id.clone(), repositories, issues: thread.issues.clone().unwrap_or_default(), links, may, offers_issues, watch, start_watch, configured })
}

fn saved_sort(live: &Entity<Live>, cx: &App) -> Sort {
    let saved = kept(live, "linked-items", "sort", cx);
    Sort::ALL.into_iter().find(|sort| saved.as_str() == Some(sort.key())).unwrap_or(Sort::Updated)
}

fn sort_label(sort: Sort) -> &'static str {
    match sort { Sort::Ready => "Merge readiness", Sort::Blocked => "Blocked on me", Sort::Updated => "Recently updated", Sort::Number => "Number" }
}

struct Linked {
    shell: WeakEntity<Shell>,
    live: Entity<Live>,
    key: SharedString,
    data: Option<Data>,
    lines: Vec<Line>,
    sort: Sort,
    focus: FocusHandle,
    scroll: UniformListScrollHandle,
}

impl Focusable for Linked {
    fn focus_handle(&self, _: &App) -> FocusHandle { self.focus.clone() }
}

impl TabView for Linked {
    fn title(&self, _: &App) -> SharedString { "Linked items".into() }
    fn icon(&self, _: &App) -> Icon { Icon::new(IconName::Link) }
}

impl Linked {
    fn open(&self, surface: Surface, window: &mut Window, cx: &mut Context<Self>) {
        let shell = self.shell.clone();
        window.defer(cx, move |window, cx| {
            let _ = shell.update(cx, |shell, cx| shell.show_beside(surface, window, cx));
        });
    }

    fn reload(&mut self, cx: &mut Context<Self>) {
        let next = data(&self.live, &self.key, cx);
        if self.data == next { return; }
        if self.data.as_ref().map(|d| &d.links) != next.as_ref().map(|d| &d.links) {
            self.lines = next.as_ref().map_or_else(Vec::new, |data| linked::lines(&data.links, self.sort));
        }
        self.data = next;
        cx.notify();
    }

    fn mutate(&self, kind: &str, input: Value, window: &mut Window, cx: &App) {
        let (env, thread) = split(&self.key);
        let Some(remote) = self.live.read(cx).remote(&self.key) else { return };
        if !remote.may(OPERATE)
            || (kind == "thread.issue.unlink" && !remote.can("issues"))
            || (kind == "thread.pull-request.watch" && !remote.can("threadPullRequestWatch"))
        { return; }
        let answer = command(&self.live, env, on_thread(kind, thread, input), cx);
        window.spawn(cx, async move |cx| {
            if let Err(error) = answer.await {
                let _ = cx.update(|window, cx| told("Could not update linked items", error, true, window, cx));
            }
        }).detach();
    }

    fn link_button(&self, cx: &mut Context<Self>) -> Button {
        Button::new("link-merge-request").outline().xsmall().icon(IconName::Plus).label("Link merge request")
            .on_click(cx.listener(|this, _, window, cx| link_dialog(&this.live, &this.key, window, cx)))
    }

    fn sort_button(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let view = cx.weak_entity();
        let active = self.sort;
        Button::new("sort-linked-items").outline().xsmall().label("Sort").accessibility_label(format!("Sort merge requests, {}", sort_label(active)))
            .dropdown_menu_with_anchor(Anchor::TopRight, move |menu, _, _| Sort::ALL.into_iter().fold(menu, |menu, sort| {
                let view = view.clone();
                menu.item(PopupMenuItem::new(sort_label(sort)).checked(sort == active).on_click(move |_, _, cx| {
                    let _ = view.update(cx, |this, cx| {
                        keep(&this.live, "linked-items", "sort".into(), json!(sort.key()), cx);
                        this.sort = sort;
                        this.lines = this.data.as_ref().map_or_else(Vec::new, |data| linked::lines(&data.links, sort));
                        this.scroll.scroll_to_item(0, ScrollStrategy::Top);
                        cx.notify();
                    });
                }))
            }))
    }

    fn issue_row(&self, index: usize, issue: &ThreadIssueLink, data: &Data, cx: &mut Context<Self>) -> AnyElement {
        let target = issue_surface(issue, split(&self.key).0);
        let url = issue.url.clone();
        let offers = data.offers_issues;
        let row = item_button(("linked-issue", index), IconName::CircleDot, issue.title.clone(), format!("{} · {}", issue.display_key, issue.scope), cx.theme().muted_foreground, cx)
            .on_click(cx.listener(move |this, _, window, cx| if offers { this.open(target.clone(), window, cx); } else { super::prose::open(&url, cx); }));
        let view = cx.weak_entity();
        let url = issue.url.clone();
        let input = json!({"tracker": issue.tracker, "host": issue.host, "scope": issue.scope, "key": issue.key});
        let unlink = data.may && offers;
        h_flex().id(("issue-row", index)).role(Role::ListItem).w_full().h(px(ROW_HEIGHT)).gap_1().child(row).child(menu_button(format!("Actions for {}", issue.display_key)).dropdown_menu_with_anchor(Anchor::TopRight, move |menu, _, _| {
            let (url, view, input) = (url.clone(), view.clone(), input.clone());
            menu.item(PopupMenuItem::new("Copy link").on_click(move |_, _, cx| cx.write_to_clipboard(ClipboardItem::new_string(url.clone()))))
                .when(unlink, |menu| menu.item(PopupMenuItem::new("Unlink from thread").on_click(move |_, window, cx| {
                    let _ = view.update(cx, |this, cx| this.mutate("thread.issue.unlink", input.clone(), window, cx));
                })))
        })).into_any_element()
    }

    fn request_row(&self, line: &Line, data: &Data, cx: &mut Context<Self>) -> AnyElement {
        let link = &data.links[line.index];
        let colors = cx.theme().colors;
        let (state, tone) = match &link.snapshot {
            Some(s) if s.state == State::Merged => ("Merged", colors.primary),
            Some(s) if s.state == State::Closed => ("Closed", colors.danger),
            Some(s) if s.is_draft => ("Draft", colors.muted_foreground),
            Some(_) => ("Open", colors.success),
            None => ("Not read yet", colors.muted_foreground),
        };
        let title = link.snapshot.as_ref().map_or_else(|| format!("Merge request !{}", link.number), |s| s.title.clone());
        let mut meta = format!("!{} · {state}", link.number);
        if let Some(checks) = link.snapshot.as_ref().and_then(|s| s.checks_state.as_ref().and_then(Option::as_ref)) {
            let label = match checks.as_str() { "passing" => "Checks passing", "pending" => "Checks running", "failing" => "Checks failing", _ => "No checks" };
            meta.push_str(&format!(" · {label}"));
        }
        if link.watch.is_some() { meta.push_str(" · Watching"); }
        if line.size > 1 { meta.push_str(&format!(" · Stack {}/{}", line.position + 1, line.size)); }
        let mut on_host = data.repositories.iter().filter(|repo| repo.host.eq_ignore_ascii_case(&link.host));
        let project = on_host.clone().find(|repo| repo.path.eq_ignore_ascii_case(&link.repository))
            .or_else(|| on_host.next()).map_or(&data.project, |repo| &repo.project);
        let target = tab::surface(json!({"projectId": project, "host": link.host, "repository": link.repository, "number": link.number, "url": link.url}));
        let row = item_button(("linked-request", line.index), IconName::GitPullRequest, title, format!("{meta}\n{}", link.repository), tone, cx)
            .on_click(cx.listener(move |this, _, window, cx| this.open(target.clone(), window, cx)));
        let input = json!({"host": link.host, "repository": link.repository, "number": link.number});
        let watching = link.watch.is_some();
        let can_watch = data.may && data.watch && link.snapshot.as_ref().is_none_or(|s| s.state == State::Open) && (watching || data.start_watch);
        let unlink = data.may && data.configured;
        let unlink_label = if link.source == Source::Stack { "Dismiss from thread" } else { "Unlink from thread" };
        let view = cx.weak_entity();
        let url = link.url.clone();
        h_flex().id(("request-row", line.index)).role(Role::ListItem).w_full().h(px(ROW_HEIGHT)).gap_1().pl(px((line.depth.min(3) * 7) as f32)).child(row)
            .child(menu_button(format!("Actions for merge request !{}", link.number)).dropdown_menu_with_anchor(Anchor::TopRight, move |menu, _, _| {
                let (url, unlink_input, unlink_view, watch_view) = (url.clone(), input.clone(), view.clone(), view.clone());
                let watch_input = super::api::merge(input.clone(), json!({"watching": !watching}));
                menu.item(PopupMenuItem::new("Copy link").on_click(move |_, _, cx| cx.write_to_clipboard(ClipboardItem::new_string(url.clone()))))
                    .when(can_watch, |menu| menu.item(PopupMenuItem::new(if watching { "Stop watching" } else { "Watch for changes" }).on_click(move |_, window, cx| {
                        let _ = watch_view.update(cx, |this, cx| this.mutate("thread.pull-request.watch", watch_input.clone(), window, cx));
                    })))
                    .when(unlink, |menu| menu.item(PopupMenuItem::new(unlink_label).on_click(move |_, window, cx| {
                        let _ = unlink_view.update(cx, |this, cx| this.mutate("thread.pull-request.unlink", unlink_input.clone(), window, cx));
                    })))
            })).into_any_element()
    }
}

fn menu_button(label: String) -> Button {
    Button::new("linked-item-actions").ghost().xsmall().icon(IconName::Ellipsis).flex_none().accessibility_label(label)
}

fn heading(title: &'static str, cx: &App) -> AnyElement {
    div().id(title).role(Role::Heading).aria_level(2).text_xs().text_color(cx.theme().muted_foreground).child(title).into_any_element()
}

pub fn item_button(id: impl Into<ElementId>, icon: IconName, title: String, meta: String, tone: Hsla, cx: &App) -> Button {
    let muted = cx.theme().muted_foreground;
    let label = format!("{title}, {}", meta.replace('\n', ", "));
    Button::new(id).ghost().h_full().min_w_0().flex_1().px_2().tooltip(label.clone()).accessibility_label(label)
        .child(h_flex().w_full().min_w_0().gap_2().child(Icon::new(icon).size_4().flex_none().text_color(tone))
            .child(v_flex().flex_1().min_w_0().text_left().child(div().truncate().child(title))
                .children(meta.lines().map(|line| div().truncate().text_xs().text_color(muted).child(line.to_owned())).collect::<Vec<_>>())))
}

impl Render for Linked {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let root = v_flex().size_full().track_focus(&self.focus).px_2().on_key_down(cx.listener(|this, event: &KeyDownEvent, _, cx| {
            let scroll = this.scroll.0.borrow().base_handle.clone();
            let offset = scroll.offset();
            let page = scroll.bounds().size.height;
            let limit = scroll.max_offset().y;
            let y = match event.keystroke.key.as_str() {
                "pageup" => offset.y + page,
                "pagedown" => offset.y - page,
                _ => return,
            };
            scroll.set_offset(point(offset.x, y.clamp(-limit, px(0.))));
            cx.stop_propagation();
            cx.notify();
        }));
        let Some(data) = self.data.as_ref() else { return root.child(super::widgets::empty(UNAVAILABLE, "", cx)); };
        let may_link = data.may && data.configured;
        if self.lines.is_empty() && data.issues.is_empty() {
            return root.justify_center().items_center().gap_2()
                .child(super::widgets::empty("No linked merge requests", "Merge requests the agent opens from this thread land here. Link one yourself from a URL or a number.", cx))
                .when(may_link, |root| root.child(self.link_button(cx)));
        }
        let issues = data.issues.len();
        let requests = self.lines.len();
        let chains = self.lines.iter().filter(|line| line.position == 0).count();
        let count = issues + requests + usize::from(issues > 0) + usize::from(requests > 0);
        let list = uniform_list("linked-items-list", count, cx.processor(move |this, range: std::ops::Range<usize>, _, cx| {
            let Some(data) = &this.data else { return vec![] };
            range.map(|index| {
                if issues > 0 && index == 0 {
                    return h_flex().w_full().h(px(ROW_HEIGHT)).px_2().child(heading("Issues", cx)).into_any_element();
                }
                if issues > 0 && index <= issues { return this.issue_row(index, &data.issues[index - 1], data, cx); }
                let index = index - issues - usize::from(issues > 0);
                if index == 0 {
                    return h_flex().w_full().h(px(ROW_HEIGHT)).px_2().justify_between().child(heading("Merge requests", cx))
                        .when(chains > 1, |row| row.child(crate::titlebar::control(this.sort_button(cx)))).into_any_element();
                }
                this.request_row(&this.lines[index - 1], data, cx)
            }).collect::<Vec<_>>()
        })).track_scroll(&self.scroll).size_full();
        let open = self.lines.iter().filter(|line| data.links[line.index].snapshot.as_ref().is_none_or(|s| s.state == State::Open)).count();
        let synced = self.lines.iter().filter_map(|line| data.links[line.index].snapshot.as_ref())
            .max_by_key(|s| rs3_core::forge::list::time(&s.synced_at)).map(|s| super::widgets::ago(&s.synced_at));
        let mut counts = if requests > 0 { format!("{requests} linked · {open} open") } else { String::new() };
        if let Some(synced) = synced { counts.push_str(&format!(" · synced {synced}")); }
        root.child(div().id("linked-items").role(Role::List).aria_label("Linked items").flex_1().min_h_0().child(list))
            .child(h_flex().flex_none().min_w_0().justify_between().gap_1().py_2().border_t_1().border_color(cx.theme().border)
                .child(div().min_w_0().truncate().text_xs().text_color(cx.theme().muted_foreground).child(counts))
                .when(may_link, |row| row.child(self.link_button(cx))))
    }
}
