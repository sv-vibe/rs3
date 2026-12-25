//! The changes of a thread: of one turn or all, of its working tree or branch, of a commit or one
//! tool call. It loads them and leaves the drawing to `DiffView`.
use super::{
    paint::{counts, grouped},
    picker::{Entry, Picker, PickerEvent},
    tree::{FileTree, Picked},
    colors::Palette,
    view::{DiffView, Event as ViewEvent, File, Load, Options},
};
use crate::{
    live::{Live, Refusal, Workplace, millis},
    model::{Change as ModelChange, now, split},
};
use futures::StreamExt as _;
use gpui_kit::{
    assets::IconName,
    component::{
        ActiveTheme as _, Icon, Selectable as _, Sizable as _,
        button::{Button, ButtonGroup, ButtonVariants as _},
        h_flex,
        popover::Popover,
        v_flex,
    },
    prelude::FluentBuilder as _,
    *,
};
use rs3_core::diff::{Change, FileDiff, ReviewComment, Turn, compare_paths, is_test, parse, tool_diff, without_whitespace};
use rs3_wire::{
    generated::{OrchestrationV2TurnItem as TurnItem, ReviewDiffChangeType as WireChange, ReviewDiffPreviewResult as Preview, ReviewDiffPreviewSource as Source, VcsStatusLocalResult as LocalStatus, VcsStatusStreamEvent as StatusEvent},
    methods::{OrchestrationGetFullThreadDiff, OrchestrationGetTurnDiff, OrchestrationGetTurnItem, ReviewGetBranchCommits, ReviewGetDiffFileContents, ReviewGetDiffPreview, SubscribeVcsStatus, VcsListRefs},
};
use serde_json::{Value, json};
use std::{
    collections::{HashMap, HashSet},
    hash::{DefaultHasher, Hash as _, Hasher as _},
    time::Duration,
};

/// A group of files arrives in one message; this many changed lines keep the wait for it short.
const GROUP_LINES: usize = 3_000;
const GROUP_FILES: usize = 32;
/// Groups asked for at a time.
const READS: usize = 3;
const CUT: &str = "\n\n[truncated]";
const TREE_WIDTH: f32 = 260.;

/// What is compared.
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub enum Scope {
    #[default]
    Branch,
    Uncommitted,
    /// Follows the newest turn, and is the branch while there is none.
    Latest,
    Turn(String),
    WholeThread,
    Commit(String),
    /// One file change of the timeline, by its item.
    Step(String),
}

impl Scope {
    fn is_git(&self) -> bool {
        matches!(self, Scope::Branch | Scope::Uncommitted | Scope::Commit(_))
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Event {
    /// Show a file, by its path in a folder of the environment.
    OpenFile { folder: String, path: String },
    Comment(ReviewComment),
    RemoveComment(SharedString),
}

/// What the user chose for one thread.
#[derive(Clone, Default)]
struct Choice {
    project_is_plain: bool,
    scope: Option<Scope>,
    base: Option<String>,
    /// A repository to read instead of the thread's folder.
    repository: Option<SharedString>,
    /// The part of a turn's diff to narrow to.
    section: Option<SharedString>,
}

#[derive(Clone, Copy, PartialEq)]
enum Menu {
    Scope,
    Base,
    Repository,
}

#[derive(Clone, Debug, PartialEq)]
enum Pick {
    Scope(Scope),
    Base(Option<String>),
    Repository(Option<SharedString>),
}

/// What the server says about one file before its lines are here.
#[derive(Clone, Debug, PartialEq)]
struct Listed {
    key: SharedString,
    path: String,
    previous: Option<String>,
    change: Option<WireChange>,
    counts: (usize, usize),
    fingerprint: Option<String>,
}

impl Listed {
    fn ask(&self, source: &Source) -> Value {
        let mut file = json!({ "path": self.path, "previousPath": self.previous, "sourceKind": source.kind });
        if let Some(change) = &self.change {
            file["changeType"] = json!(change);
        }
        file
    }

    fn change(&self) -> Change {
        match self.change.as_ref().map(WireChange::as_str) {
            Some("new") => Change::Added,
            Some("deleted") => Change::Deleted,
            Some("rename-pure") => Change::Renamed,
            Some("rename-changed") => Change::RenamedAndModified,
            None if self.previous.is_some() => Change::RenamedAndModified,
            _ => Change::Modified,
        }
    }
}

#[derive(Default)]
struct Shown {
    scope_key: SharedString,
    files: Vec<File>,
    listed: HashMap<SharedString, Listed>,
    /// The fingerprint each file's lines were read with.
    read: HashMap<SharedString, Option<String>>,
    /// Files whose lines are older than the list.
    stale: HashSet<SharedString>,
    source: Option<Source>,
    folder: String,
    counts: Option<(usize, usize)>,
    /// Untracked files are still being looked for.
    is_incomplete: bool,
    is_cut: bool,
    omitted: (usize, usize),
    content: Vec<(&'static str, String)>,
    sections: Vec<(SharedString, SharedString)>,
}

pub struct DiffPanel {
    live: Entity<Live>,
    thread: SharedString,
    pub view: Entity<DiffView>,
    tree: Entity<FileTree>,
    place: Option<Workplace>,
    choices: HashMap<SharedString, Choice>,
    /// The scope picked last; threads without their own start on it.
    usual: Scope,
    status: Option<LocalStatus>,
    status_revision: Option<u64>,
    shown: Option<Shown>,
    error: Option<Refusal>,
    is_loading: bool,
    /// Files on their way, by group.
    asked: HashMap<usize, HashSet<SharedString>>,
    reads: usize,
    /// Tells answers for what is shown now from those for something left.
    turn: usize,
    menu: Option<(Menu, Entity<Picker<Pick>>, Subscription)>,
    refs: Vec<(String, bool)>,
    commits: Option<Result<(Vec<(String, String, i64)>, bool), Refusal>>,
    hides_whitespace: bool,
    hides_tests: bool,
    shows_tree: bool,
    tree_width: Pixels,
    /// Whether files start folded.
    pub folds: bool,
    is_visible: bool,
    right_edge: Pixels,
    _status: Task<()>,
    _load: Task<()>,
    _menu: Task<()>,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<Event> for DiffPanel {}

impl Focusable for DiffPanel {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.view.focus_handle(cx)
    }
}

pub fn defaults(cx: &App) -> (Options, bool, bool) {
    let client = &crate::preferences::get(cx).client;
    let value = |key: &str| client.get(key).unwrap_or_else(|| rs3_core::settings::contract().default(key));
    let options = Options {
        split: value("diffLayout") == "split",
        wrap: crate::preferences::word_wrap(cx),
        is_colorblind: value("diffColorScheme") == "blue-orange",
    };
    (options, value("diffFilesCollapsed") == true, value("diffIgnoreWhitespace") == true)
}

impl DiffPanel {
    pub const TITLE: &str = "Diff";
    pub const ICON: IconName = IconName::FileDiff;

    pub fn new(live: Entity<Live>, thread: SharedString, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let model = live.read(cx).model.clone();
        let enabled = |name: &str| crate::preferences::get(cx).client.get(name) == Some(&Value::Bool(true));
        let hides_tests = enabled("rs3.diffHideTestFiles");
        let shows_tree = enabled("rs3.diffFileTreeOpen");
        let (options, folds, hides_whitespace) = defaults(cx);
        let view = cx.new(|cx| {
            let mut view = DiffView::new(window, cx);
            view.set_options(options, cx);
            view
        });
        let tree = cx.new(FileTree::new);
        let mut default_wrap = options.wrap;
        let subscriptions = vec![
            cx.observe_global::<crate::preferences::Current>(move |this, cx| {
                let (mut options, folds, whitespace) = defaults(cx);
                let old = this.view.read(cx).options();
                if options.wrap == default_wrap {
                    options.wrap = old.wrap;
                } else {
                    default_wrap = options.wrap;
                }
                if old != options {
                    this.set_options(|current| *current = options, cx);
                }
                this.folds = folds;
                if this.hides_whitespace != whitespace {
                    this.hides_whitespace = whitespace;
                    if this.is_visible { this.load(false, cx); }
                }
            }),
            cx.subscribe(&view, Self::hear),
            cx.subscribe(&tree, |this, _, Picked(path), cx| this.view.update(cx, |view, cx| view.reveal(path.clone(), cx))),
            cx.subscribe(&model, |this, _, change, cx| match change {
                ModelChange::Details(thread) if *thread == this.thread => this.note_thread(cx),
                ModelChange::Threads if this.place.is_none() => this.note_thread(cx),
                ModelChange::Environments if this.is_visible && this.error == Some(Refusal::NotConnected) => this.load(false, cx),
                _ => {}
            }),
        ];
        let mut this = DiffPanel {
            live,
            thread: "".into(),
            view,
            tree,
            place: None,
            choices: HashMap::new(),
            usual: Scope::default(),
            status: None,
            status_revision: None,
            shown: None,
            error: None,
            is_loading: false,
            asked: HashMap::new(),
            reads: 0,
            turn: 0,
            menu: None,
            refs: vec![],
            commits: None,
            hides_whitespace,
            hides_tests,
            shows_tree,
            tree_width: px(TREE_WIDTH),
            folds,
            is_visible: false,
            right_edge: px(0.),
            _status: Task::ready(()),
            _load: Task::ready(()),
            _menu: Task::ready(()),
            _subscriptions: subscriptions,
        };
        this.open(thread, cx);
        this
    }

    pub fn open(&mut self, thread: SharedString, cx: &mut Context<Self>) {
        if thread != self.thread {
            self.thread = thread;
            self._menu = Task::ready(());
            self.commits = None;
            self.refs.clear();
            self.shown = None;
            self.turn += 1;
            self.pass_on(cx);
            (self.place, self.status, self.status_revision, self.menu) = (None, None, None, None);
            self.place = self.live.read(cx).workplace(&self.thread);
            self.start(cx);
        }
    }

    /// A hidden panel follows nothing; shown again it looks for what it missed.
    pub fn set_visible(&mut self, visible: bool, cx: &mut Context<Self>) {
        if visible != self.is_visible {
            self.is_visible = visible;
            self.place = self.live.read(cx).workplace(&self.thread);
            self.start(cx);
        }
    }

    fn start(&mut self, cx: &mut Context<Self>) {
        self.watch_status(cx);
        if self.is_visible {
            self.load(false, cx);
        }
        cx.notify();
    }

    fn choice(&mut self) -> &mut Choice {
        self.choices.entry(self.thread.clone()).or_default()
    }

    fn chosen(&self) -> Choice {
        self.choices.get(&self.thread).cloned().unwrap_or_default()
    }

    fn turns(&self) -> &[Turn] {
        self.place.as_ref().map_or(&[], |place| &place.turns)
    }

    /// The scope on show, with "latest" and turns that are gone resolved.
    fn scope(&self) -> Scope {
        let has_git = !self.chosen().project_is_plain || self.repository().is_some();
        let latest = self.turns().first().map(|turn| Scope::Turn(turn.run.clone()));
        match self.chosen().scope.unwrap_or_else(|| self.usual.clone()) {
            Scope::Latest => latest.unwrap_or_default(),
            Scope::Turn(run) if self.place.as_ref().is_some_and(|place| place.is_loaded) && self.turns().iter().all(|turn| turn.run != run) => latest.unwrap_or_default(),
            // A plain folder with tracked repositories has no history of its own.
            scope if scope.is_git() && !has_git => latest.unwrap_or(scope),
            scope => scope,
        }
    }

    /// The repository the working tree and branch are read from, unless it is the thread's folder.
    fn repository(&self) -> Option<&crate::live::Repository> {
        let known = &self.place.as_ref()?.repositories;
        let path = self.choices.get(&self.thread).and_then(|choice| choice.repository.clone());
        known.iter().find(|repository| Some(&repository.path) == path.as_ref()).or(known.first().filter(|_| self.chosen().project_is_plain))
    }

    fn folder(&self) -> Option<String> {
        self.repository().map(|repository| repository.folder.clone()).or(self.place.as_ref().map(|place| place.folder.clone()))
    }

    pub fn show_scope(&mut self, scope: Scope, cx: &mut Context<Self>) {
        if matches!(scope, Scope::Branch | Scope::Uncommitted | Scope::Latest) {
            self.usual = scope.clone();
        }
        self.choice().scope = Some(scope);
        self.load(false, cx);
    }

    fn note_thread(&mut self, cx: &mut Context<Self>) {
        let (before, place) = (self.scope(), self.live.read(cx).workplace(&self.thread));
        if place == self.place {
            return;
        }
        let old_folder = self.folder();
        let moved = self.place.as_ref().map(|place| &place.folder) != place.as_ref().map(|place| &place.folder);
        self.place = place;
        if moved {
            self.choice().project_is_plain = false;
        }
        if moved || old_folder != self.folder() {
            self.start(cx);
        } else if self.is_visible && self.scope() != before {
            self.load(false, cx);
        }
        cx.notify();
    }

    /// Git's own view of the folder. It changes when anything in it does, so it says when to look again.
    fn watch_status(&mut self, cx: &mut Context<Self>) {
        self.status = None;
        self.status_revision = None;
        let updates = self.folder().filter(|_| self.is_visible).and_then(|folder| self.live.read(cx).watch::<SubscribeVcsStatus>(&self.thread, json!({ "cwd": folder })));
        let Some(mut updates) = updates else { return self._status = Task::ready(()) };
        self._status = cx.spawn(async move |this, cx| {
            while let Some(update) = updates.next().await {
                let local = match update {
                    Ok(StatusEvent::Snapshot(event)) => event.local,
                    Ok(StatusEvent::LocalUpdated(event)) => event.local,
                    _ => continue,
                };
                if this.update(cx, |this, cx| this.note_status(local, cx)).is_err() {
                    return;
                }
                cx.background_executor().timer(Duration::from_millis(400)).await;
            }
        });
    }

    fn note_status(&mut self, status: LocalStatus, cx: &mut Context<Self>) {
        let before = self.scope();
        if self.repository().is_none() {
            self.choice().project_is_plain = !status.is_repo;
            if self.repository().is_some() {
                self.start(cx);
                return;
            }
        }
        let mut hasher = DefaultHasher::new();
        serde_json::to_string(&(&status.ref_name, &status.head_sha, &status.working_tree, &status.branch_changes)).unwrap_or_default().hash(&mut hasher);
        let revision = Some(hasher.finish());
        let changed = self.status_revision.is_some() && revision != self.status_revision;
        (self.status, self.status_revision) = (Some(status), revision);
        let scope = self.scope();
        if scope != before || changed && matches!(scope, Scope::Branch | Scope::Uncommitted) {
            self.load(false, cx);
        }
        cx.notify();
    }

    // Loading

    /// The scope's id and name, as comments carry them.
    fn section(&self) -> (SharedString, SharedString) {
        match self.scope() {
            Scope::Branch | Scope::Latest => ("branch".into(), "Changes".into()),
            Scope::Uncommitted => ("unstaged".into(), "Uncommitted".into()),
            Scope::WholeThread => ("thread".into(), "All turns".into()),
            Scope::Turn(run) => (format!("turn:{run}").into(), self.turn_name(&run)),
            Scope::Commit(sha) => (format!("commit:{sha}").into(), self.commit_name(&sha)),
            Scope::Step(item) => {
                let thread = self.thread.split_once('/').map_or("", |(_, thread)| thread);
                (format!("tool-call:{thread}:{item}").into(), "Tool call".into())
            }
        }
    }

    fn turn_name(&self, run: &str) -> SharedString {
        self.turns().iter().find(|turn| turn.run == run).map_or("Turn ?".into(), |turn| format!("Turn {}", turn.number).into())
    }

    fn commit_name(&self, sha: &str) -> SharedString {
        let subject = self.shown.as_ref().and_then(|shown| shown.source.as_ref()).filter(|source| source.id == sha).and_then(|source| source.commit_subject.clone());
        subject.map_or_else(|| format!("Commit {}", &sha[..sha.len().min(7)]).into(), SharedString::from)
    }

    fn call_git(&self, scope: &Scope, folder: &str) -> Value {
        let mut input = json!({ "cwd": folder, "ignoreWhitespace": self.hides_whitespace });
        if let Some(base) = self.chosen().base.filter(|_| *scope != Scope::Uncommitted) {
            input["baseRef"] = base.into();
        }
        match scope {
            Scope::Commit(sha) => input["commitSha"] = sha.clone().into(),
            Scope::Uncommitted => input["sourceKind"] = "working-tree".into(),
            _ => input["sourceKind"] = "branch-range".into(),
        }
        input
    }

    /// Reads what is chosen. `anew` also reads files again that seem unchanged.
    fn load(&mut self, anew: bool, cx: &mut Context<Self>) {
        let scope = self.scope();
        let folder = if scope.is_git() { self.folder() } else { self.place.as_ref().map(|place| place.folder.clone()) };
        let (Some(folder), true) = (folder, self.is_visible) else { return };
        let repository = self.repository().map(|repository| repository.path.clone()).unwrap_or_default();
        let scope_key = SharedString::from(format!("{:?}", (&self.thread, &folder, repository, self.section().0, self.chosen().base, self.hides_whitespace)));
        self.turn += 1;
        let turn = self.turn;
        self.asked.clear();
        (self.is_loading, self.error) = (true, None);
        if self.shown.as_ref().is_some_and(|shown| shown.scope_key != scope_key) {
            self.shown = None;
        }
        cx.notify();
        let (live, thread) = (self.live.read(cx), self.thread.clone());
        let id = split(&thread).1.to_owned();
        match scope {
            Scope::Branch | Scope::Uncommitted | Scope::Commit(_) => {
                let mut input = self.call_git(&scope, &folder);
                (input["metadataOnly"], input["includeFileFingerprints"]) = (true.into(), true.into());
                let mut first = input.clone();
                // Untracked files take Git longest, so the tracked ones come first when nothing is shown yet.
                if self.shown.is_none() && !matches!(scope, Scope::Commit(_)) {
                    first["trackedOnly"] = true.into();
                }
                let tracked = live.call::<ReviewGetDiffPreview>(&thread, first, cx);
                self._load = cx.spawn(async move |this, cx| {
                    let answer = tracked.await;
                    let next = answer.as_ref().ok().filter(|preview| preview.incomplete == Some(true)).cloned();
                    let shown = this.update(cx, |this, cx| this.take_preview(turn, &scope_key, answer, anew, next.is_none(), cx));
                    let Some(tracked) = next.filter(|_| shown.is_ok()) else { return };
                    match &tracked.completion_token {
                        Some(token) => (input["completionToken"], input["completionDelta"]) = (token.clone().into(), true.into()),
                        None => {}
                    }
                    let Ok(rest) = this.update(cx, |this, cx| this.live.read(cx).call::<ReviewGetDiffPreview>(&thread, input, cx)) else { return };
                    let whole = rest.await.map(|rest| complete(tracked, rest));
                    let _ = this.update(cx, |this, cx| this.take_preview(turn, &scope_key, whole, anew, true, cx));
                });
            }
            Scope::Turn(_) | Scope::WholeThread | Scope::Latest => {
                let number = if let Scope::Turn(run) = &scope { self.turns().iter().find(|turn| turn.run == *run).map(|turn| turn.number) } else { None };
                let last = self.turns().first().map_or(0, |turn| turn.number);
                let whitespace = self.hides_whitespace;
                let answer = match number {
                    Some(number) => live.call::<OrchestrationGetTurnDiff>(&thread, json!({ "threadId": id, "fromTurnCount": (number - 1).max(0), "toTurnCount": number, "ignoreWhitespace": whitespace }), cx),
                    None => live.call::<OrchestrationGetFullThreadDiff>(&thread, json!({ "threadId": id, "toTurnCount": last, "ignoreWhitespace": whitespace }), cx),
                };
                self._load = cx.spawn(async move |this, cx| {
                    let answer = answer.await;
                    let read = cx.background_executor().spawn(async move {
                        answer.map(|diff| {
                            let own = Some(("".to_owned(), String::new(), String::new(), diff.diff));
                            let others = diff.repositories.into_iter().flatten().map(|other| (other.repository_path, other.name, other.relative_path, other.diff));
                            let parts = own.into_iter().chain(others).filter(|part| !part.3.trim().is_empty());
                            parts.map(|(path, name, folder, diff)| { let is_cut = diff.ends_with(CUT); (path, name, folder, parse(diff.strip_suffix(CUT).unwrap_or(&diff)), is_cut) }).collect::<Vec<_>>()
                        })
                    });
                    let read = read.await;
                    let _ = this.update(cx, |this, cx| {
                        this.take(turn, read, cx, |this, parts| {
                            let project = this.place.as_ref().map(|place| place.project.clone()).unwrap_or_default();
                            let is_cut = parts.iter().any(|part| part.4);
                            let has_repositories = parts.iter().any(|part| !part.0.is_empty());
                            let sections = if has_repositories { parts.iter().map(|part| (SharedString::from(part.0.clone()), if part.0.is_empty() { project.clone() } else { part.1.clone().into() })).collect() } else { vec![] };
                            let files = parts.into_iter().flat_map(|(path, _, folder, files, _)| {
                                files.into_iter().map(move |mut file| {
                                    if !folder.is_empty() {
                                        file.path = format!("{folder}/{}", file.path);
                                        file.previous_path = file.previous_path.map(|previous| format!("{folder}/{previous}"));
                                    }
                                    (path.clone(), file)
                                })
                            });
                            let files = keyed(files.collect());
                            Shown { scope_key, files, is_cut, sections, folder, ..Default::default() }
                        });
                    });
                });
            }
            Scope::Step(item) => {
                let Some((thread_id, item_id)) = live.step_source(&thread, &item) else {
                    self.error = Some(Refusal::Said("This tool call is no longer in the thread.".into()));
                    self.is_loading = false;
                    return;
                };
                let answer = live.call::<OrchestrationGetTurnItem>(&thread, json!({ "threadId": thread_id, "itemId": item_id }), cx);
                let hides_whitespace = self.hides_whitespace;
                self._load = cx.spawn(async move |this, cx| {
                    let answer = answer.await.and_then(|found| match found.item {
                        Some(TurnItem::FileChange(change)) => Ok(change),
                        _ => Err(Refusal::Said("No patch available for this selection.".into())),
                    });
                    let _ = this.update(cx, |this, cx| {
                        this.take(turn, answer, cx, |_, change| {
                            let mut found = tool_diff(&change, Some(&folder));
                            if hides_whitespace {
                                found.files.iter_mut().for_each(without_whitespace);
                            }
                            let recorded = change.changes.as_ref().map_or(0, Vec::len);
                            Shown { scope_key, files: keyed(found.files.into_iter().map(|file| (String::new(), file)).collect()), is_cut: found.is_cut, omitted: (recorded, found.omitted), content: found.content, folder, ..Default::default() }
                        });
                    });
                });
            }
        }
    }

    /// Shows an answer unless something else was asked for since.
    fn take<T>(&mut self, turn: usize, answer: Result<T, Refusal>, cx: &mut Context<Self>, shown: impl FnOnce(&Self, T) -> Shown) {
        if turn != self.turn {
            return;
        }
        self.is_loading = false;
        match answer {
            Ok(answer) => self.shown = Some(shown(self, answer)),
            Err(error) => self.error = Some(error),
        }
        self.pass_on(cx);
    }

    fn take_preview(&mut self, turn: usize, scope_key: &SharedString, answer: Result<Preview, Refusal>, anew: bool, is_last: bool, cx: &mut Context<Self>) {
        if turn != self.turn {
            return;
        }
        self.is_loading = !is_last;
        let preview = match answer {
            Ok(preview) => preview,
            Err(error) => {
                self.error = Some(error);
                return self.pass_on(cx);
            }
        };
        let old = self.shown.take().filter(|shown| shown.scope_key == *scope_key).unwrap_or_default();
        let is_incomplete = preview.incomplete == Some(true);
        let Some(source) = preview.sources.into_iter().next() else {
            self.shown = Some(Shown { scope_key: scope_key.clone(), folder: preview.cwd, ..Default::default() });
            return self.pass_on(cx);
        };
        let listed = list(&source);
        let counts = source.files.as_ref().map(|_| listed.iter().fold((0, 0), |sum, file| (sum.0 + file.counts.0, sum.1 + file.counts.1)));
        let mut shown = Shown { scope_key: scope_key.clone(), folder: preview.cwd, counts, is_incomplete, ..Default::default() };
        if (source.truncated || source.patches_deferred == Some(true)) && !listed.is_empty() {
            let mut known: HashMap<SharedString, File> = old.files.into_iter().map(|file| (file.key.clone(), file)).collect();
            for file in listed {
                let held = known.remove(&file.key).filter(|held| matches!(held.load, Load::Ready | Load::Cut));
                if let Some(held) = held {
                    // Lines read before stay on show until newer ones come.
                    let read = old.read.get(&file.key).cloned().flatten();
                    if anew || read.is_none() || read != file.fingerprint || old.stale.contains(&file.key) {
                        shown.stale.insert(file.key.clone());
                    }
                    shown.read.insert(file.key.clone(), read);
                    shown.files.push(File { counts: file.counts, ..held });
                } else {
                    let diff = FileDiff { path: file.path.clone(), previous_path: file.previous.clone(), change: file.change(), ..Default::default() };
                    shown.files.push(File { load: Load::Waiting, counts: file.counts, ..File::new(file.key.clone(), diff) });
                }
                shown.listed.insert(file.key.clone(), file);
            }
        } else {
            shown.is_cut = source.truncated;
            shown.files = keyed(parse(&source.diff).into_iter().map(|file| (String::new(), file)).collect());
        }
        let is_commit = source.kind.as_str() == "commit";
        for file in &mut shown.files {
            file.can_expand = true;
            file.has_image = !is_commit && is_image(&file.diff.path);
        }
        shown.source = Some(source);
        self.shown = Some(shown);
        self.pass_on(cx);
        self.read_stale(cx);
    }

    /// Hands the files to the view, without those the user hides.
    fn pass_on(&mut self, cx: &mut Context<Self>) {
        let section = self.section();
        let narrowed = self.chosen().section;
        let is_colorblind = self.view.read(cx).options().is_colorblind;
        let (scope_key, files) = match &self.shown {
            Some(shown) => (shown.scope_key.clone(), self.visible_files(shown, narrowed.as_ref())),
            None => (self.thread.clone(), vec![]),
        };
        let folds = self.folds && !matches!(self.scope(), Scope::Step(_));
        self.tree.update(cx, |tree, cx| {
            tree.is_colorblind = is_colorblind;
            tree.set(files.iter().map(|file| (file.diff.path.clone().into(), file.diff.change)).collect(), cx);
        });
        self.view.update(cx, |view, cx| view.show(scope_key, section, folds, files, cx));
        cx.notify();
    }

    fn visible_files(&self, shown: &Shown, narrowed: Option<&SharedString>) -> Vec<File> {
        let in_section = |file: &File| narrowed.is_none_or(|section| shown.sections.iter().all(|(path, _)| path != section) || file.key.split('\u{1}').next() == Some(section.as_ref()));
        shown.files.iter().filter(|file| (!self.hides_tests || !is_test(&file.diff.path)) && in_section(file)).cloned().collect()
    }

    /// Reads files again whose lines are older than the list, the ones on show first.
    fn read_stale(&mut self, cx: &mut Context<Self>) {
        let Some(shown) = &self.shown else { return };
        let keys: Vec<SharedString> = shown.files.iter().filter(|file| shown.stale.contains(&file.key)).map(|file| file.key.clone()).collect();
        if !keys.is_empty() {
            self.read_files(keys, false, cx);
        }
    }

    fn is_asked(&self, key: &SharedString) -> bool {
        self.asked.values().any(|group| group.contains(key))
    }

    /// Reads the lines of the first of `keys` together with those that fit one answer. With
    /// `goes_on`, files further down that wait too fill it up.
    fn read_files(&mut self, keys: Vec<SharedString>, goes_on: bool, cx: &mut Context<Self>) {
        let reads_groups = self.place.as_ref().is_some_and(|place| place.reads_groups);
        let Some(shown) = &self.shown else { return };
        let Some(source) = shown.source.clone() else { return };
        let rest = keys.last().filter(|_| goes_on).and_then(|last| shown.files.iter().position(|file| file.key == *last)).map_or(&[][..], |at| &shown.files[at + 1..]);
        let mut queue: Vec<Listed> = keys.iter().chain(rest.iter().filter(|file| file.load == Load::Waiting).map(|file| &file.key)).filter(|key| !self.is_asked(key)).filter_map(|key| shown.listed.get(key).cloned()).collect();
        while !queue.is_empty() && self.asked.len() < READS {
            // Only the first group may reach past what was asked for.
            if self.asked.len() > 0 && !keys.contains(&queue[0].key) {
                break;
            }
            let (mut lines, mut group) = (0, Vec::new());
            let moved = queue[0].previous.is_some();
            queue.retain(|file| {
                lines += file.counts.0 + file.counts.1;
                // A rename takes Git several times as long, so the others do not wait for one.
                let fits = group.is_empty() || reads_groups && group.len() < GROUP_FILES && lines <= GROUP_LINES && file.previous.is_some() == moved;
                if fits {
                    group.push(file.clone());
                }
                !fits
            });
            self.read_group(source.clone(), group, cx);
        }
    }

    fn read_group(&mut self, source: Source, group: Vec<Listed>, cx: &mut Context<Self>) {
        let Some(shown) = &self.shown else { return };
        let mut input = self.call_git(&self.scope(), &shown.folder);
        let keep = input["baseRef"].take();
        input.as_object_mut().map(|input| input.remove("baseRef"));
        // A file is read against exactly what the list was made from.
        let base = if source.kind.as_str() == "commit" { keep } else { source.base_ref.clone().map_or(keep, Value::from) };
        if !base.is_null() {
            input["baseRef"] = base;
        }
        if let Some(merge_base) = &source.merge_base {
            input["mergeBase"] = merge_base.clone().into();
        }
        input["includeFileFingerprints"] = true.into();
        input.as_object_mut().map(|input| input.remove("sourceKind"));
        match group.as_slice() {
            [file] => input["file"] = file.ask(&source),
            files => input["files"] = files.iter().map(|file| file.ask(&source)).collect::<Vec<_>>().into(),
        }
        self.reads += 1;
        let (read, turn) = (self.reads, self.turn);
        self.asked.insert(read, group.iter().map(|file| file.key.clone()).collect());
        let answer = self.live.read(cx).call::<ReviewGetDiffPreview>(&self.thread, input, cx);
        cx.spawn(async move |this, cx| {
            let answer = answer.await;
            let parsed = cx.background_executor().spawn(async move {
                let sources = answer.map(|answer| answer.sources).unwrap_or_default();
                let is_alone = group.len() == 1;
                group
                    .into_iter()
                    .map(|file| {
                        let own = sources.iter().find(|source| source.files.iter().flatten().any(|found| found.path == file.path && found.previous_path == file.previous) || is_alone && source.files.is_none());
                        let lines = own.and_then(|source| {
                            let mut diff = parse(&source.diff).into_iter().find(|diff| diff.path == file.path || source.files.as_ref().is_some_and(|files| files.len() == 1))?;
                            (diff.path, diff.previous_path) = (file.path.clone(), file.previous.clone());
                            let fingerprint = source.files.iter().flatten().next().and_then(|found| found.fingerprint.clone());
                            Some((diff, source.truncated, fingerprint))
                        });
                        (file, lines)
                    })
                    .collect::<Vec<_>>()
            });
            let parsed = parsed.await;
            let _ = this.update(cx, |this, cx| {
                this.asked.remove(&read);
                if turn == this.turn {
                    this.take_files(source, parsed, cx);
                }
            });
        })
        .detach();
        cx.notify();
    }

    #[allow(clippy::type_complexity)]
    fn take_files(&mut self, source: Source, parsed: Vec<(Listed, Option<(FileDiff, bool, Option<String>)>)>, cx: &mut Context<Self>) {
        let is_alone = parsed.len() == 1;
        let mut left = Vec::new();
        for (file, lines) in parsed {
            let Some(shown) = &mut self.shown else { return };
            let Some(held) = shown.files.iter_mut().find(|held| held.key == file.key) else { continue };
            match lines {
                Some((diff, is_cut, fingerprint)) => {
                    held.load = if is_cut { Load::Cut } else { Load::Ready };
                    held.diff = diff.into();
                    shown.stale.remove(&file.key);
                    shown.read.insert(file.key.clone(), fingerprint);
                }
                // A group leaves out what does not fit it; that file is then read by itself.
                None if !is_alone => {
                    left.push(file);
                    continue;
                }
                None => {
                    held.load = Load::Failed;
                    shown.stale.remove(&file.key);
                }
            }
            let held = held.clone();
            self.view.update(cx, |view, cx| view.set_file(held, cx));
        }
        for file in left {
            self.read_group(source.clone(), vec![file], cx);
        }
        self.read_stale(cx);
        cx.notify();
    }

    fn hear(&mut self, _: Entity<DiffView>, event: &ViewEvent, cx: &mut Context<Self>) {
        match event {
            ViewEvent::Load(keys) => {
                let keys: Vec<_> = keys.iter().filter(|key| !self.is_asked(key)).cloned().collect();
                if !keys.is_empty() && self.asked.len() < READS {
                    self.read_files(keys, true, cx);
                }
            }
            ViewEvent::Retry(key) => self.read_files(vec![key.clone()], false, cx),
            ViewEvent::Contents(key) => self.read_contents(key.clone(), cx),
            ViewEvent::Image(key) => {
                let Some(shown) = &self.shown else { return };
                let Some(file) = shown.files.iter().find(|file| file.key == *key) else { return };
                let root = self.root();
                let path = format!("{}/{}", root.trim_end_matches('/'), file.diff.path);
                let image = self.live.read(cx).workspace_image(&self.thread, &root, path, cx);
                let (view, key, scope) = (self.view.downgrade(), key.clone(), shown.scope_key.clone());
                cx.spawn(async move |_, cx| {
                    let image = image.await;
                    let _ = view.update(cx, |view, cx| if view.showing(&scope) { view.set_image(&key, image, cx) });
                })
                .detach();
            }
            ViewEvent::Open(key) => {
                let file = self.shown.as_ref().and_then(|shown| shown.files.iter().find(|file| file.key == *key));
                if let Some(file) = file {
                    cx.emit(Event::OpenFile { folder: self.root(), path: file.diff.path.clone() });
                }
            }
            ViewEvent::Comment(comment) => cx.emit(Event::Comment(comment.clone())),
            ViewEvent::RemoveComment(id) => cx.emit(Event::RemoveComment(id.clone())),
            ViewEvent::Changed => cx.notify(),
        }
    }

    /// The folder paths in the diff start from: the repository's top for Git's own.
    fn root(&self) -> String {
        if !self.scope().is_git() {
            return self.place.as_ref().map(|place| place.folder.clone()).unwrap_or_default();
        }
        let own = self.status.as_ref().filter(|_| self.repository().is_none());
        let top = own.and_then(|status| serde_json::to_value(&status.working_tree).ok()).and_then(|tree| tree["rootPath"].as_str().map(str::to_owned));
        top.or_else(|| self.folder()).unwrap_or_default()
    }

    fn read_contents(&mut self, key: SharedString, cx: &mut Context<Self>) {
        let Some(shown) = &self.shown else { return };
        let (Some(source), Some(file)) = (&shown.source, shown.files.iter().find(|file| file.key == key)) else { return };
        let change = match file.diff.change {
            Change::Modified => "change",
            Change::Renamed => "rename-pure",
            Change::RenamedAndModified => "rename-changed",
            Change::Added => "new",
            Change::Deleted => "deleted",
        };
        let input = json!({
            "cwd": shown.folder, "sourceKind": source.kind, "changeType": change, "baseRef": source.base_ref, "headRef": source.head_ref,
            "oldPath": file.diff.previous_path.as_ref().unwrap_or(&file.diff.path), "newPath": file.diff.path,
        });
        let answer = self.live.read(cx).call::<ReviewGetDiffFileContents>(&self.thread, input, cx);
        let view = self.view.downgrade();
        let scope = shown.scope_key.clone();
        cx.spawn(async move |_, cx| {
            let contents = answer.await.map(|contents| (contents.old_contents, contents.new_contents)).map_err(|error| error.text());
            let _ = view.update(cx, |view, cx| if view.showing(&scope) { view.set_contents(&key, contents, cx) });
        })
        .detach();
    }

    // Menus

    fn open_menu(&mut self, menu: Menu, window: &mut Window, cx: &mut Context<Self>) {
        self._menu = Task::ready(());
        self.refs.clear();
        self.commits = None;
        let (label, words) = match menu {
            Menu::Scope => ("Changes to show", "Search turns and commits..."),
            Menu::Base => ("Comparison target", "Search refs..."),
            Menu::Repository => ("Repository", "Search repositories..."),
        };
        let picker = cx.new(|cx| Picker::new(label, words, window, cx));
        let subscription = cx.subscribe_in(&picker, window, |this, _, event: &PickerEvent<Pick>, window, cx| {
            if let PickerEvent::Search(query) = event {
                if matches!(this.menu, Some((Menu::Base, ..))) {
                    this.search_refs(query.trim(), cx);
                }
                return;
            }
            if let PickerEvent::Chosen(pick) = event {
                this.pick(pick.clone(), cx);
            }
            this.menu = None;
            this.view.focus_handle(cx).focus(window, cx);
            cx.notify();
        });
        self.menu = Some((menu, picker, subscription));
        self.fill_menu(cx);
        let folder = self.folder().unwrap_or_default();
        let live = self.live.read(cx);
        match menu {
            Menu::Scope => {
                let mut input = json!({ "cwd": folder });
                if let Some(base) = self.chosen().base {
                    input["baseRef"] = base.into();
                }
                let commits = live.call::<ReviewGetBranchCommits>(&self.thread, input, cx);
                self._menu = cx.spawn(async move |this, cx| {
                    let commits = commits.await.map(|found| (found.commits.into_iter().map(|commit| (commit.sha, commit.subject, millis_with_zone(&commit.committed_at))).collect(), found.truncated));
                    let _ = this.update(cx, |this, cx| {
                        this.commits = Some(commits);
                        this.fill_menu(cx);
                    });
                });
            }
            Menu::Base => self.search_refs("", cx),
            Menu::Repository => {}
        }
        cx.notify();
    }

    fn search_refs(&mut self, query: &str, cx: &mut Context<Self>) {
        self.refs.clear();
        self.fill_menu(cx);
        let Some(folder) = self.shown.as_ref().map(|shown| shown.folder.clone()).or_else(|| self.folder()) else { return };
        let live = self.live.read(cx);
        let list = |kind: &str| {
            let mut input = json!({ "cwd": folder, "includeMatchingRemoteRefs": true, "refKind": kind, "limit": 100 });
            if !query.is_empty() {
                input["query"] = query.into();
            }
            live.call::<VcsListRefs>(&self.thread, input, cx)
        };
        let (local, remote) = (list("local"), list("remote"));
        self._menu = cx.spawn(async move |this, cx| {
            let results = [(local.await, false), (remote.await, true)];
            let _ = this.update(cx, |this, cx| {
                let head = this.head();
                for (result, remote) in results {
                    if let Ok(page) = result {
                        this.refs.extend(page.refs.into_iter().filter(|item| remote || item.name != head).map(|item| (item.name, remote)));
                    }
                }
                this.fill_menu(cx);
            });
        });
    }

    fn fill_menu(&mut self, cx: &mut Context<Self>) {
        let Some((menu, picker, _)) = &self.menu else { return };
        let entry = |value: Pick, label: SharedString, detail: SharedString, is_chosen: bool| Entry { value: Some(value), label, detail, is_chosen, is_heading: false };
        let words = |label: SharedString| Entry { value: None, label, detail: "".into(), is_chosen: false, is_heading: false };
        let heading = |label: &'static str| Entry { is_heading: true, ..words(label.into()) };
        let current = self.scope();
        let chosen = self.chosen();
        let mut entries = Vec::new();
        match menu {
            Menu::Scope => {
                let is_repo = !self.chosen().project_is_plain || self.repository().is_some();
                if is_repo {
                    entries.push(entry(Pick::Scope(Scope::Branch), "Changes".into(), "".into(), current == Scope::Branch));
                    entries.push(entry(Pick::Scope(Scope::Uncommitted), "Uncommitted".into(), "".into(), current == Scope::Uncommitted));
                }
                let turns = self.turns();
                if let Some(latest) = turns.first() {
                    let is_latest = current == Scope::Turn(latest.run.clone());
                    entries.push(entry(Pick::Scope(Scope::Latest), "Latest turn".into(), "".into(), is_latest));
                    if turns.len() > 1 {
                        entries.push(entry(Pick::Scope(Scope::WholeThread), "All turns".into(), "".into(), current == Scope::WholeThread));
                    }
                    entries.push(heading("Turn"));
                    entries.extend(turns.iter().enumerate().map(|(at, turn)| entry(Pick::Scope(Scope::Turn(turn.run.clone())), format!("Turn {}", turn.number).into(), ago(millis(&turn.finished_at)), at > 0 && current == Scope::Turn(turn.run.clone()))));
                }
                if is_repo {
                    entries.push(heading("Commits"));
                    match &self.commits {
                        None => entries.push(words("Loading commits...".into())),
                        Some(Err(error)) => entries.push(words(error.text())),
                        Some(Ok((commits, _))) if commits.is_empty() => entries.push(words("No commits on this branch.".into())),
                        Some(Ok((commits, is_cut))) => {
                            entries.extend(commits.iter().map(|(sha, subject, at)| entry(Pick::Scope(Scope::Commit(sha.clone())), subject.clone().into(), format!("{} · {}", &sha[..sha.len().min(7)], ago(*at)).into(), current == Scope::Commit(sha.clone()))));
                            if *is_cut {
                                entries.push(words(format!("Showing latest {} commits", commits.len()).into()));
                            }
                        }
                    }
                }
            }
            Menu::Base => {
                entries.push(entry(Pick::Base(None), "Automatic".into(), "".into(), chosen.base.is_none()));
                entries.extend(self.refs.iter().map(|(name, is_remote)| entry(Pick::Base(Some(name.clone())), name.clone().into(), if *is_remote { "Remote" } else { "" }.into(), chosen.base.as_ref() == Some(name))));
            }
            Menu::Repository => {
                let sections = self.shown.as_ref().map(|shown| shown.sections.clone()).unwrap_or_default();
                if current.is_git() {
                    let own = self.repository().map(|repository| repository.path.clone());
                    if !self.chosen().project_is_plain {
                        let project = self.place.as_ref().map(|place| place.project.clone()).unwrap_or_default();
                        entries.push(entry(Pick::Repository(None), project, "".into(), own.is_none()));
                    }
                    let known = self.place.iter().flat_map(|place| &place.repositories);
                    entries.extend(known.map(|repository| entry(Pick::Repository(Some(repository.path.clone())), repository.name.clone(), "".into(), own.as_ref() == Some(&repository.path))));
                } else {
                    entries.push(entry(Pick::Repository(None), "All repositories".into(), "".into(), chosen.section.is_none()));
                    entries.extend(sections.into_iter().map(|(path, name)| { let is_chosen = chosen.section.as_ref() == Some(&path); entry(Pick::Repository(Some(path)), name, "".into(), is_chosen) }));
                }
            }
        }
        picker.clone().update(cx, |picker, cx| picker.set(entries, cx));
    }

    fn pick(&mut self, pick: Pick, cx: &mut Context<Self>) {
        match pick {
            // Chosen again, a commit gives way to the branch it is on.
            Pick::Scope(scope @ Scope::Commit(_)) if self.scope() == scope => self.show_scope(Scope::Branch, cx),
            Pick::Scope(scope) => self.show_scope(scope, cx),
            Pick::Base(base) => {
                self.choice().base = base;
                self.show_scope(Scope::Branch, cx);
            }
            Pick::Repository(path) if self.scope().is_git() => {
                let keeps = self.scope() == Scope::Uncommitted;
                let choice = self.choice();
                // A commit or base of the repository left means nothing in the next one.
                (choice.repository, choice.base) = (path, None);
                choice.scope = Some(if keeps { Scope::Uncommitted } else { Scope::Branch });
                self.commits = None;
                self.start(cx);
            }
            Pick::Repository(section) => {
                self.choice().section = section;
                self.pass_on(cx);
            }
        }
    }

    fn head(&self) -> String {
        let source = self.shown.as_ref().and_then(|shown| shown.source.as_ref()).and_then(|source| source.head_ref.clone());
        source.or_else(|| self.status.as_ref().and_then(|status| status.ref_name.clone())).unwrap_or("HEAD".into())
    }

    // Drawing

    fn menu_button(&self, menu: Menu, label: SharedString, name: String, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let is_open = self.menu.as_ref().is_some_and(|(open, _, _)| *open == menu);
        let picker = self.menu.as_ref().filter(|_| is_open).map(|(_, picker, _)| picker.clone());
        let panel = cx.entity().downgrade();
        let id = match menu {
            Menu::Scope => "diff-scope",
            Menu::Base => "diff-base",
            Menu::Repository => "diff-repository",
        };
        let button = Button::new(id).small().map(|button| if menu == Menu::Scope { button.secondary() } else { button.ghost() }).accessibility_label(name).child(div().max_w(px(180.)).truncate().child(label)).child(Icon::new(IconName::ChevronDown).size(px(13.)).text_color(cx.theme().muted_foreground));
        Popover::new((id, 1usize))
            .anchor(Anchor::TopLeft)
            .open(is_open)
            .on_open_change(move |open, window, cx| {
                let open = *open;
                let _ = panel.update(cx, |this, cx| {
                    if open {
                        this.open_menu(menu, window, cx);
                    } else if this.menu.as_ref().is_some_and(|(open, _, _)| *open == menu) {
                        this.menu = None;
                        cx.notify();
                    }
                });
            })
            .trigger(button)
            .content(move |_, _, _| div().p_1().children(picker.clone()))
    }

    fn render_header(&self, width: Pixels, cx: &mut Context<Self>) -> impl IntoElement {
        let colors = cx.theme().colors;
        let view = self.view.read(cx);
        let options = view.options();
        let (folded, has_files) = (view.all_folded(), view.file_count() > 0);
        let palette = Palette::new(options.is_colorblind, cx);
        let scope = self.scope();
        let latest = self.turns().first().is_some_and(|turn| scope == Scope::Turn(turn.run.clone()));
        let (name, title) = match &scope {
            Scope::Turn(_) if latest => ("Latest turn".into(), "Latest turn".to_owned()),
            _ => { let name = self.section().1; (name.clone(), name.to_string()) }
        };
        let shown = self.shown.as_ref();
        let muted = |icon: IconName| Icon::new(icon).size(px(14.)).text_color(colors.muted_foreground);
        let tool = |id: &'static str, icon: IconName, label: SharedString| Button::new(id).ghost().small().icon(muted(icon)).accessibility_label(label.clone()).tooltip(label);
        let tests = shown.map_or(0, |shown| shown.files.iter().filter(|file| is_test(&file.diff.path)).count());
        let total = shown.filter(|shown| !shown.files.is_empty()).map(|shown| shown.counts.unwrap_or_else(|| shown.files.iter().fold((0, 0), |sum, file| (sum.0 + file.counts.0, sum.1 + file.counts.1))));
        let base = shown.and_then(|shown| shown.source.as_ref()).and_then(|source| source.base_ref.clone()).or(self.chosen().base).unwrap_or("Automatic".into());
        let head = self.head();
        let has_repositories = if scope.is_git() { self.place.as_ref().is_some_and(|place| !place.repositories.is_empty()) } else { shown.is_some_and(|shown| !shown.sections.is_empty()) };
        let repository: SharedString = if scope.is_git() {
            self.repository().map(|repository| repository.name.clone()).or(self.place.as_ref().map(|place| place.project.clone())).unwrap_or_default()
        } else {
            let chosen = self.chosen().section;
            shown.and_then(|shown| shown.sections.iter().find(|(path, _)| Some(path) == chosen.as_ref())).map_or("All repositories".into(), |(_, name)| name.clone())
        };
        let is_busy = self.is_loading || !self.asked.is_empty();
        let compact = width < px(620.);
        let refs = h_flex()
            .map(|refs| if compact { refs.w_full() } else { refs.flex_1() })
            .min_w_0()
            .gap_1()
            .overflow_hidden()
            .child(self.menu_button(Menu::Scope, name, format!("Diff scope: {title}"), cx))
            .when_some(if let Scope::Commit(sha) = &scope { Some(sha[..sha.len().min(7)].to_owned()) } else { None }, |refs, sha| refs.child(div().flex_none().px_1().text_xs().font_family(cx.theme().mono_font_family.clone()).text_color(colors.muted_foreground).child(sha)))
            .when(has_repositories, |refs| refs.child(self.menu_button(Menu::Repository, repository.clone(), format!("Repository: {repository}"), cx)))
            .when(scope == Scope::Branch, |refs| {
                refs.when(width > px(560.), |refs| refs.child(div().max_w(px(190.)).truncate().text_xs().text_color(colors.muted_foreground).child(head)).child(muted(IconName::ArrowRight)))
                    .when(width <= px(560.), |refs| refs.child(div().text_xs().text_color(colors.muted_foreground).child("vs")))
                    .child(self.menu_button(Menu::Base, base.clone().into(), format!("Change comparison target. Currently {base}"), cx))
            });
        h_flex()
            .id("diff-toolbar")
            .when(compact, |bar| bar.flex_col().items_start().py_1())
            .role(Role::Toolbar)
            .aria_label("Diff")
            .flex_none()
            .min_h(px(40.))
            .px_2()
            .gap_1()
            .border_b_1()
            .border_color(colors.border)
            .child(refs)
            .child(
                h_flex()
                    .flex_none()
                    .gap(px(2.))
                    .children(total.map(|(added, removed)| counts(added, removed, &palette).mr_1()))
                    .when(scope.is_git(), |tools| {
                        let label = if is_busy { "Refreshing diff" } else { "Refresh diff" };
                        tools.child(tool("refresh-diff", IconName::RefreshCw, label.into()).opacity(if is_busy { 0.5 } else { 1. }).on_click(cx.listener(|this, _, _, cx| this.load(true, cx))))
                    })
                    .when(has_files, |tools| {
                        let (icon, label) = if folded { (IconName::ChevronsUpDown, "Expand all files") } else { (IconName::ChevronsDownUp, "Collapse all files") };
                        tools.child(tool("fold-all", icon, label.into()).on_click(cx.listener(move |this, _, _, cx| this.view.update(cx, |view, cx| view.fold_all(!folded, cx)))))
                    })
                    .child(
                        ButtonGroup::new("diff-layout")
                            .ghost()
                            .small()
                            .child(Button::new("stacked").icon(muted(IconName::Rows3)).accessibility_label("Stacked diff view").tooltip("Stacked diff view").selected(!options.split))
                            .child(Button::new("split").icon(muted(IconName::Columns2)).accessibility_label("Split diff view").tooltip("Split diff view").selected(options.split))
                            .on_click(cx.listener(|this, chosen: &Vec<usize>, _, cx| {
                                let split = chosen.contains(&1);
                                this.set_options(|options| options.split = split, cx);
                                crate::preferences::remember_diff(&this.live, "diffLayout", split.then(|| "split".into()), cx);
                            })),
                    )
                    .child(tool("wrap", IconName::TextWrap, if options.wrap { "Disable line wrapping" } else { "Enable line wrapping" }.into()).selected(options.wrap).on_click(cx.listener(|this, _, _, cx| this.set_options(|options| options.wrap = !options.wrap, cx))))
                    .child(tool("whitespace", IconName::Pilcrow, if self.hides_whitespace { "Show whitespace changes" } else { "Hide whitespace changes" }.into()).selected(self.hides_whitespace).on_click(cx.listener(|this, _, _, cx| {
                        this.hides_whitespace = !this.hides_whitespace;
                        crate::preferences::remember_diff(&this.live, "diffIgnoreWhitespace", Some(this.hides_whitespace.into()), cx);
                        this.load(false, cx);
                    })))
                    .when(tests > 0, |tools| {
                        let label = if self.hides_tests { format!("Show {tests} hidden test file{}", if tests == 1 { "" } else { "s" }).into() } else { "Hide test files".into() };
                        tools.child(tool("hide-tests", IconName::FlaskConicalOff, label).selected(self.hides_tests).on_click(cx.listener(|this, _, _, cx| {
                            this.hides_tests = !this.hides_tests;
                            crate::preferences::remember_diff(&this.live, "rs3.diffHideTestFiles", this.hides_tests.then_some(true.into()), cx);
                            this.pass_on(cx);
                        })))
                    })
                    .when(has_files, |tools| {
                        tools.child(tool("file-tree", IconName::FolderTree, if self.shows_tree { "Hide file tree" } else { "Show file tree" }.into()).selected(self.shows_tree).on_click(cx.listener(|this, _, window, cx| {
                            this.shows_tree = !this.shows_tree;
                            if this.shows_tree {
                                this.tree.read(cx).focus.clone().focus(window, cx);
                            } else {
                                this.view.focus_handle(cx).focus(window, cx);
                            }
                            crate::preferences::remember_diff(&this.live, "rs3.diffFileTreeOpen", this.shows_tree.then_some(true.into()), cx);
                            cx.notify();
                        })))
                    }),
            )
    }

    pub fn set_options(&mut self, change: impl FnOnce(&mut Options), cx: &mut Context<Self>) {
        self.view.update(cx, |view, cx| {
            let mut options = view.options();
            change(&mut options);
            view.set_options(options, cx);
        });
        cx.notify();
    }

    /// What stands in for the files, if there are none to show.
    fn instead(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let muted = cx.theme().muted_foreground;
        let words = |text: SharedString| div().id("diff-status").role(Role::Status).aria_label(text.clone()).size_full().flex().items_center().justify_center().px_5().text_center().text_xs().text_color(muted).child(text);
        let scope = self.scope();
        if self.thread.is_empty() || self.place.is_none() {
            return Some(words("Select a thread to inspect turn diffs.".into()).into_any_element());
        }
        let is_plain = self.status.as_ref().is_some_and(|status| !status.is_repo) && self.repository().is_none();
        if scope.is_git() && is_plain {
            return Some(words("Turn diffs are unavailable because this project is not a git repository.".into()).into_any_element());
        }
        let shown = self.shown.as_ref();
        if let Some(shown) = shown.filter(|shown| shown.files.is_empty() && !shown.content.is_empty()) {
            let mono = cx.theme().mono_font_family.clone();
            let parts = shown.content.iter().map(|(title, text)| {
                v_flex().gap_1().child(div().text_color(muted).child(*title)).child(div().font_family(mono.clone()).child(if text.is_empty() { "Empty content.".to_owned() } else { text.chars().take(20_000).collect() }))
            });
            return Some(v_flex().id("recorded").size_full().overflow_y_scroll().p_3().gap_3().text_xs().child(div().text_color(muted).child("The provider recorded file content without a diff.")).children(parts).into_any_element());
        }
        let has_files = shown.is_some_and(|shown| !shown.files.is_empty());
        if has_files {
            let tests = shown.map_or(0, |shown| shown.files.len());
            return (self.view.read(cx).file_count() == 0 && self.hides_tests).then(|| {
                h_flex()
                    .size_full()
                    .justify_center()
                    .gap_2()
                    .text_xs()
                    .text_color(muted)
                    .child(format!("{tests} test file{} hidden", if tests == 1 { "" } else { "s" }))
                    .child(Button::new("show-tests").link().xsmall().label("Show test files").on_click(cx.listener(|this, _, _, cx| {
                        this.hides_tests = false;
                        this.pass_on(cx);
                    })))
                    .into_any_element()
            });
        }
        if let Some(error) = &self.error {
            let retry = Button::new("retry-diff").outline().small().label("Retry").on_click(cx.listener(|this, _, _, cx| this.load(true, cx)));
            return Some(v_flex().size_full().items_center().justify_center().gap_2().px_5().child(div().id("diff-error").role(Role::Alert).aria_label(error.text()).text_xs().text_center().text_color(cx.theme().danger).child(error.text())).when(*error != Refusal::NotAllowed, |lines| lines.child(retry)).into_any_element());
        }
        let text = match (&scope, self.is_loading || shown.is_none() || shown.is_some_and(|shown| shown.is_incomplete)) {
            (Scope::Step(_), true) => "Loading tool call diff...",
            (Scope::Turn(_) | Scope::WholeThread | Scope::Latest, true) => "Loading checkpoint diff...",
            (Scope::Uncommitted, true) => "Loading uncommitted changes...",
            (Scope::Commit(_), true) => "Loading commit...",
            (Scope::Branch, true) => "Loading changes...",
            (_, false) => "No net changes in this selection.",
        };
        Some(words(text.into()).into_any_element())
    }

    /// Says what the diff leaves out.
    fn notes(&self) -> Vec<SharedString> {
        let Some(shown) = &self.shown else { return vec![] };
        let mut notes: Vec<SharedString> = Vec::new();
        if shown.is_incomplete && !shown.files.is_empty() {
            notes.push(if self.error.is_some() { "Showing tracked changes. Untracked changes could not be loaded. Refresh to retry." } else { "Showing tracked changes. Checking untracked files..." }.into());
        } else if let (Some(error), false) = (&self.error, shown.files.is_empty()) {
            notes.push(error.text());
        }
        if shown.is_cut {
            notes.push(if shown.counts.is_some() { "This preview exceeds the size limit. Changes shown are incomplete. Totals include all changes." } else { "This preview exceeds the size limit. Changes shown are incomplete." }.into());
        }
        if shown.omitted.1 > 0 {
            notes.push(format!("This tool call changed {} files. The recorded patch omits {} of them.", grouped(shown.omitted.0), grouped(shown.omitted.1)).into());
        }
        notes
    }
}

impl Render for DiffPanel {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let colors = cx.theme().colors;
        let measured = window.use_keyed_state("diff-panel-width", cx, |_, _| px(700.));
        let width = *measured.read(cx);
        let instead = self.instead(cx);
        let has_files = instead.is_none();
        let cached = !window.is_a11y_active();
        let view = if cached { self.view.clone().cached(StyleRefinement::default().size_full()).into_any_element() } else { self.view.clone().into_any_element() };
        let notes = self.notes().into_iter().enumerate().map(|(index, note)| div().id(("diff-note", index)).role(Role::Note).aria_label(note.clone()).flex_none().px_3().py(px(6.)).border_b_1().border_color(colors.border).bg(colors.muted).text_size(px(11.)).text_color(colors.muted_foreground).child(note));
        let tree = (self.shows_tree && has_files).then(|| {
            let start = cx.entity();
            div()
                .relative()
                .h_full()
                .flex_none()
                .w(self.tree_width.min((width - px(250.)).max(px(120.))))
                .border_l_1()
                .border_color(colors.border)
                .child(self.tree.clone())
                .child(
                    div()
                        .id("resize-tree")
                        .role(Role::Splitter)
                        .aria_label("Resize Changes files")
                        .absolute()
                        .left(px(-3.))
                        .top_0()
                        .bottom_0()
                        .w(px(6.))
                        .cursor_col_resize()
                        .on_drag(TreeEdge, |edge, _, _, cx| cx.new(|_| edge.clone()))
                        .on_drag_move(move |event: &DragMoveEvent<TreeEdge>, _, cx| {
                            let to = event.event.position.x;
                            start.update(cx, |this, cx| {
                                let right = this.right_edge;
                                this.tree_width = (right - to).clamp(px(120.), px(800.));
                                cx.notify();
                            });
                        }),
                )
        });
        let panel = cx.entity().downgrade();
        v_flex()
            .id("diff-panel")
            .on_action(cx.listener(|this, _: &super::tree::BackToDiff, window, cx| this.view.focus_handle(cx).focus(window, cx)))
            .test_support()
            .role(Role::Region)
            .aria_label(Self::TITLE)
            .relative()
            .size_full()
            .min_w_0()
            .bg(colors.background)
            .child(
                canvas(
                    move |bounds, _, cx| {
                        if *measured.read(cx) != bounds.size.width {
                            measured.update(cx, |width, cx| {
                                *width = bounds.size.width;
                                cx.notify();
                            });
                        }
                        let _ = panel.update(cx, |this, _| this.right_edge = bounds.right());
                    },
                    |_, _, _, _| (),
                )
                .absolute()
                .size_full(),
            )
            .child(self.render_header(width, cx))
            .children(notes)
            .child(h_flex().flex_1().min_h_0().w_full().items_stretch().child(div().flex_1().min_w_0().h_full().map(|body| match instead {
                Some(instead) => body.child(instead),
                None => body.child(view),
            })).children(tree))
    }
}

#[derive(Clone)]
struct TreeEdge;

impl Render for TreeEdge {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        Empty
    }
}

/// Adds the untracked files to a list that had only the tracked ones.
fn complete(tracked: Preview, rest: Preview) -> Preview {
    let mode = rest.completion_mode.as_ref().map(|mode| mode.as_str().to_owned());
    let whole = Preview { incomplete: None, completion_token: None, generated_at: rest.generated_at.clone(), ..tracked };
    match mode.as_deref() {
        Some("unchanged") => whole,
        Some("append-files") => {
            let mut more: HashMap<String, Source> = rest.sources.into_iter().map(|source| (source.kind.as_str().to_owned(), source)).collect();
            let sources = whole.sources.into_iter().map(|source| match more.remove(source.kind.as_str()) {
                Some(delta) => {
                    let files = source.files.into_iter().chain(delta.files.clone()).flatten().collect();
                    Source { files: Some(files), ..delta }
                }
                None => source,
            });
            Preview { sources: sources.collect(), ..whole }
        }
        _ => rest,
    }
}

/// The files of a source in the panel's order.
fn list(source: &Source) -> Vec<Listed> {
    let mut listed: Vec<Listed> = source
        .files
        .iter()
        .flatten()
        .map(|file| Listed {
            key: key("", &file.path, file.previous_path.as_deref()),
            path: file.path.clone(),
            previous: file.previous_path.clone(),
            change: file.change_type.clone(),
            counts: (file.additions.0 as usize, file.deletions.0 as usize),
            fingerprint: file.fingerprint.clone(),
        })
        .collect();
    listed.sort_by(|a, b| compare_paths(&a.path, &b.path));
    let mut seen = HashMap::new();
    listed.iter_mut().for_each(|file| file.key = again(&file.key, &mut seen));
    listed
}

/// Names a file across refreshes: its section, its old and its new path.
fn key(section: &str, path: &str, previous: Option<&str>) -> SharedString {
    format!("{section}\u{1}{}\u{1}{path}", previous.unwrap_or(path)).into()
}

/// Tells apart blocks for the same path, as a file that became a link has.
fn again(key: &SharedString, seen: &mut HashMap<SharedString, usize>) -> SharedString {
    let count = seen.entry(key.clone()).or_default();
    *count += 1;
    if *count == 1 { key.clone() } else { format!("{key}\u{1}{count}").into() }
}

fn keyed(files: Vec<(String, FileDiff)>) -> Vec<File> {
    let mut seen = HashMap::new();
    let mut files: Vec<File> = files.into_iter().map(|(section, file)| File::new(key(&section, &file.path, file.previous_path.as_deref()), file)).collect();
    files.sort_by(|a, b| compare_paths(&a.diff.path, &b.diff.path));
    files.iter_mut().for_each(|file| file.key = again(&file.key, &mut seen));
    files
}

fn is_image(path: &str) -> bool {
    let kind = path.rsplit('.').next().unwrap_or("").to_lowercase();
    ["png", "jpg", "jpeg", "gif", "webp", "svg", "bmp", "ico"].contains(&kind.as_str())
}

/// Git writes commit times with a zone, such as `2026-12-24T17:20:03+02:00`.
fn millis_with_zone(text: &str) -> i64 {
    let (time, zone) = match text.char_indices().skip(19).find(|(_, c)| matches!(c, '+' | '-' | 'Z')) {
        Some((at, _)) => text.split_at(at),
        None => (text, "Z"),
    };
    let minutes = zone.get(1..).and_then(|zone| zone.split_once(':')).and_then(|(hours, minutes)| Some(hours.parse::<i64>().ok()? * 60 + minutes.parse::<i64>().ok()?)).unwrap_or(0);
    millis(&format!("{}Z", time.split('.').next().unwrap_or(time))) - if zone.starts_with('-') { -minutes } else { minutes } * 60_000
}

fn ago(at: i64) -> SharedString {
    let minutes = (now() - at).max(0) / 60_000;
    match minutes {
        0 => "just now".into(),
        1..60 => format!("{minutes}m ago").into(),
        60..1440 => format!("{}h ago", minutes / 60).into(),
        _ => format!("{}d ago", minutes / 1440).into(),
    }
}

#[cfg(test)]
mod tests {
    use super::{millis, millis_with_zone};

    #[test]
    fn commit_times_have_zones() {
        assert_eq!(millis_with_zone("2026-12-24T17:20:03+02:00"), millis("2026-12-24T15:20:03Z"));
        assert_eq!(millis_with_zone("2026-12-24T17:20:03-01:30"), millis("2026-12-24T18:50:03Z"));
        assert_eq!(millis_with_zone("2026-12-24T17:20:03Z"), millis("2026-12-24T17:20:03Z"));
    }
}
