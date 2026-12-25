//! Which tabs the panel beside a thread has. Follows `rightPanelStore.ts`, whose saved form this
//! shares; `panel_tests.rs` compares the two.
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use std::collections::{BTreeMap, HashSet};

const CLOSED_KEPT: usize = 20;

/// One tab. `kind` says which view shows it, and `data` is that view's own.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Surface {
    pub id: String,
    pub kind: String,
    #[serde(flatten)]
    pub data: Map<String, Value>,
}

impl Surface {
    /// A tab there is one of, named by its kind.
    pub fn single(kind: &str) -> Self {
        Self { id: kind.into(), kind: kind.into(), data: Map::new() }
    }

    pub fn new(id: impl Into<String>, kind: &str, data: Value) -> Self {
        Self { id: id.into(), kind: kind.into(), data: if let Value::Object(data) = data { data } else { Map::new() } }
    }

    fn file(path: &str, line: Option<u64>, request: u64, preview: bool) -> Self {
        let mut surface = Self::new(format!("file:{path}"), "file", json!({ "relativePath": path, "revealLine": line, "revealRequestId": request }));
        if preview {
            surface.data.insert("tabMode".into(), "preview".into());
        }
        surface
    }

    pub fn text(&self, key: &str) -> Option<&str> {
        self.data.get(key)?.as_str()
    }

    /// A tab the next opened file replaces.
    pub fn is_preview(&self) -> bool {
        self.kind == "file" && self.text("tabMode") == Some("preview") && !self.data.contains_key("attachment")
    }
}

/// The panel of one thread.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Tabs {
    pub is_open: bool,
    pub active_surface_id: Option<String>,
    pub surfaces: Vec<Surface>,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub maximized: bool,
}

impl Tabs {
    fn is_unused(&self) -> bool {
        !self.is_open && self.active_surface_id.is_none() && self.surfaces.is_empty()
    }

    fn index(&self, id: &str) -> Option<usize> {
        self.surfaces.iter().position(|surface| surface.id == id)
    }

    pub fn active(&self) -> Option<&Surface> {
        self.surfaces.get(self.index(self.active_surface_id.as_deref()?)?)
    }

    pub fn open(&mut self, surface: Surface) {
        self.is_open = true;
        self.active_surface_id = Some(surface.id.clone());
        if self.index(&surface.id).is_none() {
            self.surfaces.push(surface);
        }
    }

    pub fn open_file(&mut self, path: &str, line: Option<u64>, request: u64, preview: bool) {
        if path == "." {
            return self.open(Surface::single("files"));
        }
        self.surfaces.retain(|surface| surface.kind != "files");
        let path = file_path(path);
        let existing = self.index(&format!("file:{path}"));
        let preview = preview && existing.is_none_or(|at| self.surfaces[at].is_preview());
        let surface = Surface::file(path, line.map(|line| line.max(1)), request, preview);
        self.is_open = true;
        self.active_surface_id = Some(surface.id.clone());
        let replaced = existing.or_else(|| self.surfaces.iter().position(|surface| preview && surface.is_preview()));
        match replaced {
            Some(at) => self.surfaces[at] = surface,
            None => self.surfaces.push(surface),
        }
    }

    /// Makes a preview tab stay when another file is opened.
    pub fn keep_file(&mut self, path: &str) {
        let id = format!("file:{}", file_path(path));
        if let Some(surface) = self.surfaces.iter_mut().find(|surface| surface.id == id && surface.is_preview()) {
            surface.data.remove("tabMode");
        }
    }

    pub fn activate(&mut self, id: &str) {
        if self.index(id).is_some() {
            self.is_open = true;
            self.active_surface_id = Some(id.into());
        }
    }

    pub fn close(&mut self, ids: &[String]) {
        let closing: HashSet<&str> = ids.iter().map(String::as_str).collect();
        let stays = |surface: &Surface| !closing.contains(surface.id.as_str());
        let before = self.surfaces.len();
        let next = self.active_surface_id.as_deref().filter(|id| closing.contains(id)).map(|id| {
            let at = self.index(id).unwrap_or(0);
            self.surfaces[..at].iter().filter(|surface| stays(surface)).count()
        });
        self.surfaces.retain(stays);
        if self.surfaces.len() == before {
            return;
        }
        if let Some(at) = next {
            self.active_surface_id = self.surfaces.get(at).or(self.surfaces.last()).map(|surface| surface.id.clone());
        }
        self.is_open &= !self.surfaces.is_empty();
    }

    pub fn close_others(&mut self, id: &str) {
        if self.surfaces.len() > 1 && self.index(id).is_some() {
            self.surfaces.retain(|surface| surface.id == id);
            self.is_open = true;
            self.active_surface_id = Some(id.into());
        }
    }

    pub fn close_to_right(&mut self, id: &str) {
        let Some(at) = self.index(id).filter(|at| at + 1 < self.surfaces.len()) else { return };
        self.surfaces.truncate(at + 1);
        if self.active().is_none() {
            self.active_surface_id = Some(id.into());
        }
    }

    pub fn close_all(&mut self) {
        if !self.surfaces.is_empty() {
            *self = Self { maximized: self.maximized, ..Self::default() };
        }
    }

    /// Moves tabs to where another one is, past it when they come from its left.
    pub fn move_to(&mut self, ids: &[String], target: &str) {
        let moves = |surface: &Surface| ids.contains(&surface.id);
        let (Some(first), Some(to)) = (self.surfaces.iter().position(moves), self.index(target)) else { return };
        if ids.iter().any(|id| id == target) {
            return;
        }
        let (mut moving, mut rest): (Vec<_>, Vec<_>) = std::mem::take(&mut self.surfaces).into_iter().partition(moves);
        moving.iter_mut().filter(|surface| surface.is_preview()).for_each(|surface| drop(surface.data.remove("tabMode")));
        let at = rest.iter().position(|surface| surface.id == target).unwrap_or(0) + usize::from(first < to);
        rest.splice(at..at, moving);
        self.surfaces = rest;
    }

    pub fn update(&mut self, id: &str, data: Value) {
        if let (Some(at), Value::Object(data)) = (self.index(id), data) {
            self.surfaces[at].data.extend(data);
        }
    }
}

/// Entry paths use '/', also on Windows.
fn file_path(path: &str) -> &str {
    let bytes = path.as_bytes();
    let is_drive = bytes.len() > 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' && bytes[2..].iter().all(|byte| *byte == b'/');
    if is_drive {
        return path;
    }
    match path.trim_end_matches('/') {
        "" => path,
        path => path,
    }
}

/// Every thread's panel, and the tabs closed last, newest first.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Panels {
    pub by_thread_key: BTreeMap<String, Tabs>,
    pub closed: Vec<(String, Surface)>,
}

impl Panels {
    pub fn get(&self, thread: &str) -> Tabs {
        self.by_thread_key.get(thread).cloned().unwrap_or_default()
    }

    pub fn change(&mut self, thread: &str, change: impl FnOnce(&mut Tabs)) {
        let mut tabs = self.get(thread);
        change(&mut tabs);
        if tabs.is_unused() {
            self.by_thread_key.remove(thread);
        } else {
            self.by_thread_key.insert(thread.into(), tabs);
        }
    }

    /// Changes a panel and remembers the tabs that went, for [`Panels::reopen`].
    pub fn close(&mut self, thread: &str, change: impl FnOnce(&mut Tabs)) {
        let before = self.get(thread);
        self.change(thread, change);
        let after = self.get(thread);
        let is_active = |surface: &&Surface| before.active_surface_id.as_deref() == Some(surface.id.as_str());
        let gone = || before.surfaces.iter().filter(|surface| after.index(&surface.id).is_none());
        // The active one is remembered last, so it comes back first.
        for surface in gone().filter(|surface| !is_active(surface)).chain(gone().filter(is_active)) {
            // A closed terminal has ended.
            if surface.kind == "terminal" {
                continue;
            }
            self.closed.retain(|(owner, other)| owner != thread || other.id != surface.id);
            self.closed.insert(0, (thread.into(), surface.clone()));
            self.closed.truncate(CLOSED_KEPT);
        }
    }

    /// Takes the tab closed last whose thread is still there and which is not already open.
    pub fn reopen(&mut self, exists: impl Fn(&str) -> bool) -> Option<(String, Surface)> {
        let is_shown = |(thread, surface): &(String, Surface)| self.by_thread_key.get(thread).is_some_and(|tabs| tabs.is_open && tabs.index(&surface.id).is_some());
        let at = self.closed.iter().position(|entry| exists(&entry.0) && !is_shown(entry))?;
        Some(self.closed.remove(at))
    }

    /// A thread that started takes over the panel of its draft.
    pub fn rename(&mut self, from: &str, to: &str) {
        if let Some(tabs) = self.by_thread_key.remove(from) {
            self.by_thread_key.insert(to.into(), tabs);
        }
        self.closed.iter_mut().filter(|(owner, _)| owner == from).for_each(|(owner, _)| *owner = to.into());
    }

    pub fn forget(&mut self, thread: &str) {
        self.by_thread_key.remove(thread);
        self.closed.retain(|(owner, _)| owner != thread);
    }
}
