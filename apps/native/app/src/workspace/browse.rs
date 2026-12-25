//! A list that walks the folders of a server's machine as a path is typed.
use super::{call, choices::{Asked, Choice, Choices}};
use crate::live::Remote;
use gpui_kit::{
    assets::IconName,
    component::list::{List, ListState},
    *,
};
use rs3_core::workspace::paths;
use rs3_wire::methods::FilesystemBrowse;
use serde_json::json;
use std::{sync::Arc, time::Duration};

#[derive(Clone)]
enum Row {
    /// The folder in the box itself.
    Here,
    Up(String),
    Enter(String),
}

/// The user picked the folder in the box.
pub struct Chosen;

pub struct Browse {
    remote: Arc<Remote>,
    pub path: String,
    /// The folder whose entries are held.
    listed: Option<String>,
    entries: Vec<String>,
    rows: Vec<Row>,
    list: Entity<ListState<Choices>>,
    _load: Task<()>,
}

impl EventEmitter<Chosen> for Browse {}

impl Browse {
    pub fn new(remote: Arc<Remote>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let base = remote.facts.lock().unwrap().settings["addProjectBaseDirectory"].as_str().unwrap_or_default().to_owned();
        let view = cx.weak_entity();
        let ask = move |asked: Asked, window: &mut Window, cx: &mut App| {
            let _ = view.update(cx, |this, cx| match asked {
                Asked::Search(path) => this.type_path(path, Duration::from_millis(100), window, cx),
                Asked::Pick(index) => {
                    match this.rows.get(index).cloned() {
                        Some(Row::Here) => cx.emit(Chosen),
                        Some(Row::Up(path) | Row::Enter(path)) => this.go(path, window, cx),
                        None => {}
                    }
                }
                Asked::Close => component::WindowExt::close_dialog(window, cx),
                Asked::More => {}
            });
        };
        let list = Choices::new("Loading folders…", ask, window, cx);
        let mut this = Self { remote, path: String::new(), listed: None, entries: vec![], rows: vec![], list, _load: Task::ready(()) };
        this.go(paths::initial_query(&base), window, cx);
        this
    }

    pub fn focus(&self, window: &mut Window, cx: &mut App) {
        self.list.update(cx, |list, cx| list.focus(window, cx));
    }

    /// The typed folder exists, as far as the list knows.
    pub fn exists(&self) -> bool {
        let leaf = paths::leaf(&self.path);
        self.listed.as_deref() == Some(paths::folder_of(&self.path)) && (leaf.is_empty() || self.entries.iter().any(|entry| entry == leaf))
    }

    fn go(&mut self, path: String, window: &mut Window, cx: &mut Context<Self>) {
        self.list.update(cx, |list, cx| list.set_query(&path, window, cx));
        self.type_path(path, Duration::ZERO, window, cx);
        self.focus(window, cx);
    }

    fn type_path(&mut self, path: String, after: Duration, window: &mut Window, cx: &mut Context<Self>) {
        if path == self.path && self.listed.is_some() {
            return;
        }
        self.path = path;
        let folder = paths::folder_of(&self.path).to_owned();
        if self.listed.as_ref() == Some(&folder) {
            return self.fill("No folders found.", window, cx);
        }
        (self.listed, self.entries) = (None, vec![]);
        self.fill("Loading folders…", window, cx);
        let remote = self.remote.clone();
        self._load = cx.spawn_in(window, async move |this, cx| {
            if !after.is_zero() {
                cx.background_executor().timer(after).await;
            }
            let found = call::<FilesystemBrowse>(&remote, json!({ "partialPath": folder })).await;
            let _ = this.update_in(cx, |this, window, cx| match found {
                Ok(found) => {
                    (this.listed, this.entries) = (Some(folder), found.entries.into_iter().map(|entry| entry.name).collect());
                    this.fill("No folders found.", window, cx);
                }
                Err(error) => this.fill(error, window, cx),
            });
        });
    }

    fn fill(&mut self, empty: impl Into<SharedString>, window: &mut Window, cx: &mut Context<Self>) {
        let leaf = paths::leaf(&self.path).to_lowercase();
        let mut rows: Vec<(Row, Choice)> = vec![];
        if self.listed.is_some() && leaf.is_empty() {
            rows.push((Row::Here, Choice { label: "Use this folder".into(), icon: Some(IconName::Check), ..Default::default() }));
        }
        if let Some(parent) = paths::parent(&self.path).filter(|_| self.listed.is_some() && leaf.is_empty()) {
            rows.push((Row::Up(parent), Choice { label: "..".into(), icon: Some(IconName::ArrowUp), ..Default::default() }));
        }
        let shown = self.entries.iter().filter(|entry| entry.to_lowercase().starts_with(&leaf) && (leaf.starts_with('.') || !entry.starts_with('.')));
        rows.extend(shown.map(|entry| (Row::Enter(paths::enter(&self.path, entry)), Choice { label: entry.clone().into(), icon: Some(IconName::Folder), ..Default::default() })));
        let choices;
        (self.rows, choices) = rows.into_iter().unzip::<_, _, Vec<_>, Vec<_>>();
        Choices::show(&self.list, choices, empty.into(), true, window, cx);
        cx.notify();
    }
}

impl Render for Browse {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div().w_full().h(px(280.)).child(List::new(&self.list).search_placeholder("Enter a folder path"))
    }
}
