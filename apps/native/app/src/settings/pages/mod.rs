//! What pages show besides the plain settings.
pub mod about;
pub mod access;
pub mod appearance;
pub mod archive;
pub mod card;
pub mod connections;
pub mod diagnostics;
mod join;
pub mod keybindings;
mod labs;
pub mod nodes;
pub mod previews;
pub mod projects;
pub mod providers;
pub mod sites;
pub mod source_control;
pub mod sources;
pub mod storage;
pub mod tasks;
pub mod threads;
pub mod tools;

use super::{Page, Settings, rpc::UpdateSettings};
use gpui_kit::{AnyElement, App, AppContext as _, Context, Task, Window};
use rs3_core::settings::scoped::is_locked;
use serde_json::{Value, json};

/// What pages hold while they are shown.
#[derive(Default)]
pub struct State {
    pub about: about::State,
    pub access: access::State,
    pub archive: archive::State,
    pub connections: connections::State,
    pub diagnostics: diagnostics::State,
    pub keybindings: keybindings::State,
    pub nodes: nodes::State,
    pub providers: providers::State,
    pub source_control: source_control::State,
    pub storage: storage::State,
    pub tasks: tasks::State,
    pub tools: tools::State,
}

impl State {
    /// Another page or another scope: what was loaded for the last one goes, and its streams end.
    pub fn leave(&mut self) {
        *self = Self::default();
    }
}

/// Sends a change of an environment's settings that a form waits for.
pub fn patch(this: &Settings, environment: &str, patch: Value, cx: &App) -> Task<Result<(), String>> {
    let work = this.hub.read(cx).call::<UpdateSettings>(environment, json!({ "patch": patch }), cx);
    cx.background_spawn(async move { work.await.map(drop) })
}

/// The environment's own word for a setting an administrator fixed.
pub fn managed(this: &Settings, environment: &str, path: &str, cx: &App) -> Option<String> {
    let remote = this.hub.read(cx).remote(environment)?;
    is_locked(remote.policy(), path).then(|| format!("Managed by {}.", remote.policy()["organization"].as_str().unwrap_or("your organization")))
}

/// Reads Effect's way of saying that something may be missing.
pub fn some(value: &Value) -> &Value {
    match value["_tag"].as_str() {
        Some("Some") => &value["value"],
        Some("None") => &Value::Null,
        _ => value,
    }
}

/// Loads what the page needs for its scope, once.
pub fn refresh(this: &mut Settings, window: &mut Window, cx: &mut Context<Settings>) {
    match this.page {
        Page::Access => access::refresh(this, cx),
        Page::Archive => archive::refresh(this, cx),
        Page::Diagnostics => diagnostics::refresh(this, cx),
        Page::Environments => nodes::refresh(this, cx),
        Page::Maintenance | Page::Worktrees => storage::refresh(this, cx),
        Page::SourceControl => source_control::refresh(this, cx),
        Page::ScheduledTasks => tasks::refresh(this, cx),
        Page::Tools => tools::refresh(this, cx),
        _ => {}
    }
    let _ = window;
}

/// Above the plain settings of the page.
pub fn before(this: &mut Settings, window: &mut Window, cx: &mut Context<Settings>) -> Vec<AnyElement> {
    match this.page {
        Page::About => about::render(this, cx),
        Page::Access => access::render(this, cx),
        Page::Archive => archive::render(this, window, cx),
        Page::Diagnostics => diagnostics::render(this, window, cx),
        Page::Environments => connections::render(this, window, cx),
        Page::Keybindings => keybindings::render(this, window, cx),
        Page::Labs => labs::notice(this, cx).into_iter().collect(),
        Page::Licenses => about::licenses(this, window, cx),
        Page::Projects => projects::render(this, window, cx),
        Page::Providers => providers::render(this, window, cx),
        Page::ScheduledTasks => tasks::render(this, window, cx),
        Page::Tools => tools::render(this, cx),
        _ => vec![],
    }
}

/// At the end of a section of plain settings.
pub fn inside(this: &mut Settings, section: &str, _: &mut Window, cx: &mut Context<Settings>) -> Vec<AnyElement> {
    match (this.page, section) {
        (Page::Worktrees, "Cleanup") | (Page::Maintenance, "Logs") => storage::cleanup(this, cx),
        _ => vec![],
    }
}

/// Right below a section of plain settings.
pub fn below(this: &mut Settings, section: &str, window: &mut Window, cx: &mut Context<Settings>) -> Vec<AnyElement> {
    match (this.page, section) {
        (Page::SourceControl, "Repositories") => source_control::render(this, window, cx),
        _ => vec![],
    }
}

/// Below the plain settings.
pub fn after(this: &mut Settings, _: &mut Window, cx: &mut Context<Settings>) -> Vec<AnyElement> {
    match this.page {
        Page::Maintenance => storage::database(this, cx).into_iter().chain([diagnostics::entry(this, cx)]).collect(),
        _ => vec![],
    }
}

/// Buttons in the page's title bar.
pub fn header(this: &mut Settings, cx: &mut Context<Settings>) -> Option<AnyElement> {
    match this.page {
        Page::General => Some(threads::restore_defaults(this, cx)),
        _ => None,
    }
}
