//! The list of issues of every connected server.
use super::{
    Event, Page,
    api::{IssueTarget, ask},
    lines::{self, AnyIcon, Choose, Line, Lines, Section, Views, nothing, page, tool, views_button},
    prose,
    requests::{any_of, connected, labels_menu, one_of, sort_menu},
    widgets::{failure, green, login, muted, violet},
};
use crate::{
    live::Live,
    model::{Change, Model},
    settings::look::{Sizes as _, stacked},
};
use gpui_kit::{
    assets::IconName,
    component::{
        Disableable as _, Icon, Side,
        button::Button,
        input::{InputEvent, InputState},
        list::{List, ListState},
        menu::{DropdownMenu as _, PopupMenu, PopupMenuItem},
    },
    *,
};
use rs3_wire::{
    generated::{Category, IssueInvolvement as Involvement, IssueListEntry as Entry, IssueListResult, IssueListSort as Sort, IssueListState as ListedState},
    methods::{IssuesCandidates, IssuesList},
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet, HashMap, HashSet},
    rc::Rc,
    time::Duration,
};

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct View {
    query: String,
    state: ListedState,
    involvement: Involvement,
    sort: Sort,
    labels: Vec<String>,
    assignee: Option<String>,
    /// `<environment>/<project>`.
    project: Option<String>,
    hidden_projects: Vec<String>,
    host: Option<String>,
}

impl Default for View {
    fn default() -> Self {
        Self { query: String::new(), state: ListedState::Open, involvement: Involvement::All, sort: Sort::Updated, labels: vec![], assignee: None, project: None, hidden_projects: vec![], host: None }
    }
}

const STATES: [(ListedState, &str, IconName); 3] = [(ListedState::Open, "Open", IconName::CircleDot), (ListedState::Closed, "Closed", IconName::CircleCheck), (ListedState::All, "All", IconName::Layers)];
const INVOLVEMENTS: [(Involvement, &str, IconName); 4] = [(Involvement::All, "Everyone", IconName::Users), (Involvement::Assigned, "Assigned to me", IconName::UserCheck), (Involvement::Authored, "Opened by me", IconName::PenLine), (Involvement::Mentioned, "Mentioning me", IconName::AtSign)];
const DEBOUNCE: Duration = Duration::from_millis(300);
const LIMIT: i64 = 50;

/// What one server has answered so far.
struct Held {
    first: IssueListResult,
    entries: Vec<Entry>,
    cursors: BTreeMap<String, String>,
}

pub struct Issues {
    live: Entity<Live>,
    model: Entity<Model>,
    search: Entity<InputState>,
    list: Entity<ListState<Lines>>,
    view: View,
    views: Views<View>,
    held: Vec<(String, Held)>,
    rows: HashMap<SharedString, (String, Entry)>,
    labels: BTreeSet<String>,
    people: BTreeSet<String>,
    error: Option<SharedString>,
    reading: usize,
    reads: Vec<Task<()>>,
    more: Option<Task<()>>,
    wait: Option<Task<()>>,
    connected: Vec<SharedString>,
    /// Scopes whose labels and people were asked for.
    asked: HashSet<String>,
}

impl EventEmitter<Event> for Issues {}

impl Issues {
    pub fn new(live: Entity<Live>, model: Entity<Model>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let views: Views<View> = Views::new(live.clone(), "issues", cx);
        let view = views.last(cx).unwrap_or_default();
        let search = cx.new(|cx| InputState::new(window, cx).placeholder("Search issues").default_value(view.query.clone()));
        cx.subscribe(&search, |this, search, event, cx| if matches!(event, InputEvent::Change) {
            let typed = search.read(cx).value().to_string();
            this.wait = Some(cx.spawn(async move |this, cx| {
                cx.background_executor().timer(DEBOUNCE).await;
                let _ = this.update(cx, |this, cx| this.change(|view| view.query = typed, cx));
            }));
        })
        .detach();
        let page = cx.entity().downgrade();
        let menu: lines::RowMenu = Rc::new(move |menu, key, _, cx| match page.upgrade() {
            Some(page) => row_menu(menu, page, key, cx),
            None => menu,
        });
        let list = cx.new(|cx| ListState::new(Lines::new(menu), window, cx).searchable(false));
        cx.subscribe(&list, |this, _, event: &lines::Event, cx| match event {
            lines::Event::Open(key) => this.open(key, cx),
            lines::Event::More => this.load_more(cx),
        })
        .detach();
        cx.subscribe(&model, |this, model, change, cx| if matches!(change, Change::Environments) {
            let connected = connected(model.read(cx));
            if connected != this.connected {
                this.read(false, cx);
            }
        })
        .detach();
        let mut this = Self { live, model, search, list, view, views, held: vec![], rows: HashMap::new(), labels: BTreeSet::new(), people: BTreeSet::new(), error: None, reading: 0, reads: vec![], more: None, wait: None, connected: vec![], asked: HashSet::new() };
        this.read(false, cx);
        this
    }

    pub fn focus(&self, window: &mut Window, cx: &mut App) {
        self.search.focus_handle(cx).focus(window, cx);
    }

    fn open(&self, key: &SharedString, cx: &mut Context<Self>) {
        if let Some((environment, entry)) = self.rows.get(key) {
            cx.emit(Event::Go(Page::Issue(target(environment, entry))));
        }
    }

    fn change(&mut self, change: impl FnOnce(&mut View), cx: &mut Context<Self>) {
        let old = self.view.clone();
        change(&mut self.view);
        if old != self.view {
            self.views.note(&self.view, cx);
            self.read(false, cx);
        }
    }

    fn show(&mut self, view: View, window: &mut Window, cx: &mut Context<Self>) {
        self.search.update(cx, |search, cx| search.set_value(view.query.clone(), window, cx));
        self.change(|held| *held = view, cx);
    }

    fn choose(&mut self, choice: Choose<View>, window: &mut Window, cx: &mut Context<Self>) {
        match choice {
            Choose::Show(view) => self.show(view, window, cx),
            Choose::Changed => cx.notify(),
        }
    }

    pub fn refresh(&mut self, cx: &mut Context<Self>) {
        self.read(true, cx);
    }

    fn input(&self, environment: &str) -> Value {
        let text = self.view.query.trim();
        let mut input = json!({ "state": self.view.state, "involvement": self.view.involvement, "sort": self.view.sort, "limit": LIMIT });
        if !text.is_empty() {
            input["query"] = text.chars().take(200).collect::<String>().trim().into();
        }
        if !self.view.labels.is_empty() {
            input["labels"] = json!(self.view.labels);
        }
        if let Some(assignee) = &self.view.assignee {
            input["assignee"] = assignee.clone().into();
        }
        if let Some(host) = &self.view.host {
            input["host"] = host.clone().into();
        }
        if let Some((_, project)) = self.view.project.as_deref().map(crate::model::split) {
            input["projectId"] = project.into();
        }
        let hidden: Vec<&str> = self.view.hidden_projects.iter().map(|project| crate::model::split(project)).filter(|(held, _)| *held == environment).map(|(_, project)| project).collect();
        if !hidden.is_empty() {
            input["excludeProjectIds"] = json!(hidden);
        }
        input
    }

    fn read(&mut self, again: bool, cx: &mut Context<Self>) {
        self.connected = connected(self.model.read(cx));
        (self.more, self.error) = (None, None);
        let project = self.view.project.as_deref().map(|project| crate::model::split(project).0.to_owned());
        let places: Vec<_> = self
            .connected
            .iter()
            .filter(|environment| project.as_deref().is_none_or(|held| held == environment.as_ref()))
            .filter(|environment| self.live.read(cx).remote(&format!("{environment}/")).is_some_and(|remote| remote.can("issues")))
            .cloned()
            .collect();
        self.held.clear();
        self.reading = places.len();
        self.reads = places
            .into_iter()
            .map(|environment| {
                let mut input = self.input(&environment);
                if again {
                    input["refresh"] = true.into();
                }
                let answer = ask::<IssuesList>(&self.live, &environment, input, cx);
                cx.spawn(async move |this, cx| {
                    let answer = answer.await;
                    let _ = this.update(cx, |this, cx| {
                        this.reading = this.reading.saturating_sub(1);
                        match answer {
                            Ok(answer) => {
                                this.held.retain(|(held, _)| *held != environment.as_ref());
                                this.held.push((environment.to_string(), Held { entries: answer.entries.clone(), cursors: answer.next_cursors.clone().into_iter().collect(), first: answer }));
                            }
                            Err(error) => this.error = Some(error),
                        }
                        this.arrange(cx);
                        this.read_candidates(&environment, cx);
                    });
                })
            })
            .collect();
        self.arrange(cx);
    }

    fn load_more(&mut self, cx: &mut Context<Self>) {
        if self.more.is_some() || self.reading > 0 {
            return;
        }
        let asked: Vec<_> = self
            .held
            .iter()
            .filter(|(_, held)| !held.cursors.is_empty())
            .map(|(environment, held)| {
                let mut input = self.input(environment);
                input["cursors"] = json!(held.cursors);
                let answer = ask::<IssuesList>(&self.live, environment, input, cx);
                let environment = environment.clone();
                async move { (environment, answer.await) }
            })
            .collect();
        self.more = Some(cx.spawn(async move |this, cx| {
            let answers = futures::future::join_all(asked).await;
            let _ = this.update(cx, |this, cx| {
                this.more = None;
                for (environment, answer) in answers {
                    match answer {
                        Ok(answer) => {
                            let Some((_, held)) = this.held.iter_mut().find(|(held, _)| *held == environment) else { continue };
                            let known: HashSet<String> = held.entries.iter().map(|entry| entry.url.clone()).collect();
                            held.entries.extend(answer.entries.into_iter().filter(|entry| !known.contains(&entry.url)));
                            held.cursors = answer.next_cursors.into_iter().collect();
                        }
                        Err(error) => this.error = Some(error),
                    }
                }
                this.arrange(cx);
            });
        }));
        self.arrange(cx);
    }

    /// Labels and people to filter by, of the scopes that are listed.
    fn read_candidates(&mut self, environment: &str, cx: &mut Context<Self>) {
        let scopes: Vec<Value> = self
            .held
            .iter()
            .filter(|(held, _)| held == environment)
            .flat_map(|(_, held)| match &held.first.scopes {
                Some(scopes) => scopes.iter().map(|scope| json!(scope)).collect::<Vec<_>>(),
                None => held.entries.iter().map(|entry| json!({ "projectId": entry.project_id, "tracker": entry.tracker, "host": entry.host, "scope": entry.scope })).collect(),
            })
            .collect();
        for scope in scopes {
            if !self.asked.insert(format!("{environment} {} {}", scope["host"], scope["scope"])) || self.asked.len() > 20 {
                continue;
            }
            let answer = ask::<IssuesCandidates>(&self.live, environment, scope, cx);
            self.reads.push(cx.spawn(async move |this, cx| {
                let Ok(answer) = answer.await else { return };
                let _ = this.update(cx, |this, cx| {
                    this.labels.extend(answer.labels.into_iter().map(|label| label.name));
                    this.people.extend(answer.assignees.into_iter().map(|person| person.login));
                    cx.notify();
                });
            }));
        }
    }

    /// One section for each tracker, with every server's rows in the order of the view.
    fn arrange(&mut self, cx: &mut Context<Self>) {
        self.held.sort_by_key(|(env, _)| self.connected.iter().position(|held| held.as_ref() == env));
        let mut trackers: BTreeMap<String, (SharedString, SharedString, Vec<(String, Entry)>)> = BTreeMap::new();
        for (_, held) in &self.held {
            for tracker in &held.first.trackers {
                let name = if tracker.tracker == "gitlab" { "GitLab" } else { &tracker.tracker };
                trackers.entry(format!("{} {}", tracker.tracker, tracker.host.to_lowercase())).or_insert_with(|| (name.to_owned().into(), format!("· {} · {}", tracker.host, super::widgets::plural(tracker.project_count.max(0) as usize, "project")).into(), vec![]));
            }
        }
        let mut listed: HashSet<&str> = HashSet::new();
        let needle = rs3_core::forge::list::fold(self.view.query.trim());
        for (environment, held) in &self.held {
            for entry in &held.entries {
                let searches = held.first.trackers.iter().any(|tracker| tracker.host == entry.host && tracker.capabilities.as_ref().is_some_and(|can| can.search));
                let matches = needle.is_empty() || searches || rs3_core::forge::list::fold(&entry.title).contains(&needle) || entry.display_key.to_lowercase().contains(&needle);
                if matches && listed.insert(&entry.url)
                    && let Some((_, _, rows)) = trackers.get_mut(&format!("{} {}", entry.tracker, entry.host.to_lowercase()))
                {
                    rows.push((environment.clone(), entry.clone()));
                }
            }
        }
        let by_date = |(_, entry): &(String, Entry)| std::cmp::Reverse(rs3_core::forge::list::time(if self.view.sort == Sort::Created { &entry.created_at } else { &entry.updated_at }));
        self.rows.clear();
        let mut sections = vec![];
        for (_, (title, detail, mut rows)) in trackers {
            rows.sort_by_key(by_date);
            let model = self.model.read(cx);
            let scopes = rows.iter().map(|(_, entry)| entry.scope.to_lowercase()).collect::<HashSet<_>>().len();
            let lines = rows.iter().map(|(environment, entry)| {
                let name = model.environments.iter().find(|held| held.id.as_ref() == environment && model.environments.len() > 1).map(|held| model.name(held));
                line(environment, scopes > 1, name, entry, cx)
            }).collect::<Vec<_>>();
            self.rows.extend(rows.into_iter().map(|(environment, entry)| (row_key(&environment, &entry), (environment, entry))));
            if !lines.is_empty() {
                sections.push(Section { icon: AnyIcon::GitLab, title, detail, lines });
            }
        }
        let busy = self.more.is_some();
        let more = (self.held.iter().any(|(_, held)| !held.cursors.is_empty()) && !sections.is_empty()).then(|| (if busy { "Loading…" } else { "Load more" }.into(), busy));
        self.list.update(cx, |list, cx| {
            (list.delegate_mut().sections, list.delegate_mut().more) = (sections, more);
            cx.notify();
        });
        cx.notify();
    }

    fn render_empty(&self, cx: &mut Context<Self>) -> Option<Div> {
        if !self.list.read(cx).delegate().sections.is_empty() {
            return None;
        }
        let mark = stacked(IconName::CircleDot, cx);
        if self.reading > 0 {
            return Some(nothing(mark, "Loading issues…", "", cx));
        }
        if self.error.is_some() {
            return Some(div());
        }
        if self.connected.is_empty() {
            return Some(nothing(mark, "Not connected", "Issues load once an environment is connected.", cx));
        }
        if self.held.iter().all(|(_, held)| held.first.trackers.is_empty()) {
            if self.view.hidden_projects.is_empty() {
                return Some(nothing(mark, "No trackers to read", "Add a project whose remote is on a supported tracker.", cx));
            }
            let all = Button::new("show-all").outline().sm().label("Show all projects").on_click(cx.listener(|this, _, _, cx| this.change(|view| view.hidden_projects.clear(), cx)));
            return Some(nothing(mark, "Every project is hidden", "", cx).child(all));
        }
        if let Some(tracker) = self.held.iter().flat_map(|(_, held)| &held.first.trackers).find(|tracker| !tracker.configured) {
            return Some(nothing(mark, format!("{} is not ready", tracker.host), tracker.detail.clone().unwrap_or_default(), cx));
        }
        if self.held.iter().any(|(_, held)| !held.first.errors.is_empty()) {
            return Some(nothing(mark, "Could not load issues", "", cx).child(Button::new("again").outline().sm().icon(IconName::RefreshCw).label("Try again").on_click(cx.listener(|this, _, _, cx| this.refresh(cx)))));
        }
        Some(nothing(mark, if self.view.query.trim().is_empty() { "No issues under these filters." } else { "Nothing matches that." }, "", cx))
    }
}

fn target(environment: &str, entry: &Entry) -> IssueTarget {
    IssueTarget { environment: environment.to_owned().into(), project: entry.project_id.clone(), tracker: entry.tracker.clone(), host: entry.host.clone(), scope: entry.scope.clone(), key: entry.key.clone() }
}

fn row_key(environment: &str, entry: &Entry) -> SharedString {
    format!("{environment}/{} {}", entry.project_id, entry.url).into()
}

fn line(environment: &str, shows_scope: bool, name: Option<SharedString>, entry: &Entry, cx: &App) -> Line {
    let closed = entry.state.category == Category::Closed;
    Line {
        key: row_key(environment, entry),
        icon: if closed { IconName::CircleCheck } else { IconName::CircleDot },
        tone: if closed { violet(cx) } else { green(cx) },
        state: if closed { "Closed" } else { "Open" },
        title: entry.title.clone().into(),
        number: entry.display_key.clone().into(),
        author: login(entry.author.as_ref()),
        places: shows_scope.then(|| entry.scope.clone().into()).into_iter().chain(name).collect(),
        labels: entry.labels.clone(),
        stat: (0, 0),
        people: entry.assignees.iter().map(|person| person.login.clone().into()).collect(),
        comments: entry.comment_count,
        status: None,
        at: entry.updated_at.clone(),
    }
}

fn row_menu(menu: PopupMenu, page: Entity<Issues>, key: SharedString, cx: &App) -> PopupMenu {
    let Some((environment, entry)) = page.read(cx).rows.get(&key).cloned() else { return menu };
    let (url, copied, hidden) = (entry.url.clone(), entry.url.clone(), format!("{environment}/{}", entry.project_id));
    let opened = page.clone();
    menu.item(PopupMenuItem::new("Open").on_click(move |_, _, cx| opened.update(cx, |page, cx| page.open(&key, cx))))
        .item(PopupMenuItem::new("Open on GitLab").on_click(move |_, _, cx| prose::open(&url, cx)))
        .item(PopupMenuItem::new("Copy link").on_click(move |_, _, cx| cx.write_to_clipboard(ClipboardItem::new_string(copied.clone()))))
        .separator()
        .item(PopupMenuItem::new(format!("Hide {}", entry.project_title)).on_click(move |_, _, cx| page.update(cx, |page, cx| page.change(|view| view.hidden_projects.push(hidden.clone()), cx))))
}

impl Focusable for Issues {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.search.focus_handle(cx)
    }
}

impl Render for Issues {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let view = self.view.clone();
        let count = usize::from(view.state != ListedState::Open) + usize::from(view.involvement != Involvement::All) + view.labels.len() + usize::from(view.assignee.is_some()) + usize::from(view.project.is_some()) + usize::from(!view.hidden_projects.is_empty()) + usize::from(view.host.is_some());
        let projects: Vec<(String, SharedString)> = self.model.read(cx).projects.iter().map(|project| (project.id.to_string(), project.title.clone())).collect();
        let hosts: BTreeSet<String> = self.held.iter().flat_map(|(_, held)| &held.first.trackers).map(|tracker| tracker.host.clone()).collect();
        let hosts: Vec<(String, SharedString)> = hosts.into_iter().map(|host| (host.clone(), host.into())).collect();
        let (labels, people) = (self.labels.clone(), self.people.clone());
        let entity = cx.entity();
        let (menu_page, menu_view) = (entity.clone(), view.clone());
        let filters = tool("filters", IconName::ListFilter, "Filters", count, cx).dropdown_menu_with_anchor(Anchor::TopRight, move |menu, window, cx| {
            let (page, view) = (&menu_page, &menu_view);
            let menu = one_of(menu, "State", page, &view.state, STATES.map(|(state, label, icon)| (state, label.into(), icon)).into(), |page: &mut Issues, state, _, cx| page.change(|view| view.state = state, cx), window, cx);
            let menu = one_of(menu, "Involvement", page, &view.involvement, INVOLVEMENTS.map(|(value, label, icon)| (value, label.into(), icon)).into(), |page: &mut Issues, value, _, cx| page.change(|view| view.involvement = value, cx), window, cx);
            let menu = one_of(menu, "Project", page, &view.project, any_of("All projects", IconName::FolderGit2, projects.clone()), |page: &mut Issues, value, _, cx| page.change(|view| view.project = value, cx), window, cx);
            let menu = if projects.is_empty() && view.hidden_projects.is_empty() { menu } else {
                let title = if view.hidden_projects.is_empty() { "Shown projects: All".to_owned() } else { format!("Shown projects: {} hidden", view.hidden_projects.len()) };
                let (page, projects, hidden) = (page.clone(), projects.clone(), view.hidden_projects.clone());
                menu.submenu_with_icon(Some(Icon::new(IconName::Eye)), title, window, cx, move |menu, _, _| {
                    projects.iter().fold(menu.max_h(px(360.)).scrollable(true).check_side(Side::Right), |menu, (id, title)| {
                        let (page, id, is_shown) = (page.clone(), id.clone(), !hidden.contains(id));
                        menu.item(PopupMenuItem::new(title.clone()).checked(is_shown).on_click(move |_, _, cx| page.update(cx, |page, cx| page.change(|view| if is_shown { view.hidden_projects.push(id.clone()) } else { view.hidden_projects.retain(|held| *held != id) }, cx))))
                    })
                })
            };
            let menu = labels_menu(menu.separator(), page, labels.iter().cloned().collect(), view.labels.clone(), |page: &mut Issues, names, _, cx| page.change(|view| view.labels = names, cx), window, cx);
            let menu = one_of(menu, "Assignee", page, &view.assignee, any_of("Anyone", IconName::UserRound, people.iter().map(|name| (name.clone(), name.clone().into()))), |page: &mut Issues, value, _, cx| page.change(|view| view.assignee = value, cx), window, cx);
            let reset = page.clone();
            menu.separator().item(PopupMenuItem::new("Clear filters").disabled(count == 0).on_click(move |_, window, cx| reset.update(cx, |page, cx| {
                let next = View { query: page.view.query.clone(), sort: page.view.sort.clone(), ..View::default() };
                page.show(next, window, cx);
            })))
        });
        let sorts = vec![(Sort::Updated, "Recently updated", IconName::Clock), (Sort::Created, "Newest", IconName::CalendarArrowDown)];
        let sort = sort_menu(entity.clone(), "Sort issues", view.sort.clone(), sorts, |page: &mut Issues, sort, cx| page.change(|view| view.sort = sort, cx), cx);
        let views = views_button(&self.views, entity.clone(), |page: &mut Issues| &mut page.views, self.view.clone(), ("issue", "Issues Assigned to Me"), Issues::choose, cx);
        let host = view.host.clone();
        let tracker = (hosts.len() > 1).then(|| {
            let held: SharedString = host.clone().map_or("All".into(), Into::into);
            tool("host", IconName::Plug2, held.clone(), 0, cx).accessibility_label(format!("Filter by tracker: {held}")).dropdown_menu_with_anchor(Anchor::TopLeft, move |menu, _, _| {
                any_of("All", IconName::Plug2, hosts.clone()).into_iter().fold(menu.check_side(Side::Right), |menu, (value, label, icon)| {
                    let page = entity.clone();
                    menu.item(PopupMenuItem::new(label).icon(icon).checked(value == host).on_click(move |_, _, cx| page.update(cx, |page, cx| page.change(|view| view.host = value.clone(), cx))))
                })
            })
        });
        let refresh = tool("refresh", IconName::RefreshCw, "", 0, cx).disabled(self.reading > 0).accessibility_label("Refresh issues").tooltip("Refresh").on_click(cx.listener(|this, _, _, cx| this.refresh(cx)));
        let error = self.error.clone().map(|error| failure("list-failed", error, cx, cx.listener(|this, _, _, cx| this.read(false, cx))));
        let failed: Vec<SharedString> = self.held.iter().flat_map(|(_, held)| &held.first.errors).map(|error| format!("{}: {}", error.project_title, error.message).into()).collect();
        let tools = [sort.into_any_element(), filters.into_any_element(), views.into_any_element()].into_iter().chain(tracker.map(IntoElement::into_any_element)).chain([refresh.into_any_element()]).collect();
        page(&self.search, "Search issues", tools, cx)
            .children(error)
            .children(failed.into_iter().map(|text| muted(text, cx).text_xs()))
            .child(match self.render_empty(cx) {
                Some(empty) => empty.flex_1().min_h_0().into_any_element(),
                None => div().flex_1().min_h_0().child(List::new(&self.list)).into_any_element(),
            })
    }
}
