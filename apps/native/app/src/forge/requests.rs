//! The list of merge requests of every connected server.
use super::{
    Event, Page,
    api::{Target, ask},
    lines::{self, AnyIcon, Choose, Line, Lines, Section, Views, nothing, page, tool, views_button},
    prose,
    widgets::{amber, branch, failure, green, login, muted, state, told},
};
use crate::{
    live::Live,
    model::{Change, Link, Model},
    settings::look::Sizes as _,
};
use gpui_kit::{
    assets::IconName,
    component::{
        ActiveTheme as _, Disableable as _, Icon, Side, WindowExt as _,
        button::{Button, ButtonVariant, ButtonVariants as _},
        h_flex,
        input::{InputEvent, InputState},
        list::{List, ListState},
        menu::{DropdownMenu as _, PopupMenu, PopupMenuItem},
    },
    *,
};
use rs3_core::forge::{
    list::{self, Group, Merged, Row, Sort},
    query,
};
use rs3_wire::{
    generated::{
        Checks, Draft, PullRequestAction as Action, PullRequestChecksState as ChecksState, PullRequestInvolvement as Involvement, PullRequestListEntry as Entry, PullRequestListFilters as Filters, PullRequestListResult,
        PullRequestListState as ListedState, PullRequestMergeability as Mergeability, PullRequestReviewDecision as Decision, PullRequestState as State, Review,
    },
    methods::{PullRequestsFilterOptions, PullRequestsInvalidate, PullRequestsList, PullRequestsListStats, PullRequestsRunAction},
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::{BTreeSet, HashMap},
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
    filters: Filters,
    /// `<environment>/<project>`.
    project: Option<String>,
    environment: Option<String>,
    host: Option<String>,
}

impl Default for View {
    fn default() -> Self {
        Self { query: String::new(), state: ListedState::Open, involvement: Involvement::All, sort: Sort::Ready, filters: Filters::default(), project: None, environment: None, host: None }
    }
}

const STATES: [(ListedState, &str, IconName); 4] = [(ListedState::All, "All", IconName::Layers), (ListedState::Open, "Open", IconName::GitPullRequest), (ListedState::Closed, "Closed", IconName::GitPullRequestClosed), (ListedState::Merged, "Merged", IconName::GitMerge)];
const INVOLVEMENTS: [(Involvement, &str, IconName); 3] = [(Involvement::All, "All", IconName::Layers), (Involvement::Reviewing, "Reviewing", IconName::Eye), (Involvement::Authored, "Authored", IconName::PenLine)];
const SORTS: [(Sort, &str, IconName); 7] = [
    (Sort::Ready, "Merge readiness", IconName::ListChecks),
    (Sort::Blocked, "Blocked on me", IconName::UserLock),
    (Sort::Updated, "Recently updated", IconName::Clock),
    (Sort::Newest, "Newest shown", IconName::CalendarArrowDown),
    (Sort::Oldest, "Oldest shown", IconName::CalendarArrowUp),
    (Sort::Largest, "Largest shown", IconName::Maximize2),
    (Sort::Smallest, "Smallest shown", IconName::Minimize2),
];
const DEBOUNCE: Duration = Duration::from_millis(250);

pub struct Requests {
    live: Entity<Live>,
    model: Entity<Model>,
    search: Entity<InputState>,
    pub list: Entity<ListState<Lines>>,
    view: View,
    views: Views<View>,
    /// Every page read so far, by environment.
    answers: Vec<(String, PullRequestListResult)>,
    merged: Merged,
    baseline: Vec<Row>,
    rows: HashMap<SharedString, Row>,
    stats: HashMap<String, (i64, i64)>,
    authors: BTreeSet<String>,
    labels: BTreeSet<String>,
    error: Option<SharedString>,
    /// Counts the reads that are under way. Answers for an earlier view are dropped with their task.
    reading: usize,
    has_answer: bool,
    reads: Vec<Task<()>>,
    more: Option<Task<()>>,
    wait: Option<Task<()>>,
    connected: Vec<SharedString>,
}

impl EventEmitter<Event> for Requests {}

impl Requests {
    pub fn new(live: Entity<Live>, model: Entity<Model>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let views: Views<View> = Views::new(live.clone(), "requests", cx);
        let view = views.last(cx).unwrap_or_default();
        let search = cx.new(|cx| InputState::new(window, cx).placeholder("Search pull requests, or label:bug").default_value(view.query.clone()));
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
            lines::Event::Open(key) => {
                if let Some(row) = this.rows.get(key) {
                    cx.emit(Event::Go(Page::Request(Target::of(row))));
                }
            }
            lines::Event::More => this.load_more(cx),
        })
        .detach();
        cx.subscribe(&model, |this, model, change, cx| if matches!(change, Change::Environments) {
            let connected = connected(model.read(cx));
            if connected != this.connected {
                this.baseline.clear();
                this.read(cx);
            }
        })
        .detach();
        let mut this = Self {
            live,
            model,
            search,
            list,
            view,
            views,
            answers: vec![],
            merged: Merged::default(),
            baseline: vec![],
            rows: HashMap::new(),
            stats: HashMap::new(),
            authors: BTreeSet::new(),
            labels: BTreeSet::new(),
            error: None,
            reading: 0,
            has_answer: false,
            reads: vec![],
            more: None,
            wait: None,
            connected: vec![],
        };
        this.read(cx);
        this
    }

    pub fn focus(&self, window: &mut Window, cx: &mut App) {
        self.search.focus_handle(cx).focus(window, cx);
    }

    fn change(&mut self, change: impl FnOnce(&mut View), cx: &mut Context<Self>) {
        let old = self.view.clone();
        change(&mut self.view);
        if old == self.view {
            return;
        }
        self.views.note(&self.view, cx);
        if (View { sort: self.view.sort, ..old.clone() }) == self.view {
            return self.arrange(cx);
        }
        // Host search can miss accented titles and partial words already on screen.
        if (View { query: self.view.query.clone(), ..old.clone() }) != self.view || query::parse(&self.view.query).text.is_empty() {
            self.baseline.clear();
        } else if old.query.is_empty() {
            self.baseline = std::mem::take(&mut self.merged.rows);
        }
        self.read(cx);
    }

    fn filter(&mut self, change: impl FnOnce(&mut Filters), window: &mut Window, cx: &mut Context<Self>) {
        let mut next = query::shown(&query::parse(&self.view.query), &self.view.filters);
        change(&mut next);
        let (text, filters) = query::change(&self.view.query, &self.view.filters, &next, false);
        self.show(View { query: text, filters, ..self.view.clone() }, window, cx);
    }

    fn show(&mut self, view: View, window: &mut Window, cx: &mut Context<Self>) {
        if view.query != self.view.query {
            self.search.update(cx, |search, cx| search.set_value(view.query.clone(), window, cx));
        }
        self.change(|held| *held = view, cx);
    }

    fn choose(&mut self, choice: Choose<View>, window: &mut Window, cx: &mut Context<Self>) {
        match choice {
            Choose::Show(view) => self.show(view, window, cx),
            Choose::Changed => cx.notify(),
        }
    }

    /// The servers this view reads, with what narrows it to one project there.
    fn places(&self) -> Vec<(SharedString, Option<String>)> {
        let project = self.view.project.as_deref().map(crate::model::split);
        let wanted = |environment: &&SharedString| project.is_none_or(|(held, _)| held == environment.as_ref()) && self.view.environment.as_deref().is_none_or(|held| held == environment.as_ref());
        self.connected.iter().filter(wanted).map(|environment| (environment.clone(), project.map(|(_, project)| project.to_owned()))).collect()
    }

    fn input(&self, project: Option<&String>, involvement: &Involvement) -> Value {
        let typed = query::parse(&self.view.query);
        let filters = query::bound(query::combine(&self.view.filters, &typed));
        let mut input = json!({ "state": self.view.state, "involvement": involvement });
        let mut add = |key: &str, value: Value| input[key] = value;
        if !typed.text.is_empty() {
            add("query", typed.text.into());
        }
        if filters != Filters::default() {
            add("filters", json!(filters));
        }
        if let Some(project) = project {
            add("projectId", project.clone().into());
        }
        if let Some(host) = &self.view.host {
            add("host", host.clone().into());
        }
        input
    }

    pub fn refresh(&mut self, cx: &mut Context<Self>) {
        let forget: Vec<_> = self.connected.iter().map(|environment| ask::<PullRequestsInvalidate>(&self.live, environment, json!({}), cx)).collect();
        self.stats.clear();
        self.baseline.clear();
        self.reading += 1;
        cx.notify();
        self.reads = vec![cx.spawn(async move |this, cx| {
            futures::future::join_all(forget).await;
            let _ = this.update(cx, |this, cx| this.read(cx));
        })];
    }

    /// Start with an empty set so a slow server cannot clear another server’s answer.
    fn read(&mut self, cx: &mut Context<Self>) {
        self.connected = connected(self.model.read(cx));
        (self.more, self.error) = (None, None);
        let places = self.places();
        self.reading = places.len();
        if query::parse(&self.view.query).authors_conflict {
            self.baseline.clear();
            (self.reading, self.has_answer) = (0, true);
            self.reads.clear();
            self.answers.clear();
            return self.arrange(cx);
        }
        self.answers.clear();
        self.arrange(cx);
        // A restored search has no previous page to match against. Fetch the
        // same first page as an interactive search, once for this scope.
        let baseline = if self.baseline.is_empty() && !query::parse(&self.view.query).text.is_empty() {
            places.iter().map(|(environment, project)| {
                let mut input = self.input(project.as_ref(), &self.view.involvement);
                input.as_object_mut().unwrap().remove("query");
                let answer = ask::<PullRequestsList>(&self.live, environment, input, cx);
                let environment = environment.clone();
                async move { (environment, answer.await) }
            }).collect::<Vec<_>>()
        } else { vec![] };
        self.reads = places
            .into_iter()
            .map(|(environment, project)| {
                let input = self.input(project.as_ref(), &self.view.involvement);
                let answer = ask::<PullRequestsList>(&self.live, &environment, input, cx);
                cx.spawn(async move |this, cx| {
                    let answer = answer.await;
                    let _ = this.update(cx, |this, cx| {
                        this.reading = this.reading.saturating_sub(1);
                        match answer {
                            Ok(answer) => {
                                let partial = answer.truncated && this.view.involvement == Involvement::All;
                                this.has_answer = true;
                                this.answers.push((environment.to_string(), answer));
                                if partial {
                                    this.read_own(&environment, project.as_ref(), cx);
                                }
                            }
                            Err(error) => this.error = Some(error),
                        }
                        this.arrange(cx);
                        this.read_options(&environment, cx);
                    });
                })
            })
            .collect();
        if !baseline.is_empty() {
            self.reading += 1;
            self.reads.push(cx.spawn(async move |this, cx| {
                let answers = futures::future::join_all(baseline).await;
                let _ = this.update(cx, |this, cx| {
                    this.reading = this.reading.saturating_sub(1);
                    this.baseline = list::merge(answers.iter().filter_map(|(env, result)| Some((env.as_ref(), result.as_ref().ok()?)))).rows;
                    this.arrange(cx);
                });
            }));
        }
        cx.notify();
    }

    /// One's own merge requests may be past the first page, but their groups come first.
    fn read_own(&mut self, environment: &SharedString, project: Option<&String>, cx: &mut Context<Self>) {
        for involvement in [Involvement::Authored, Involvement::Reviewing] {
            let answer = ask::<PullRequestsList>(&self.live, environment, self.input(project, &involvement), cx);
            let environment = environment.to_string();
            self.reads.push(cx.spawn(async move |this, cx| {
                let Ok(mut answer) = answer.await else { return };
                (answer.truncated, answer.next_cursors) = (false, Default::default());
                let _ = this.update(cx, |this, cx| {
                    this.answers.push((environment, answer));
                    this.arrange(cx);
                });
            }));
        }
    }

    fn load_more(&mut self, cx: &mut Context<Self>) {
        if self.more.is_some() || self.reading > 0 {
            return;
        }
        let places = self.places();
        let asked: Vec<_> = self
            .merged
            .cursors
            .iter()
            .map(|(environment, cursors)| {
                let project = places.iter().find(|(held, _)| held.as_ref() == environment).and_then(|(_, project)| project.as_ref());
                let mut input = self.input(project, &self.view.involvement);
                input["cursors"] = json!(cursors);
                let answer = ask::<PullRequestsList>(&self.live, environment, input, cx);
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
                            // The new page says where the next one starts.
                            for (_, held) in this.answers.iter_mut().filter(|(held, _)| *held == environment) {
                                (held.next_cursors, held.truncated) = (Default::default(), false);
                            }
                            this.answers.push((environment, answer));
                        }
                        Err(error) => this.error = Some(error),
                    }
                }
                this.arrange(cx);
            });
        }));
        self.arrange(cx);
    }

    /// Line counts come after the rows: a forge takes much longer for them.
    fn read_stats(&mut self, cx: &mut Context<Self>) {
        let mut wanted: HashMap<String, Vec<Value>> = HashMap::new();
        for row in &self.merged.rows {
            if row.entry.additions + row.entry.deletions == 0 && !self.stats.contains_key(&row.key()) {
                self.stats.insert(row.key(), (0, 0));
                wanted.entry(row.environment.clone()).or_default().push(Target::of(row).with(json!({})));
            }
        }
        for (environment, refs) in wanted {
            let answer = ask::<PullRequestsListStats>(&self.live, &environment, json!({ "refs": refs }), cx);
            self.reads.push(cx.spawn(async move |this, cx| {
                let Ok(answer) = answer.await else { return };
                let _ = this.update(cx, |this, cx| {
                    for stat in answer.stats {
                        let same = |row: &&Row| row.environment == environment && row.entry.project_id == stat.project_id && stat.host.as_ref().is_none_or(|host| row.entry.host.eq_ignore_ascii_case(host)) && row.entry.number == stat.number && row.entry.repository.eq_ignore_ascii_case(&stat.repository);
                        if let Some(key) = this.merged.rows.iter().find(same).map(Row::key) {
                            this.stats.insert(key, (stat.additions, stat.deletions));
                        }
                    }
                    this.arrange(cx);
                });
            }));
        }
    }

    /// Authors and labels to filter by that no listed row has.
    fn read_options(&mut self, environment: &str, cx: &mut Context<Self>) {
        if !self.labels.is_empty() {
            return;
        }
        for kind in ["labels", "authors"] {
            let answer = ask::<PullRequestsFilterOptions>(&self.live, environment, json!({ "kind": kind }), cx);
            self.reads.push(cx.spawn(async move |this, cx| {
                let Ok(answer) = answer.await else { return };
                let _ = this.update(cx, |this, cx| {
                    this.labels.extend(answer.labels.into_iter().map(|label| label.name));
                    this.authors.extend(answer.authors.into_iter().map(|author| author.login));
                    cx.notify();
                });
            }));
        }
    }

    /// Puts what was answered in the order of the view.
    fn arrange(&mut self, cx: &mut Context<Self>) {
        self.answers.sort_by_key(|(environment, _)| self.connected.iter().position(|held| held.as_ref() == environment));
        let mut merged = list::merge(self.answers.iter().map(|(environment, answer)| (environment.as_str(), answer)));
        for row in &mut merged.rows {
            if let Some(&(additions, deletions)) = self.stats.get(&row.key())
                && row.entry.additions + row.entry.deletions == 0
            {
                (row.entry.additions, row.entry.deletions) = (additions, deletions);
            }
        }
        self.merged = merged;
        self.read_stats(cx);
        let typed = query::parse(&self.view.query);
        let filters = query::combine(&self.view.filters, &typed);
        let viewers = &self.merged.viewers;
        let searched = |row: &Row| self.merged.providers.iter().any(|provider| provider.host == row.entry.host && provider.searches_on_host);
        let mut rows: Vec<Row> = self.merged.rows.iter().filter(|row| list::matches_filters(&row.entry, &filters, list::viewer(row, viewers).as_deref())).filter(|row| typed.text.is_empty() || searched(row) || list::matches_query(&row.entry, &typed.text)).cloned().collect();
        if !typed.text.is_empty() {
            list::rank_matches(&mut rows, &typed.text);
            let listed: BTreeSet<_> = rows.iter().map(|row| row.entry.url.as_str()).collect();
            let mut missed: Vec<_> = self.baseline.iter().filter(|row| {
                !listed.contains(row.entry.url.as_str()) && list::matches_query(&row.entry, &typed.text)
                    && list::matches_filters(&row.entry, &filters, list::viewer(row, viewers).as_deref())
            }).cloned().collect();
            list::rank_matches(&mut missed, &typed.text);
            rows.extend(missed);
        }
        let mut groups = if self.view.involvement == Involvement::All { list::group(rows, viewers) } else { vec![(Group::Others, rows)] };
        list::sort_groups(&mut groups, self.view.sort, !typed.text.is_empty(), |row| row.entry.additions + row.entry.deletions > 0, &self.view.involvement);
        let model = self.model.read(cx);
        let several = model.environments.len() > 1;
        let label = |environment: &str| model.environments.iter().find(|known| known.id.as_ref() == environment).map(|known| model.name(known));
        let bare = groups.len() == 1 && self.view.involvement != Involvement::All;
        let sections: Vec<Section> = groups
            .iter()
            .map(|(group, rows)| {
                let lines = rows.iter().map(|row| line(row, several.then(|| label(&row.environment)).flatten(), cx)).collect();
                let icon = match group {
                    Group::Authored => IconName::PenLine,
                    Group::ReviewRequested => IconName::Eye,
                    Group::Others => IconName::Users,
                };
                Section { icon: AnyIcon::Named(icon), title: if bare { "" } else { group.label() }.into(), detail: "".into(), lines }
            })
            .collect();
        self.rows = groups.iter().flat_map(|(_, rows)| rows).map(|row| (row.key().into(), row.clone())).collect();
        let busy = self.more.is_some();
        let more = (!self.merged.cursors.is_empty() && !sections.is_empty()).then(|| (if busy { "Loading more" } else { "Load more pull requests" }.into(), busy));
        let note = (self.merged.truncated && self.merged.cursors.is_empty() && !sections.is_empty()).then(|| "Narrow your search to find more pull requests.".into());
        self.list.update(cx, |list, cx| {
            let lines = list.delegate_mut();
            (lines.sections, lines.more, lines.note) = (sections, more, note);
            cx.notify();
        });
        cx.notify();
    }

    fn run(&mut self, key: SharedString, action: Action, window: &mut Window, cx: &mut Context<Self>) {
        let Some(target) = self.rows.get(&key).map(Target::of) else { return };
        // List entries have no commit SHA. Confirm a merge on the detail page.
        if action == Action::Merge {
            return cx.emit(Event::Go(Page::Request(target)));
        }
        let guard = format!("mr {} {}", target.key(), action.as_str());
        let Some(answer) = super::api::write::<PullRequestsRunAction>(&self.live, &target.environment, guard, target.with(json!({ "action": action, "replyWithSummary": true })), window, cx) else { return };
        cx.spawn_in(window, async move |this, cx| {
            let answer = answer.await;
            let _ = this.update_in(cx, |this, window, cx| match answer {
                Ok(key) => {
                    super::widgets::keep(&this.live, "unconfirmed", key, Value::Null, cx);
                    this.read(cx);
                }
                Err(error) if error == super::api::UNCONFIRMED => told("No confirmation received", error, true, window, cx),
                Err(error) => told("The action could not be completed", error, true, window, cx),
            });
        })
        .detach();
    }

    fn render_empty(&self, cx: &mut Context<Self>) -> Option<Div> {
        if self.rows.is_empty() && (self.reading > 0 || !self.has_answer && self.error.is_none() && !self.connected.is_empty()) {
            return Some(nothing(branch(cx), "Loading pull requests…", "", cx));
        }
        if self.list.read(cx).delegate().sections.iter().any(|section| !section.lines.is_empty()) || self.error.is_some() {
            return None;
        }
        if self.connected.is_empty() {
            return Some(nothing(branch(cx), "Not connected", "Pull requests load once an environment is connected.", cx));
        }
        if self.model.read(cx).projects.is_empty() {
            let add = Button::new("add-project").primary().sm().icon(IconName::Plus).label("Add project").on_click(|_, window, cx| crate::keys::run("action:add-project", window, cx));
            return Some(nothing(branch(cx), "No projects in this workspace", "Add a project, and the pull requests from its repository appear here.", cx).child(add));
        }
        if let Some(provider) = self.merged.providers.iter().find(|provider| !provider.configured) {
            return Some(nothing(branch(cx), format!("{} is not ready", provider.host), provider.detail.clone().unwrap_or_default(), cx));
        }
        let again = |label: &'static str| Button::new("again").outline().sm().icon(IconName::RefreshCw).label(label).disabled(self.reading > 0).on_click(cx.listener(|this, _, _, cx| this.refresh(cx)));
        if !self.merged.errors.is_empty() {
            return Some(nothing(branch(cx), "Pull requests unavailable", "", cx).child(again("Try again")));
        }
        let words = self.view.query.trim();
        if !words.is_empty() {
            let mut words: String = words.to_owned();
            if let Some((at, _)) = words.char_indices().nth(48) {
                words.truncate(at);
                words = format!("{}…", words.trim_end());
            }
            let clear = Button::new("clear").outline().sm().icon(IconName::Search).label("Clear search").on_click(cx.listener(|this, _, window, cx| {
                let view = View { query: String::new(), ..this.view.clone() };
                this.show(view, window, cx);
            }));
            let buttons = h_flex().flex_wrap().justify_center().gap_2().child(clear).child(again("Check again"));
            return Some(nothing(branch(cx), format!("Nothing matches “{words}”"), "The hosts were searched for it. Try fewer words, or search by number, author or branch.", cx).child(buttons));
        }
        if (View { sort: self.view.sort, ..View::default() }) != self.view {
            return Some(nothing(branch(cx), "Nothing under these filters", "Widen the state, involvement or project filter to see more.", cx).child(again("Check again")));
        }
        Some(nothing(branch(cx), "No pull requests", "Pull requests from every project in this workspace appear here.", cx).child(again("Check again")))
    }
}

pub fn connected(model: &Model) -> Vec<SharedString> {
    model.environments.iter().filter(|known| known.link == Link::Connected).map(|known| known.id.clone()).collect()
}

/// What an open merge request waits for, failing checks first.
fn status(entry: &Entry, cx: &App) -> Option<(IconName, SharedString, Hsla)> {
    let (faint, danger) = (cx.theme().muted_foreground, cx.theme().danger);
    if entry.state != State::Open {
        return None;
    }
    let (checks, review) = (entry.checks_state.as_ref(), entry.review_decision.as_ref());
    let (icon, text, tone) = match () {
        _ if checks == Some(&ChecksState::Failing) => (IconName::CircleX, "Checks failing".into(), danger),
        _ if entry.mergeability == Mergeability::Conflicting => (IconName::GitMergeConflict, if entry.base_branch.is_empty() { "Has conflicts".into() } else { format!("Conflicts with {}", entry.base_branch) }, danger),
        _ if review == Some(&Decision::ChangesRequested) => (IconName::UserRoundX, "Changes requested".into(), amber(cx)),
        _ if entry.is_draft => (IconName::GitPullRequestDraft, "Draft".into(), faint),
        _ if entry.viewer_review_requested => (IconName::Eye, "Your review".into(), faint),
        _ if checks == Some(&ChecksState::Pending) => (IconName::CircleDot, "Checks running".into(), amber(cx)),
        _ if review == Some(&Decision::ReviewRequired) => (IconName::UserRound, "Review required".into(), faint),
        _ if review == Some(&Decision::Approved) && checks == Some(&ChecksState::Passing) => (IconName::CircleCheck, "Ready to merge".into(), green(cx)),
        _ if review == Some(&Decision::Approved) => (IconName::UserCheck, "Approved".into(), green(cx)),
        _ if checks == Some(&ChecksState::Passing) => (IconName::CircleCheck, "Checks passing".into(), green(cx)),
        _ => return None,
    };
    Some((icon, text.into(), tone))
}

fn line(row: &Row, environment: Option<SharedString>, cx: &App) -> Line {
    let entry = &row.entry;
    let (icon, tone, state) = state(&entry.state, entry.is_draft, Some(&entry.mergeability), cx);
    Line {
        key: row.key().into(),
        icon,
        tone,
        state,
        title: entry.title.clone().into(),
        number: format!("#{}", entry.number).into(),
        author: login(entry.author.as_ref()),
        places: std::iter::once(entry.repository.clone().into()).chain(environment).collect(),
        labels: entry.labels.clone(),
        stat: (entry.additions, entry.deletions),
        people: vec![],
        comments: 0,
        status: status(entry, cx),
        at: entry.updated_at.clone(),
    }
}

/// What a list row offers: only what its forge can do in the state it is in.
fn row_menu(menu: PopupMenu, page: Entity<Requests>, key: SharedString, cx: &App) -> PopupMenu {
    let held = page.read(cx);
    let Some(row) = held.rows.get(&key).cloned() else { return menu };
    let offered = held.answers.iter().filter(|(env, _)| env == &row.environment).flat_map(|(_, answer)| &answer.providers).find(|provider| provider.host == row.entry.host).and_then(|provider| provider.actions.clone()).unwrap_or_default();
    let (open, target, url) = (page.clone(), Target::of(&row), row.entry.url.clone());
    let copied = url.clone();
    let menu = menu
        .item(PopupMenuItem::new("Open").on_click(move |_, _, cx| open.update(cx, |_, cx| cx.emit(Event::Go(Page::Request(target.clone()))))))
        .item(PopupMenuItem::new("Open on GitLab").on_click(move |_, _, cx| prose::open(&url, cx)))
        .item(PopupMenuItem::new("Copy link").on_click(move |_, _, cx| cx.write_to_clipboard(ClipboardItem::new_string(copied.clone()))));
    let (is_open, entry) = (row.entry.state == State::Open, &row.entry);
    let actions = [
        (Action::Ready, "Ready for review", None, is_open && entry.is_draft),
        (Action::Merge, "Merge…", None, is_open && !entry.is_draft && entry.mergeability != Mergeability::Conflicting),
        (Action::Close, "Close merge request…", Some("Close this merge request?"), is_open),
        (Action::Reopen, "Reopen merge request", None, entry.state == State::Closed),
    ];
    let actions: Vec<_> = actions.into_iter().filter(|(action, _, _, fits)| *fits && offered.contains(action)).collect();
    let title = format!("#{} {}", entry.number, entry.title);
    actions.into_iter().fold(menu.separator(), |menu, (action, label, asks, _)| {
        let (page, key, title) = (page.clone(), key.clone(), title.clone());
        menu.item(PopupMenuItem::new(label).on_click(move |_, window, cx| {
            let Some(question) = asks else { return page.update(cx, |page, cx| page.run(key.clone(), action.clone(), window, cx)) };
            let (page, key, action, title) = (page.clone(), key.clone(), action.clone(), title.clone());
            window.open_alert_dialog(cx, move |dialog, _, _| {
                let (page, key, action) = (page.clone(), key.clone(), action.clone());
                let is_close = action == Action::Close;
                dialog.title(question).description(title.clone()).ok_text(if is_close { "Close" } else { "Merge" }).ok_variant(if is_close { ButtonVariant::Danger } else { ButtonVariant::Primary }).show_cancel(true).on_ok(move |_, window, cx| {
                    page.update(cx, |page, cx| page.run(key.clone(), action.clone(), window, cx));
                    true
                })
            });
        }))
    })
}

/// A submenu where one of several values is chosen.
pub fn one_of<P: 'static, T: Clone + PartialEq + 'static>(
    menu: PopupMenu,
    title: &'static str,
    page: &Entity<P>,
    now: &T,
    values: Vec<(T, SharedString, IconName)>,
    set: fn(&mut P, T, &mut Window, &mut Context<P>),
    window: &mut Window,
    cx: &mut Context<PopupMenu>,
) -> PopupMenu {
    let (page, now) = (page.clone(), now.clone());
    let (icon, label) = values.iter().find(|(value, ..)| *value == now).or(values.first()).map_or((IconName::Layers, title.into()), |(_, label, icon)| (icon.clone(), format!("{title}: {label}")));
    menu.submenu_with_icon(Some(Icon::new(icon)), label, window, cx, move |menu, _, _| {
        values.iter().fold(menu.max_h(px(360.)).scrollable(true).check_side(Side::Right), |menu, (value, label, icon)| {
            let (page, value) = (page.clone(), value.clone());
            menu.item(PopupMenuItem::new(label.clone()).icon(icon.clone()).checked(value == now).on_click(move |_, window, cx| page.update(cx, |page, cx| set(page, value.clone(), window, cx))))
        })
    })
}

/// Choices that may be left open, the first of which says so.
pub fn any_of(first: &'static str, icon: IconName, more: impl IntoIterator<Item = (String, SharedString)>) -> Vec<(Option<String>, SharedString, IconName)> {
    std::iter::once((None, first.into(), IconName::Layers)).chain(more.into_iter().map(|(value, label)| (Some(value), label, icon.clone()))).collect()
}

/// A submenu to tick labels in.
pub fn labels_menu<P: 'static>(
    menu: PopupMenu,
    page: &Entity<P>,
    names: Vec<String>,
    chosen: Vec<String>,
    set: fn(&mut P, Vec<String>, &mut Window, &mut Context<P>),
    window: &mut Window,
    cx: &mut Context<PopupMenu>,
) -> PopupMenu {
    let title = if chosen.is_empty() { "Labels: Any".to_owned() } else { format!("Labels: {} selected", chosen.len()) };
    let page = page.clone();
    menu.submenu_with_icon(Some(Icon::new(IconName::Tag)), title, window, cx, move |menu, _, _| {
        let none = page.clone();
        let menu = menu.max_h(px(360.)).scrollable(true).check_side(Side::Right).item(PopupMenuItem::new("Any").checked(chosen.is_empty()).on_click(move |_, window, cx| none.update(cx, |page, cx| set(page, vec![], window, cx))));
        names.iter().fold(menu, |menu, name| {
            let is_on = chosen.iter().any(|held| held.eq_ignore_ascii_case(name));
            let next: Vec<String> = if is_on { chosen.iter().filter(|held| !held.eq_ignore_ascii_case(name)).cloned().collect() } else { chosen.iter().chain([name]).cloned().collect() };
            let page = page.clone();
            menu.item(PopupMenuItem::new(name.clone()).checked(is_on).on_click(move |_, window, cx| page.update(cx, |page, cx| set(page, next.clone(), window, cx))))
        })
    })
}

/// The menu with the order of a list.
pub fn sort_menu<P: 'static, T: Clone + PartialEq + 'static>(page: Entity<P>, name: &'static str, now: T, sorts: Vec<(T, &'static str, IconName)>, set: fn(&mut P, T, &mut Context<P>), cx: &App) -> impl IntoElement + use<P, T> {
    let label = sorts.iter().find(|(sort, ..)| *sort == now).map_or("", |(_, label, _)| label);
    tool("sort", IconName::ArrowDownUp, "Sort", 0, cx).accessibility_label(format!("{name}: {label}")).dropdown_menu_with_anchor(Anchor::TopLeft, move |menu, _, _| {
        sorts.iter().fold(menu.check_side(Side::Right), |menu, (sort, label, icon)| {
            let (page, sort) = (page.clone(), sort.clone());
            menu.item(PopupMenuItem::new(*label).icon(icon.clone()).checked(sort == now).on_click(move |_, _, cx| page.update(cx, |page, cx| set(page, sort.clone(), cx))))
        })
    })
}

impl Focusable for Requests {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.search.focus_handle(cx)
    }
}

impl Render for Requests {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let view = self.view.clone();
        let shown = query::shown(&query::parse(&view.query), &view.filters);
        let count = [view.state != ListedState::Open, view.involvement != Involvement::All, shown.author.is_some(), shown.draft.is_some(), shown.review.is_some(), shown.checks.is_some(), view.project.is_some(), view.environment.is_some(), view.host.is_some()].into_iter().filter(|on| *on).count() + shown.labels.iter().flatten().count();
        let (listed_authors, listed_labels) = list::facets(&self.merged.rows);
        let with_others = |listed: Vec<String>, known: &BTreeSet<String>| -> Vec<String> {
            let more: Vec<String> = known.iter().filter(|name| !listed.contains(name)).cloned().collect();
            listed.into_iter().chain(more).take(60).collect()
        };
        let (authors, labels) = (with_others(listed_authors, &self.authors), with_others(listed_labels, &self.labels));
        let model = self.model.read(cx);
        let several = model.environments.len() > 1;
        let projects: Vec<(String, SharedString)> = model
            .projects
            .iter()
            .map(|project| {
                let place = model.environment(&project.id).filter(|_| several).map(|known| format!(" on {}", model.name(known))).unwrap_or_default();
                (project.id.to_string(), format!("{}{place}", project.title).into())
            })
            .collect();
        let servers: Vec<(String, SharedString)> = model.environments.iter().map(|known| (known.id.to_string(), model.name(known))).collect();
        // One GitLab is called by its name, several by their hosts.
        let one = self.merged.providers.len() == 1;
        let hosts: Vec<(String, SharedString)> = self.merged.providers.iter().map(|provider| (provider.host.clone(), if one { "GitLab".into() } else { provider.host.clone().into() })).collect();
        let entity = cx.entity();
        let (menu_page, menu_view, menu_hosts) = (entity.clone(), view.clone(), hosts.clone());
        let filters = tool("filters", IconName::ListFilter, "Filters", count, cx).dropdown_menu_with_anchor(Anchor::TopRight, move |menu, window, cx| {
            let (page, view) = (&menu_page, &menu_view);
            let menu = one_of(menu, "State", page, &view.state, STATES.map(|(state, label, icon)| (state, label.into(), icon)).into(), |page: &mut Requests, state, _, cx| page.change(|view| view.state = state, cx), window, cx);
            let menu = one_of(menu, "Involvement", page, &view.involvement, INVOLVEMENTS.map(|(value, label, icon)| (value, label.into(), icon)).into(), |page: &mut Requests, value, _, cx| page.change(|view| view.involvement = value, cx), window, cx);
            let people = std::iter::once("me".to_owned()).chain(authors.iter().cloned()).map(|name| (name.clone(), name.into()));
            let menu = one_of(menu.separator(), "Author", page, &shown.author, any_of("Anyone", IconName::UserRound, people), |page: &mut Requests, author, window, cx| page.filter(|filters| filters.author = author, window, cx), window, cx);
            let chosen = shown.labels.iter().flatten().filter(|group| group.len() == 1).map(|group| group[0].clone()).collect();
            let menu = labels_menu(menu, page, labels.clone(), chosen, |page: &mut Requests, names, window, cx| page.filter(|filters| {
                // A group of several names was typed, and only the field changes it.
                let typed = filters.labels.iter().flatten().filter(|group| group.len() != 1).cloned();
                let groups: Vec<Vec<String>> = typed.chain(names.into_iter().map(|name| vec![name])).collect();
                filters.labels = (!groups.is_empty()).then_some(groups);
            }, window, cx), window, cx);
            let menu = one_of(menu, "Draft", page, &shown.draft, vec![(None, "All".into(), IconName::Layers), (Some(Draft::Only), "Drafts only".into(), IconName::GitPullRequestDraft), (Some(Draft::Hide), "Hide drafts".into(), IconName::EyeOff)], |page: &mut Requests, draft, window, cx| page.filter(|filters| filters.draft = draft, window, cx), window, cx);
            let reviews = vec![(None, "All".into(), IconName::Layers), (Some(Review::Approved), "Approved".into(), IconName::CircleCheck), (Some(Review::ChangesRequested), "Changes requested".into(), IconName::CircleX), (Some(Review::ReviewRequired), "Review required".into(), IconName::CircleDashed), (Some(Review::None), "No reviews".into(), IconName::CircleSlash)];
            let menu = one_of(menu, "Review", page, &shown.review, reviews, |page: &mut Requests, review, window, cx| page.filter(|filters| filters.review = review, window, cx), window, cx);
            let menu = one_of(menu, "Checks", page, &shown.checks, vec![(None, "All".into(), IconName::Layers), (Some(Checks::Passing), "Passing".into(), IconName::CircleCheck), (Some(Checks::Failing), "Failing".into(), IconName::CircleX)], |page: &mut Requests, checks, window, cx| page.filter(|filters| filters.checks = checks, window, cx), window, cx);
            let menu = if menu_hosts.len() > 1 { one_of(menu.separator(), "Host", page, &view.host, any_of("All", IconName::Plug2, menu_hosts.clone()), |page: &mut Requests, host, _, cx| page.change(|view| view.host = host, cx), window, cx) } else { menu };
            let menu = if servers.len() > 1 { one_of(menu.separator(), "Server", page, &view.environment, any_of("All servers", IconName::Server, servers.clone()), |page: &mut Requests, environment, _, cx| page.change(|view| view.environment = environment, cx), window, cx) } else { menu };
            let menu = one_of(menu.separator(), "Project", page, &view.project, any_of("All projects", IconName::FolderGit2, projects.clone()), |page: &mut Requests, project, _, cx| page.change(|view| view.project = project, cx), window, cx);
            let reset = page.clone();
            menu.separator().item(PopupMenuItem::new("Clear filters").disabled(count == 0).on_click(move |_, window, cx| {
                reset.update(cx, |page, cx| {
                    let (text, filters) = query::change(&page.view.query, &page.view.filters, &Filters::default(), true);
                    let next = View { query: text, filters, sort: page.view.sort, ..View::default() };
                    page.show(next, window, cx);
                })
            }))
        });
        let sort = sort_menu(entity.clone(), "Sort pull requests", view.sort, SORTS.into(), |page: &mut Requests, sort, cx| page.change(|view| view.sort = sort, cx), cx);
        let views = views_button(&self.views, entity.clone(), |page: &mut Requests| &mut page.views, self.view.clone(), ("PR", "PRs Requesting My Review"), Requests::choose, cx);
        let host = view.host.clone();
        let held = hosts.iter().find(|(id, _)| Some(id) == host.as_ref()).map_or("All".into(), |(_, label)| label.clone());
        let provider = tool("host", IconName::Plug2, held.clone(), 0, cx).accessibility_label(format!("Filter by provider: {held}")).dropdown_menu_with_anchor(Anchor::TopLeft, move |menu, _, _| {
            any_of("All", IconName::Plug2, hosts.clone()).into_iter().fold(menu.check_side(Side::Right), |menu, (value, label, icon)| {
                let page = entity.clone();
                menu.item(PopupMenuItem::new(label).icon(icon).checked(value == host).on_click(move |_, _, cx| page.update(cx, |page, cx| page.change(|view| view.host = value.clone(), cx))))
            })
        });
        let refresh = tool("refresh", IconName::RefreshCw, "", 0, cx).disabled(self.reading > 0).accessibility_label("Refresh pull requests").tooltip("Refresh").on_click(cx.listener(|this, _, _, cx| this.refresh(cx)));
        let error = self.error.clone().map(|error| {
            let text = if self.merged.rows.is_empty() { error } else { format!("{error} Showing the last pull requests loaded.").into() };
            failure("list-failed", text, cx, cx.listener(|this, _, _, cx| this.read(cx)))
        });
        let failed: Vec<SharedString> = self.merged.errors.iter().map(|(_, error)| format!("{}: {}", error.project_title, error.message).into()).collect();
        page(&self.search, "Search pull requests", vec![sort.into_any_element(), filters.into_any_element(), views.into_any_element(), provider.into_any_element(), refresh.into_any_element()], cx)
            .children(error)
            .children(failed.into_iter().map(|text| muted(text, cx).text_xs()))
            .child(match self.render_empty(cx) {
                Some(empty) => empty.flex_1().min_h_0().into_any_element(),
                None => div().flex_1().min_h_0().child(List::new(&self.list)).into_any_element(),
            })
    }
}
