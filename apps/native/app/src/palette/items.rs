//! The rows of commands, threads, projects and settings.
use super::rows::{Act, Group, Item, Place};
use crate::{app::Shell, keys::{self, Command, Listing, commands::NEW_THREAD_IN}, live::Live, model::{Model, now, split}, sidebar::Sidebar};
use gpui_kit::{App, SharedString, Window, assets::IconName};
use rs3_core::search::path_words;
use serde::Deserialize;
use std::rc::Rc;

/// `5m ago`, as the web app writes it.
pub fn ago(at: i64) -> SharedString {
    let minutes = (now() - at).max(0) / 60_000;
    match minutes {
        0 => "just now".into(),
        1..60 => format!("{minutes}m ago").into(),
        60..1440 => format!("{}h ago", minutes / 60).into(),
        _ => format!("{}d ago", minutes / 1440).into(),
    }
}

pub fn command(command: &Command, window: &Window, cx: &App) -> Option<Item> {
    let act = match &command.listing {
        Listing::Hidden => return None,
        Listing::Action => Act::Run(command.run.clone()),
        Listing::Stays => {
            let run = command.run.clone();
            Act::Step(Rc::new(move |_, window, cx| {
                let run = run.clone();
                window.defer(cx, move |window, cx| run(window, cx));
            }))
        }
        Listing::Menu(groups) => Act::Menu(Rc::new(groups(window, cx))),
    };
    let title = (command.offer)(window, cx)?;
    let icon = if title.starts_with("Unpin") { IconName::PinOff } else { command.icon };
    Some(Item {
        command: Some(command.id.clone()),
        strong_from: title.starts_with(NEW_THREAD_IN).then_some(NEW_THREAD_IN.len()),
        description: command.about.as_ref().and_then(|about| about(window, cx)),
        is_disabled: command.idle.as_ref().is_some_and(|is_idle| is_idle(window, cx)),
        ..Item::new(command.id.clone(), title, icon, command.words, act)
    })
}

pub fn threads(live: &Live, model: &Model, sidebar: &Sidebar, open: &str) -> Vec<Item> {
    let several = model.environments.len() > 1;
    let mut items: Vec<Item> = live
        .findable(model)
        .into_iter()
        .map(|found| {
            let subject = found.subject;
            let environment = model.environment(&found.key).map(|known| model.name(known)).unwrap_or_default();
            let is_open = found.key == open;
            let spoken = [Some(found.project.to_string()).filter(|title| !title.is_empty()), several.then(|| environment.to_string()), subject.branch.as_ref().map(|branch| format!("#{branch}")), is_open.then(|| "Current thread".into())];
            let listed = model.listed(&found.key);
            let place = Place {
                mark: listed.and_then(|thread| sidebar.mark_of(&format!("{}/{}", thread.environment(), thread.project))),
                project: found.project.clone(),
                environment,
                branch: subject.branch.clone().map(Into::into),
                is_worktree: listed.is_some_and(|thread| thread.worktree.is_some()),
                is_open,
                status: listed.and_then(|thread| sidebar.status_of(thread)),
            };
            let key = found.key.clone();
            let run = move |window: &mut gpui_kit::Window, cx: &mut App| with_shell(window, cx, |shell, window, cx| shell.open(key.clone(), window, cx));
            let time = ago(found.active_at);
            Item { thread: Some(Rc::new(subject.clone())), place: Some(Rc::new(place)), is_secondary: is_open, time: Some(time), ..Item::run(format!("thread:{}", found.key), subject.title, IconName::MessageSquare, &[], run).described(spoken.into_iter().flatten().collect::<Vec<_>>().join(" · "), true) }
        })
        .collect();
    items.sort_by_key(|item| item.is_secondary);
    items
}

fn place(live: &Live, model: &Model, project: &str) -> String {
    let label = model.environment(project).map(|known| model.name(known).to_string());
    [label, live.folder_of(project)].into_iter().flatten().collect::<Vec<_>>().join(" · ")
}

fn is_scratch(live: &Live, project: &str) -> bool {
    let scratch = live.configured(split(project).0).and_then(|configured| configured.scratch);
    scratch.is_some_and(|scratch| live.folder_of(project).is_some_and(|folder| super::paths::same_folder(&folder, &scratch)))
}

/// Every project; choosing one opens its latest thread, or a new one.
pub fn projects(live: &Live, model: &Model, sidebar: &Sidebar) -> Vec<Item> {
    let item = |project: &crate::model::Project| {
        let id = project.id.clone();
        let folder = live.folder_of(&project.id).unwrap_or_default();
        let label = model.environment(&project.id).map(|known| known.label.to_string()).unwrap_or_default();
        let item = Item::run(format!("project:{id}"), project.title.clone(), IconName::Folder, &[&path_words(&folder), &label], move |window, cx| with_shell(window, cx, |shell, window, cx| shell.open_project(&id, window, cx)));
        Item { mark: sidebar.mark_of(&project.id), ..item.described(place(live, model, &project.id), true) }
    };
    model.projects.iter().map(item).collect()
}

/// Projects as places for a new thread, the current one first.
pub fn new_thread_in(live: &Live, model: &Model, sidebar: &Sidebar, current: Option<&str>, scratch: Option<SharedString>) -> Vec<Group> {
    let mut projects: Vec<_> = model.projects.iter().filter(|project| !is_scratch(live, &project.id)).collect();
    projects.sort_by_key(|project| (Some(project.id.as_ref()) != current, project.title.to_lowercase()));
    let row = |(at, project): (usize, &crate::model::Project)| {
        let id = project.id.clone();
        let folder = live.folder_of(&project.id).unwrap_or_default();
        let is_current = Some(project.id.as_ref()) == current;
        let place = place(live, model, &project.id);
        let place = if is_current { format!("Current · {place}") } else { place };
        Item {
            mark: sidebar.mark_of(&project.id),
            command: (at < 9).then(|| format!("thread.jump.{}", at + 1).into()),
            ..Item::run(format!("new-thread-in:{id}"), project.title.clone(), IconName::Folder, &[&path_words(&folder)], move |window, cx| with_shell(window, cx, |shell, window, cx| shell.start_in(&id, window, cx))).described(place, true)
        }
    };
    let mut items: Vec<Item> = projects.into_iter().enumerate().map(row).collect();
    if let Some(environment) = scratch {
        let item = Item::run("new-thread-in:none", "No project", IconName::MessageSquareDashed, &["without project", "none"], move |window, cx| with_shell(window, cx, |shell, window, cx| shell.start_without_project(&environment, window, cx)));
        items.push(Item { command: Some("chat.newWithoutProject".into()), ..item });
    }
    vec![Group::new("new-thread-in", "Projects", items)]
}

/// The settings by name. The few without a page here open in the web app.
pub fn settings() -> Vec<Item> {
    #[derive(Deserialize)]
    struct Setting {
        id: String,
        title: String,
        to: String,
        section: String,
        words: Vec<String>,
        command: Option<String>,
        #[serde(default)]
        secondary: bool,
    }
    let settings: Vec<Setting> = serde_json::from_str(include_str!("settings.json")).expect("the bundled settings are JSON");
    let item = |setting: Setting| {
        let words: Vec<&str> = setting.words.iter().map(String::as_str).collect();
        let page = format!("{}#{}", setting.to, setting.id);
        let here = crate::settings::Page::at(setting.to.trim_start_matches("/settings/"));
        let item = Item::run(format!("setting:{page}:{}", setting.title), setting.title, IconName::Settings, &words, move |window, cx| {
            let page = page.clone();
            with_shell(window, cx, |shell, window, cx| match here {
                Some(page) => shell.show_settings(page, window, cx),
                None => shell.browse(&page, window, cx),
            })
        });
        Item { command: setting.command.map(Into::into), is_secondary: setting.secondary, ..item.described(setting.section, false) }
    };
    settings.into_iter().map(item).collect()
}

/// The window's shell, for commands that outlive the call that made them.
pub fn with_shell(window: &mut Window, cx: &mut App, act: impl FnOnce(&mut Shell, &mut Window, &mut gpui_kit::Context<Shell>)) {
    if let Some(shell) = keys::commands::shell(window, cx) {
        shell.update(cx, |shell, cx| act(shell, window, cx));
    }
}
