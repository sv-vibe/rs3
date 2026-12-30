//! The tree of a folder, with its search by name.
use super::{Changed, Event, Files, fail, file_icon, open_with, tree::{Entry, Row, Tree, parent}};
use crate::{
    live::Workspace,
    model::Change,
    panel::TabView,
    theme::look,
};
use gpui_kit::{
    assets::IconName,
    component::{
        ActiveTheme as _, Icon, Sizable as _, WindowExt as _,
        button::{Button, ButtonVariants as _},
        h_flex,
        input::{Input, InputEvent, InputState},
        menu::{ContextMenuExt as _, PopupMenu, PopupMenuItem},
        v_flex,
    },
    prelude::FluentBuilder as _,
    *,
};
use rs3_core::files::{self, Kind};
use rs3_wire::{
    generated::VcsStatusStreamEvent,
    methods::{ProjectsListEntries, ProjectsReadFile, ProjectsSearchEntries, ProjectsWriteFile, SubscribeVcsStatus},
};
use serde_json::{Value, json};
use std::{cell::Cell, collections::{HashMap, HashSet}, ops::Range, time::Duration};

actions!(files, [SearchNames, PickFile, NextFile, PreviousFile]);

#[derive(Clone)]
pub struct DragFile(pub String);

impl Render for DragFile {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div().rounded_md().px_2().py_1().bg(cx.theme().colors.popover).text_sm().child(self.0.clone())
    }
}

const ROW: f32 = 26.;
const SEARCH_LIMIT: usize = 200;
const ROOTS_KEPT: usize = 20;
const PATHS_KEPT: usize = 100;

pub fn init(cx: &mut App) {
    crate::keys::local("files.explorer.NextFile.arrowdown", "arrowdown", "FileSearch", NextFile, cx);
    crate::keys::local("files.explorer.PreviousFile.arrowup", "arrowup", "FileSearch", PreviousFile, cx);
}

pub struct Explorer {
    files: Entity<Files>,
    picker: bool,
    workspace: Option<Workspace>,
    tree: Tree,
    rows: Vec<Row>,
    /// The row the keys are on, by its path.
    cursor: Option<String>,
    /// The file shown beside the tree.
    pub selected: Option<String>,
    loading: HashSet<String>,
    errors: HashMap<String, SharedString>,
    /// Files with changes git would show, and the folders above them.
    changes: HashMap<String, (i64, i64)>,
    changed_folders: HashSet<String>,
    query: Entity<InputState>,
    found: Option<(Vec<Entry>, bool)>,
    is_searching: bool,
    search: Task<()>,
    search_error: Option<SharedString>,
    status: Option<Task<()>>,
    scroll: UniformListScrollHandle,
    focus: FocusHandle,
    _subscriptions: Vec<Subscription>,
}

impl Focusable for Explorer {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl TabView for Explorer {
    fn title(&self, _: &App) -> SharedString {
        "Files".into()
    }
    fn icon(&self, _: &App) -> Icon {
        Icon::new(IconName::Files)
    }
    fn find(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.query.update(cx, |query, cx| {
            query.focus(window, cx);
            query.select_all(window, cx);
        });
    }
}

impl Explorer {
    pub fn new(files: Entity<Files>, workspace: Option<Workspace>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let query = cx.new(|cx| InputState::new(window, cx).placeholder("Search files"));
        let live = files.read(cx).live.clone();
        let subscriptions = vec![
            cx.subscribe(&files, |this, _, _: &Changed, cx| this.refresh(cx)),
            cx.subscribe_in(&query, window, |this, _, event, window, cx| {
                match event {
                    InputEvent::Change => this.search(true, cx),
                    InputEvent::PressEnter { .. } if !this.is_searching => {
                        let at = this.rows.iter().position(|row| Some(&row.path) == this.cursor.as_ref()).unwrap_or(0);
                        this.act(at, false, window, cx);
                    }
                    _ => {}
                }
            }),
            cx.subscribe(&live.read(cx).model.clone(), |this, _, change, cx| {
                if matches!(change, Change::Environments) {
                    this.reconnected(cx);
                }
            }),
        ];
        let remembered: Vec<(String, Vec<String>)> = files.read(cx).local("fileTreeExpanded");
        let root = workspace.as_ref().map(Workspace::key).unwrap_or_default();
        let wanted = remembered.into_iter().find(|(other, _)| *other == root).map(|(_, paths)| paths.into_iter().collect()).unwrap_or_default();
        let mut tree = Tree::default();
        tree.wanted = wanted;
        let mut this = Self {
            files,
            picker: false,
            workspace,
            tree,
            rows: vec![],
            cursor: None,
            selected: None,
            loading: HashSet::new(),
            errors: HashMap::new(),
            changes: HashMap::new(),
            changed_folders: HashSet::new(),
            query,
            found: None,
            is_searching: false,
            search: Task::ready(()),
            search_error: None,
            status: None,
            scroll: UniformListScrollHandle::new(),
            focus: cx.focus_handle(),
            _subscriptions: subscriptions,
        };
        this.list("".into(), cx);
        this.follow_status(cx);
        this
    }

    fn may_read(&self) -> Option<bool> {
        self.workspace.as_ref()?.may("filesystem:read")
    }

    /// A folder read fails at once while its environment is away, so failed ones are read again.
    fn reconnected(&mut self, cx: &mut Context<Self>) {
        if !self.workspace.as_ref().is_some_and(Workspace::is_connected) {
            return;
        }
        for folder in std::mem::take(&mut self.errors).into_keys().collect::<Vec<_>>() {
            self.list(folder, cx);
        }
        if self.search_error.is_some() {
            self.search(false, cx);
        }
        cx.notify();
    }

    fn list(&mut self, folder: String, cx: &mut Context<Self>) {
        let Some(workspace) = self.workspace.clone() else { return };
        if !self.loading.insert(folder.clone()) {
            return;
        }
        cx.spawn(async move |this, cx| {
            let answer = workspace.call::<ProjectsListEntries>(json!({ "cwd": workspace.folder, "directoryPath": folder })).await;
            let _ = this.update(cx, |this, cx| {
                this.loading.remove(&folder);
                match answer {
                    Ok(listed) => {
                        this.errors.remove(&folder);
                        let entries = listed.entries.into_iter().map(|entry| Entry { path: entry.path, is_folder: entry.kind.as_str() == "directory", is_ignored: entry.ignored == Some(true) });
                        let next = this.tree.list(&folder, entries.collect());
                        next.into_iter().for_each(|folder| this.list(folder, cx));
                        this.update_rows(cx);
                    }
                    Err(problem) => {
                        this.errors.insert(folder, problem.text());
                        cx.notify();
                    }
                }
            });
        })
        .detach();
        cx.notify();
    }

    /// Reads again what may have changed: the root now, the rest once it is on screen.
    pub fn refresh(&mut self, cx: &mut Context<Self>) {
        self.tree.mark_stale();
        self.list("".into(), cx);
        for folder in std::mem::take(&mut self.errors).into_keys().collect::<Vec<_>>() {
            self.list(folder, cx);
        }
        if self.found.is_some() {
            self.search(false, cx);
        }
    }

    fn follow_status(&mut self, cx: &mut Context<Self>) {
        let Some(mut updates) = self.workspace.as_ref().and_then(|workspace| workspace.follow::<SubscribeVcsStatus>(json!({ "cwd": workspace.folder }))) else { return };
        let workspace = self.workspace.clone();
        self.status = Some(cx.spawn(async move |this, cx| {
            while let Some(event) = updates.next().await {
                // Git may only be busy, such as with a locked index. What was known stays until it answers.
                let Ok(event) = event else { continue };
                let local = match event {
                    VcsStatusStreamEvent::Snapshot(snapshot) => snapshot.local,
                    VcsStatusStreamEvent::LocalUpdated(update) => update.local,
                    _ => continue,
                };
                let root = local.working_tree.root_path.clone();
                let path = |path: &str| match (&workspace, &root) {
                    (Some(workspace), Some(root)) => workspace.relative(&format!("{}/{path}", root.trim_end_matches('/'))),
                    _ => Some(path.to_owned()),
                };
                let changes: HashMap<_, _> = local.working_tree.files.iter().filter_map(|file| Some((path(&file.path)?, (file.insertions, file.deletions)))).collect();
                let _ = this.update(cx, |this, cx| {
                    if this.changes != changes {
                        this.changed_folders = changes.keys().flat_map(|path| path.match_indices('/').map(|(at, _)| path[..at].to_owned())).collect();
                        this.changes = changes;
                        this.refresh(cx);
                    }
                });
            }
        }));
    }

    fn query(&self, cx: &App) -> String {
        self.query.read(cx).value().trim().chars().take(256).collect()
    }

    fn search(&mut self, waits: bool, cx: &mut Context<Self>) {
        let query = self.query(cx);
        self.search_error = None;
        if query.is_empty() {
            self.search = Task::ready(());
            (self.found, self.is_searching) = (None, false);
            return self.update_rows(cx);
        }
        let Some(workspace) = self.workspace.clone() else { return };
        self.is_searching = true;
        self.search = cx.spawn(async move |this, cx| {
            if waits {
                cx.background_executor().timer(Duration::from_millis(120)).await;
            }
            let answer = workspace.call::<ProjectsSearchEntries>(json!({ "cwd": workspace.folder, "query": query, "limit": SEARCH_LIMIT })).await;
            let _ = this.update(cx, |this, cx| {
                this.is_searching = false;
                match answer {
                    Ok(answer) => {
                        let entries = answer.entries.into_iter().map(|entry| Entry { path: entry.path, is_folder: entry.kind.as_str() == "directory", is_ignored: entry.ignored == Some(true) });
                        this.found = Some((entries.collect(), answer.truncated));
                    }
                    Err(problem) => this.search_error = Some(problem.text()),
                }
                this.update_rows(cx);
                this.cursor = this.rows.iter().find(|row| !row.is_folder).map(|row| row.path.clone());
                this.scroll.scroll_to_item(0, ScrollStrategy::Nearest);
            });
        });
        cx.notify();
    }

    fn step(&mut self, delta: isize, cx: &mut Context<Self>) {
        if self.rows.is_empty() { return }
        let current = self.rows.iter().position(|row| Some(&row.path) == self.cursor.as_ref()).unwrap_or(0);
        let next = (current as isize + delta).rem_euclid(self.rows.len() as isize) as usize;
        self.cursor = Some(self.rows[next].path.clone());
        self.scroll.scroll_to_item(next, ScrollStrategy::Nearest);
        cx.notify();
    }

    fn update_rows(&mut self, cx: &mut Context<Self>) {
        self.rows = match &self.found {
            Some((found, _)) => self.tree.found(&self.query(cx), found),
            None => self.tree.rows(),
        };
        cx.notify();
    }

    fn remember(&self, cx: &App) {
        let root = self.workspace.as_ref().map(Workspace::key).unwrap_or_default();
        let files = self.files.read(cx);
        let mut roots: Vec<(String, Vec<String>)> = files.local("fileTreeExpanded");
        roots.retain(|(other, _)| *other != root);
        let mut paths: Vec<String> = self.tree.expanded.iter().chain(&self.tree.wanted).cloned().collect();
        paths.sort_by_key(|path| (path.matches('/').count(), path.clone()));
        paths.truncate(PATHS_KEPT);
        if !paths.is_empty() {
            roots.insert(0, (root, paths));
        }
        roots.truncate(ROOTS_KEPT);
        files.set_local("fileTreeExpanded", &roots, cx);
    }

    fn set_expanded(&mut self, folder: &str, expanded: bool, cx: &mut Context<Self>) {
        if self.tree.set_expanded(folder, expanded) {
            self.list(folder.into(), cx);
        }
        self.remember(cx);
        self.update_rows(cx);
    }

    fn toggle_all(&mut self, cx: &mut Context<Self>) {
        if self.tree.expands_all || self.tree.is_all_expanded() {
            self.tree.collapse_all();
        } else {
            self.tree.expand_all().into_iter().for_each(|folder| self.list(folder, cx));
        }
        self.remember(cx);
        self.update_rows(cx);
    }

    /// Selects a file opened elsewhere and opens the folders above it.
    pub fn reveal(&mut self, path: &str, cx: &mut Context<Self>) {
        if self.selected.as_deref() == Some(path) {
            return;
        }
        self.selected = Some(path.into());
        self.cursor = Some(path.into());
        self.tree.reveal(path).into_iter().for_each(|folder| self.list(folder, cx));
        self.update_rows(cx);
        if let Some(at) = self.rows.iter().position(|row| row.path == path) {
            self.scroll.scroll_to_item(at, ScrollStrategy::Nearest);
        }
    }

    fn open(&mut self, path: &str, preview: bool, window: &mut Window, cx: &mut Context<Self>) {
        if self.picker { window.close_dialog(cx); }
        let preview = preview && !self.picker;
        self.selected = Some(path.into());
        self.cursor = Some(path.into());
        let (files, path) = (self.files.clone(), path.to_owned());
        cx.notify();
        window.defer(cx, move |window, cx| files.update(cx, |files, cx| files.open(&path, None, preview, window, cx)));
    }

    fn act(&mut self, at: usize, preview: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(row) = self.rows.get(at).cloned() else { return };
        self.cursor = Some(row.path.clone());
        if !row.is_folder {
            self.open(&row.path, preview, window, cx);
        } else if self.found.is_none() {
            self.set_expanded(&row.path, !row.is_expanded, cx);
        }
    }

    fn key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        if event.keystroke.modifiers.modified() {
            return;
        }
        let at = self.cursor.as_ref().and_then(|cursor| self.rows.iter().position(|row| row.path == *cursor));
        let row = at.and_then(|at| self.rows.get(at)).cloned();
        let last = self.rows.len().saturating_sub(1);
        let to = match event.keystroke.key.as_str() {
            "down" => at.map_or(0, |at| (at + 1).min(last)),
            "up" => at.map_or(last, |at| at.saturating_sub(1)),
            "home" => 0,
            "end" => last,
            "pagedown" => at.map_or(0, |at| (at + 12).min(last)),
            "pageup" => at.map_or(0, |at| at.saturating_sub(12)),
            "right" => match row {
                Some(row) if row.is_folder && !row.is_expanded => return self.set_expanded(&row.path, true, cx),
                _ => at.map_or(0, |at| (at + 1).min(last)),
            },
            "left" => match (row, at) {
                (Some(row), _) if row.is_expanded => return self.set_expanded(&row.path, false, cx),
                (Some(row), Some(at)) => self.rows[..at].iter().rposition(|other| other.depth < row.depth).unwrap_or(at),
                _ => 0,
            },
            "enter" | "space" => {
                cx.stop_propagation();
                return at.map_or((), |at| self.act(at, false, window, cx));
            }
            "escape" if !self.query(cx).is_empty() => return self.query.update(cx, |query, cx| query.set_value("", window, cx)),
            _ => return,
        };
        cx.stop_propagation();
        self.cursor = self.rows.get(to).map(|row| row.path.clone());
        self.scroll.scroll_to_item(to, ScrollStrategy::Nearest);
        cx.notify();
    }

    fn create(&mut self, folder: String, window: &mut Window, cx: &mut Context<Self>) {
        let input = cx.new(|cx| InputState::new(window, cx).placeholder("Name, or a path such as docs/notes.md"));
        let (view, starts) = (cx.entity(), Cell::new(true));
        window.open_dialog(cx, move |dialog, window, cx| {
            if starts.replace(false) {
                input.focus_handle(cx).focus(window, cx);
            }
            let (view, value, folder) = (view.clone(), input.clone(), folder.clone());
            let place = if folder.is_empty() { "In the project folder".to_owned() } else { format!("In {folder}") };
            dialog.title("New file").w(px(420.)).child(v_flex().gap_2().child(Input::new(&input).aria_label("File name")).child(div().text_xs().text_color(cx.theme().muted_foreground).child(place))).footer(super::footer("Create")).on_ok(move |_, window, cx| {
                let name = value.read(cx).value().trim().trim_matches('/').to_owned();
                if !name.is_empty() {
                    let path = if folder.is_empty() { name } else { format!("{folder}/{name}") };
                    view.update(cx, |this, cx| this.write_new(path, window, cx));
                }
                true
            })
        });
    }

    /// Creates an empty file, unless there is one with this name.
    fn write_new(&mut self, path: String, window: &mut Window, cx: &mut Context<Self>) {
        let Some(workspace) = self.workspace.clone() else { return };
        cx.spawn_in(window, async move |this, cx| {
            let place = |more: Value| {
                let mut input = json!({ "cwd": workspace.folder, "relativePath": path });
                if let (Some(input), Value::Object(more)) = (input.as_object_mut(), more) {
                    input.extend(more);
                }
                input
            };
            let refused = match workspace.call::<ProjectsReadFile>(place(json!({ "allowMissing": true }))).await {
                Ok(found) if found.exists == Some(false) => workspace.call::<ProjectsWriteFile>(place(json!({ "contents": "" }))).await.err().map(|problem| problem.text()),
                Ok(_) => Some(format!("{path} already exists.").into()),
                Err(problem) if ["binary_file", "path_not_file"].iter().any(|code| problem.is(code)) => Some(format!("{path} already exists.").into()),
                Err(problem) => Some(problem.text()),
            };
            let _ = this.update_in(cx, |this, window, cx| match refused {
                Some(reason) => fail("Could not create file", reason, window, cx),
                None => {
                    this.list(parent(&path).into(), cx);
                    this.refresh(cx);
                    this.open(&path, false, window, cx);
                }
            });
        })
        .detach();
    }

    fn row(&self, at: usize, has_focus: bool, cx: &mut Context<Self>) -> AnyElement {
        let Some(row) = self.rows.get(at).cloned() else { return Empty.into_any_element() };
        if !row.is_folder && crate::office::is_office(&row.path) {
            let _ = crate::office::label(&row.path, cx);
        }
        let colors = cx.theme().colors;
        let has_cursor = self.cursor.as_ref() == Some(&row.path);
        let is_selected = if self.picker { has_cursor } else { self.selected.as_ref() == Some(&row.path) };
        let changes = self.changes.get(&row.path).copied();
        let is_changed = changes.is_some() || row.is_folder && self.changed_folders.contains(&row.path);
        let is_loading = self.loading.contains(&row.path);
        let changed: Hsla = if cx.theme().is_dark() { rgb(0xfbbf24).into() } else { rgb(0xb45309).into() };
        let icon = match (row.is_folder, row.is_expanded) {
            (true, true) => IconName::FolderOpen,
            (true, false) => IconName::Folder,
            _ => file_icon(&row.path),
        };
        let mut label = row.name.clone();
        if let Some((added, removed)) = changes {
            label += &format!(", changed, {added} added, {removed} removed");
        }
        if row.is_ignored {
            label += ", ignored";
        }
        let (view, menu_row, workspace) = (cx.entity(), row.clone(), self.workspace.clone());
        let element = div()
            .id(("file", at))
            .role(Role::TreeItem)
            .aria_label(label)
            .aria_level(row.depth + 1)
            .aria_selected(is_selected)
            .when(row.is_folder, |item| item.aria_expanded(row.is_expanded))
            .w_full()
            .h(px(ROW))
            .pl(px(8. + 14. * row.depth as f32))
            .pr_2()
            .flex()
            .items_center()
            .gap(px(6.))
            .text_size(px(13.))
            .cursor_pointer()
            .rounded(px(6.))
            .when(is_selected, |item| item.bg(colors.accent))
            .when(has_cursor, |item| item.border_1().border_color(if has_focus { colors.ring } else { transparent_black() }))
            .hover(|item| item.bg(colors.accent.opacity(0.7)))
            .when(row.is_ignored, |item| item.opacity(0.5))
            .child(div().flex_none().w(px(12.)).when(row.is_folder, |slot| slot.child(Icon::new(if row.is_expanded { IconName::ChevronDown } else { IconName::ChevronRight }).size_3().text_color(colors.muted_foreground))))
            .child(Icon::new(icon).size(px(14.)).text_color(look(cx).sidebar_muted))
            .child(div().flex_1().min_w_0().truncate().when(is_changed, |name| name.text_color(changed)).child(row.name.clone()))
            .when(is_loading, |item| item.child(div().flex_none().text_xs().text_color(colors.muted_foreground).child("Loading…")))
            .when(is_changed && row.is_folder && !row.is_expanded, |item| item.child(div().flex_none().size(px(6.)).rounded_full().bg(changed)))
            .when_some(changes, |item, (added, removed)| {
                item.child(h_flex().flex_none().gap_1().text_xs().when(added > 0, |counts| counts.child(div().text_color(colors.success).child(format!("+{added}")))).when(removed > 0, |counts| counts.child(div().text_color(colors.danger).child(format!("-{removed}")))))
            })
            .when(!row.is_folder, |item| item.on_drag(DragFile(row.path.clone()), |file, _, _, cx| cx.new(|_| file.clone())))
            .on_click(cx.listener(move |this, event: &ClickEvent, window, cx| {
                this.focus.focus(window, cx);
                this.act(at, event.click_count() < 2, window, cx);
            }));
        element
            .context_menu(move |menu, window, cx| match &workspace {
                Some(workspace) => row_menu(workspace, &menu_row, menu, window, &view, cx),
                None => menu,
            })
            .into_any_element()
    }

    fn drawn(&mut self, range: Range<usize>, window: &mut Window, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let stale = self.tree.take_stale(self.rows[range.start.min(self.rows.len())..range.end.min(self.rows.len())].iter());
        if !stale.is_empty() {
            cx.defer_in(window, move |this, _, cx| stale.into_iter().for_each(|folder| this.list(folder, cx)));
        }
        let has_focus = self.focus.is_focused(window);
        range.map(|at| self.row(at, has_focus, cx)).collect()
    }
}

fn row_menu(workspace: &Workspace, row: &Row, menu: PopupMenu, window: &mut Window, view: &Entity<Explorer>, cx: &mut Context<PopupMenu>) -> PopupMenu {
    let (path, is_file) = (row.path.clone(), !row.is_folder);
    let item = |label: &'static str, act: fn(&mut Explorer, &str, &mut Window, &mut Context<Explorer>)| {
        let (view, path) = (view.clone(), path.clone());
        PopupMenuItem::new(label).on_click(move |_, window, cx| view.update(cx, |this, cx| act(this, &path, window, cx)))
    };
    let menu = menu.when(is_file, |menu| menu.item(item("Open in new tab", |this, path, window, cx| this.open(path, false, window, cx))));
    let menu = menu.when(is_file && files::kind(&row.path) == Kind::Markdown, |menu| {
        menu.item(item("Open preview", |this, path, window, cx| {
            this.files.read(cx).set_local("renderMarkdown", &true, cx);
            this.open(path, false, window, cx);
        }))
    });
    let menu = menu.when(is_file && crate::office::is_office(&path), |menu| {
        let label = crate::office::label(&path, cx);
        let (view, path) = (view.clone(), path.clone());
        menu.item(PopupMenuItem::new(label).on_click(move |_, window, cx| {
            let path = path.clone();
            view.update(cx, |this, cx| {
                if let Some(workspace) = this.workspace.clone() {
                    let store = this.files.read(cx).store.clone();
                    crate::office::open_workspace(workspace, store, path, window, cx);
                }
            })
        }))
    });
    let menu = open_with(menu, workspace, &path, true, window, cx);
    let folder = if is_file { parent(&path).to_owned() } else { path.clone() };
    let menu = menu.when(workspace.may("filesystem:write") == Some(true), |menu| {
        let view = view.clone();
        menu.item(PopupMenuItem::new("New file…").on_click(move |_, window, cx| view.update(cx, |this, cx| this.create(folder.clone(), window, cx))))
    });
    menu.when(is_file, |menu| {
        menu.item(item("Download", |this, path, window, cx| {
            if let Some(workspace) = this.workspace.clone() {
                super::save_as(workspace, path.into(), window, cx);
            }
        }))
    })
    .item(item("Copy path", |this, path, _, cx| {
        if let Some(workspace) = &this.workspace {
            cx.write_to_clipboard(ClipboardItem::new_string(workspace.absolute(path)));
        }
    }))
    .item(item("Copy mention", |_, path, _, cx| cx.write_to_clipboard(ClipboardItem::new_string(crate::composer::mention(path)))))
    .item(item("Add to chat", |this, path, _, cx| this.files.update(cx, |_, cx| cx.emit(Event::Mention(path.to_owned().into())))))
}

impl Render for Explorer {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let colors = cx.theme().colors;
        let line = |text: SharedString| div().px_3().py_1().text_xs().text_color(colors.muted_foreground).child(text);
        let Some(workspace) = &self.workspace else {
            return v_flex().size_full().child(line("Files are only available when a project is open.".into())).into_any_element();
        };
        if self.may_read() == Some(false) {
            return v_flex().size_full().child(line("This connection cannot read host files.".into())).into_any_element();
        }
        let project = workspace.project.clone();
        let is_searching = self.found.is_some() || self.is_searching;
        let is_expanded = self.tree.expands_all || self.tree.is_all_expanded();
        let may_write = workspace.may("filesystem:write") == Some(true);
        let button = |id: &'static str, icon: IconName, label: &'static str| Button::new(id).ghost().xsmall().icon(Icon::new(icon).text_color(colors.muted_foreground)).accessibility_label(label).tooltip(label);
        let expand_label = if is_expanded { "Collapse all folders" } else { "Expand all folders" };
        let bar = h_flex()
            .key_context("FileSearch")
            .on_action(cx.listener(|this, _: &NextFile, _, cx| this.step(1, cx)))
            .on_action(cx.listener(|this, _: &PreviousFile, _, cx| this.step(-1, cx)))
            .flex_none()
            .h(px(36.))
            .px_2()
            .gap_1()
            .child(button("refresh-files", IconName::RefreshCw, "Refresh files").on_click(cx.listener(|this, _, _, cx| {
                this.refresh(cx);
                this.files.update(cx, |_, cx| cx.emit(Changed));
            })))
            .child(div().flex_1().min_w_0().child(Input::new(&self.query).small().appearance(false).cleanable(true).aria_label(format!("Search {project} files"))))
            .child(button("search-contents", IconName::TextSearch, "Search file contents").on_click(cx.listener(|this, _, window, cx| {
                let files = this.files.clone();
                window.defer(cx, move |window, cx| Files::search_contents(&files, window, cx));
            })))
            .when(may_write, |bar| bar.child(button("new-file", IconName::FilePlus, "New file").on_click(cx.listener(|this, _, window, cx| {
                let folder = this.cursor.as_deref().map(|cursor| if this.tree.entry(cursor).is_some_and(|entry| entry.is_folder) { cursor.to_owned() } else { parent(cursor).to_owned() }).unwrap_or_default();
                this.create(folder, window, cx);
            }))))
            .when(self.tree.has_folders(), |bar| bar.child(button("expand-files", if is_expanded { IconName::ChevronsDownUp } else { IconName::ChevronsUpDown }, expand_label).on_click(cx.listener(|this, _, _, cx| this.toggle_all(cx)))));
        let error = self.search_error.clone().or_else(|| self.errors.values().next().cloned());
        let is_ready = self.tree.is_listed("");
        let state = if error.is_some() {
            None
        } else if !is_ready || self.is_searching && self.rows.is_empty() {
            Some("Loading files…")
        } else if self.rows.is_empty() {
            Some(if is_searching { "No matching files." } else { "This folder is empty." })
        } else {
            None
        };
        let is_cut = self.found.as_ref().is_some_and(|(_, is_cut)| *is_cut);
        let rows = uniform_list("files", self.rows.len(), cx.processor(Self::drawn)).size_full().px_1().track_scroll(&self.scroll);
        v_flex()
            .size_full()
            .bg(colors.background)
            .child(bar)
            .children(error.map(|error| {
                Button::new("retry-files").ghost().w_full().h_auto().justify_start().text_xs().text_color(colors.danger).label(format!("{error} Click to retry.")).on_click(cx.listener(|this, _, _, cx| this.refresh(cx)))
            }))
            .when(is_cut, |view| view.child(line("More matches available. Refine your search.".into())))
            .children(state.map(|state| div().id("files-state").role(Role::Status).aria_label(state).child(line(state.into()))))
            .child(
                div()
                    .id("file-tree")
                    .role(Role::Tree)
                    .aria_label(format!("{project} files"))
                    .key_context("FileTree")
                    .track_focus(&self.focus)
                    .tab_index(0)
                    .on_action(cx.listener(|this, _: &SearchNames, window, cx| this.find(window, cx)))
                    .on_key_down(cx.listener(Self::key))
                    .flex_1()
                    .min_h_0()
                    .child(rows),
            )
            .into_any_element()
    }
}

impl Files {
    pub fn pick(files: &Entity<Self>, window: &mut Window, cx: &mut App) {
        if window.has_active_dialog(cx) { return }
        let shared = files.read(cx);
        let Some(panel) = shared.panel.upgrade() else { return };
        let Some(workspace) = shared.live.read(cx).workspace(panel.read(cx).thread()) else { return };
        let picker = cx.new(|cx| Explorer { picker: true, ..Explorer::new(files.clone(), Some(workspace), window, cx) });
        let focused = picker.clone();
        window.open_dialog(cx, move |dialog, window, _| {
            let height = (crate::titlebar::room(window).height * 0.65).min(px(540.));
            dialog.title("Open file").w(px(620.)).child(div().h(height).child(picker.clone()))
        });
        window.defer(cx, move |window, cx| focused.update(cx, |picker, cx| picker.find(window, cx)));
    }
}
