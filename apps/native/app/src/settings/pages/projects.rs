//! Projects: their name, checkouts and actions.
use super::{managed, providers::report};
use crate::{
    live::new_id,
    settings::{
        Settings,
        dialogs::{Ask, Kind, SHARED_PROJECT, ask, confirm, confirm_removal},
        hub::Shortcut,
        picker,
        rows::{Line, note, section},
        rpc::ChangeProject,
    },
};
use crate::{settings::look::{Sizes as _, Switch}, sidebar::icon};
use gpui_kit::{
    assets::IconName,
    component::{
        ActiveTheme as _, Disableable as _, Icon, Sizable as _,
        button::{Button, ButtonVariants as _},
        h_flex,
        input::Input,
        v_flex,
    },
    prelude::FluentBuilder as _,
    *,
};
use rs3_core::settings::{same, scope::{Checkout, Choice}, scoped::Change};
use serde_json::{Value, json};

const ICONS: [(&str, &str, IconName); 6] = [
    ("play", "Play", IconName::Play), ("test", "Test", IconName::Check), ("lint", "Lint", IconName::Search), ("configure", "Configure", IconName::Settings2), ("build", "Build", IconName::Wrench), ("debug", "Debug", IconName::Activity),
];

pub fn render(this: &mut Settings, window: &mut Window, cx: &mut Context<Settings>) -> Vec<AnyElement> {
    let mut parts = Vec::new();
    if this.now.scope.is_project() {
        parts.extend(overview(this, window, cx));
    } else {
        parts.push(chooser(this, window, cx));
    }
    parts.push(actions(this, cx));
    if this.now.scope.is_project() {
        parts.push(checkouts(this, cx));
        parts.push(danger(this, cx));
    }
    parts
}

fn chooser(this: &Settings, window: &Window, cx: &mut Context<Settings>) -> AnyElement {
    let place = |id: &str| this.now.known.iter().find(|known| known.id == id).map(|known| known.label.clone()).unwrap_or_default();
    let groups: Vec<_> = this.now.groups.iter().filter(|group| this.choice.environment.as_ref().is_none_or(|id| group.checkouts.iter().any(|checkout| checkout.environment == *id))).collect();
    let shell = crate::keys::commands::shell(window, cx);
    let marks: Vec<_> = groups.iter().map(|group| {
        let first = group.checkouts.first()?;
        shell.as_ref()?.read(cx).sidebar.read(cx).mark_of(&format!("{}/{}", first.environment, first.project))
    }).collect();
    let mut rows: Vec<AnyElement> = groups
        .iter()
        .enumerate()
        .map(|(index, group)| {
            let mut places: Vec<String> = group.checkouts.iter().map(|checkout| place(&checkout.environment)).collect();
            places.dedup();
            let several = this.now.known.len() > 1;
            let text = match group.checkouts.as_slice() {
                [only] if several => format!("{} · {}", places.join(", "), only.root),
                [only] => only.root.clone(),
                all => format!("{} · {} checkouts", places.join(", "), all.len()),
            };
            let key = group.key.clone();
            let colors = cx.theme().colors;
            h_flex()
                .id(ElementId::Name(format!("project-{}", group.key).into()))
                .role(Role::Button)
                .aria_label(format!("Manage {}, {text}", group.name))
                .focusable()
                .tab_index(0)
                .cursor_pointer()
                .w_full()
                .h(px(44.))
                .px_4()
                .gap(px(10.))
                .text_sm()
                .hover(|row| row.bg(colors.accent))
                .focus_visible(|row| row.bg(colors.accent))
                .on_click(cx.listener(move |this, _, window, cx| {
                    let next = Choice { project: Some(key.clone()), ..this.choice.clone() };
                    this.choose(next, window, cx);
                }))
                .children(marks.get(index).cloned().flatten().map(|mark| icon::render(&mark, px(18.), cx)))
                .child(h_flex().flex_1().min_w_0().gap_2().child(div().flex_none().font_weight(FontWeight::MEDIUM).child(group.name.clone())).children(group.is_archived.then(|| badge("Archived", cx))).child(div().min_w_0().truncate().text_xs().text_color(colors.muted_foreground).child(text)))
                .child(Icon::new(IconName::ChevronRight).size_4().flex_none().text_color(colors.muted_foreground))
                .into_any_element()
        })
        .collect();
    if rows.is_empty() {
        rows.push(note("Add a project to configure it here.", cx));
    }
    let add = Button::new("add-project").outline().xs().icon(IconName::FolderPlus).label("Add project").on_click(|_, window, cx| crate::keys::run("action:add-project", window, cx));
    section("Your projects", Some(add.into_any_element()), rows, cx)
}

fn badge(text: &'static str, cx: &App) -> AnyElement {
    div().px_1().rounded(px(6.)).border_1().border_color(cx.theme().colors.border).text_xs().text_color(cx.theme().colors.muted_foreground).child(text).into_any_element()
}

/// The selected checkouts with the projects their servers hold.
fn members(this: &Settings, cx: &App) -> Vec<(Checkout, Value)> {
    let live = this.hub.read(cx).live.read(cx);
    this.now.scope.checkouts.iter().filter_map(|checkout| live.project_shells(&checkout.environment).into_iter().find(|project| project["id"] == checkout.project.as_str()).map(|project| (checkout.clone(), project))).collect()
}

/// Why the selected checkouts cannot be changed.
fn refused(this: &Settings, access: &str, cx: &App) -> Option<&'static str> {
    let hub = this.hub.read(cx);
    let may = |checkout: &Checkout| hub.remote(&checkout.environment).is_some_and(|remote| remote.is_connected() && remote.may(access));
    let checkouts = &this.now.scope.checkouts;
    (!checkouts.iter().all(may)).then_some(if checkouts.len() > 1 { "Shared settings require permission to change every checkout in this group." } else { "This connection cannot change this project." })
}

fn update(this: &mut Settings, fields: Value, title: &'static str, cx: &mut Context<Settings>) {
    for checkout in this.now.scope.checkouts.clone() {
        let mut input = json!({ "type": "project.update", "commandId": new_id(), "projectId": checkout.project });
        input.as_object_mut().into_iter().zip(fields.as_object()).for_each(|(input, fields)| input.extend(fields.clone()));
        let work = this.hub.read(cx).call::<ChangeProject>(&checkout.environment, input, cx);
        report(work, title, |_| {}, cx);
    }
}

fn overview(this: &mut Settings, window: &mut Window, cx: &mut Context<Settings>) -> Vec<AnyElement> {
    let members = members(this, cx);
    let Some((_, first)) = members.first() else { return vec![note("This project is no longer available.", cx)] };
    let refused = refused(this, "orchestration:operate", cx);
    let title = first["title"].as_str().unwrap_or_default().to_owned();
    let mut rows: Vec<AnyElement> = refused.map(|why| note(why, cx)).into_iter().collect();
    let field = this.field("project-name", &title, "", false, |this, name, cx| {
        if name.is_empty() {
            this.fields.remove("project-name");
            return this.tell(crate::live::Notice::failed("Project title cannot be empty", ""), cx);
        }
        update(this, json!({ "title": name }), "Failed to rename project", cx);
    }, window, cx);
    if let crate::settings::Text::Line(state) = field {
        rows.push(Line::new("project-name", "Name", "The shared name for this project group in the sidebar and thread lists.").control(div().w(px(260.)).child(Input::new(&state).small().min_h(px(28.)).disabled(refused.is_some()).aria_label("Project name"))).into_any_element());
    }
    let icon = first["projectIcon"].clone();
    let path = first["faviconPath"].as_str().unwrap_or_default().to_owned();
    let label = icon["emoji"].as_str().or(icon["text"].as_str()).or(icon["name"].as_str()).unwrap_or(if path.is_empty() { "Automatic" } else { &path });
    let display = match icon["color"].as_str() {
        Some(color) => format!("{label} · {color}"),
        None => label.to_owned(),
    };
    rows.push(Line::new("project-icon", "Icon", display).control(Button::new("change-icon").outline().sm().label("Change icon").disabled(refused.is_some()).on_click(cx.listener(move |_, _, window, cx| edit_icon(&icon, &path, window, cx)))).into_any_element());
    let hub = this.hub.read(cx);
    if members.iter().all(|(checkout, _)| hub.remote(&checkout.environment).is_some_and(|remote| remote.can("projectOrganization"))) {
        let is_pinned = members.iter().any(|(_, project)| !project["pinnedAt"].is_null());
        let is_archived = members.iter().all(|(_, project)| !project["archivedAt"].is_null());
        rows.push(Line::new("project-pin", "Pin", "Pinned projects come first in project pickers.").control(Switch::new("pin").checked(is_pinned).disabled(refused.is_some()).accessibility_label("Pin project").on_click(cx.listener(|this, on: &bool, _, cx| update(this, json!({ "pinned": on }), if *on { "Failed to pin project" } else { "Failed to unpin project" }, cx)))).into_any_element());
        let text = if is_archived { "Hidden from project pickers. Threads and files are kept." } else { "Hides the project from project pickers. Threads and files are kept." };
        rows.push(Line::new("project-archive", "Archive", text).control(Button::new("archive").outline().sm().label(if is_archived { "Unarchive" } else { "Archive" }).disabled(refused.is_some()).on_click(cx.listener(move |this, _, _, cx| update(this, json!({ "archived": !is_archived }), if is_archived { "Failed to unarchive project" } else { "Failed to archive project" }, cx)))).into_any_element());
    }
    vec![section("", None, rows, cx)]
}

fn checkouts(this: &Settings, cx: &mut Context<Settings>) -> AnyElement {
    let refused = refused(this, "orchestration:operate", cx);
    let many = this.now.scope.checkouts.len() > 1;
    let mut rows = Vec::new();
    for (checkout, project) in members(this, cx) {
        let label = this.now.known.iter().find(|known| known.id == checkout.environment).map_or("Environment".into(), |known| known.label.clone());
        let folders: Vec<AnyElement> = project["trackedFolders"].as_array().into_iter().flatten().map(|folder| {
            let path = folder["path"].as_str().unwrap_or_default().to_owned();
            let (id, name) = (checkout.clone(), folder["name"].as_str().unwrap_or(&path).to_owned());
            let is_found = folder["discovered"] == true;
            h_flex()
                .id(ElementId::Name(format!("folder-{path}").into()))
                .role(Role::ListItem)
                .aria_label(path.clone())
                .gap_2()
                .text_xs()
                .child(div().font_weight(FontWeight::MEDIUM).child(name.clone()))
                .child(div().flex_1().min_w_0().truncate().text_color(cx.theme().colors.muted_foreground).child(path.clone()))
                // The server found it inside the project and keeps the entry itself.
                .when(!is_found, |line| line.child(Button::new("remove").ghost().xsmall().icon(IconName::X).disabled(refused.is_some()).accessibility_label(format!("Remove {name} from the project")).tooltip("Remove").on_click(cx.listener(move |this, _, _, cx| folder_change(this, &id, json!({ "untrackFolders": [path] }), cx)))))
                .into_any_element()
        }).collect();
        let (remove, add) = (checkout.clone(), checkout.clone());
        let add = Button::new("add-folder").outline().xs().icon(IconName::Plus).label("Add folder").disabled(refused.is_some()).on_click(cx.listener(move |_, _, window, cx| add_folder(add.clone(), window, cx)));
        rows.push(
            Line::new(format!("checkout-{}", checkout.key()), label, checkout.root.clone())
                .when(many, |line| line.control(Button::new("remove").outline().sm().label("Remove").disabled(refused.is_some()).accessibility_label(format!("Remove checkout {}", checkout.root)).on_click(cx.listener(move |this, _, window, cx| remove_checkouts(this, vec![remove.clone()], window, cx)))))
                .below(div().flex().flex_col().gap_1().children(folders).child(h_flex().child(add)))
                .into_any_element(),
        );
    }
    section("Checkouts", None, rows, cx)
}

fn folder_change(this: &mut Settings, checkout: &Checkout, change: Value, cx: &mut Context<Settings>) {
    let mut input = json!({ "type": "project.update", "commandId": new_id(), "projectId": checkout.project });
    input.as_object_mut().into_iter().zip(change.as_object()).for_each(|(input, change)| input.extend(change.clone()));
    let work = this.hub.read(cx).call::<ChangeProject>(&checkout.environment, input, cx);
    report(work, "Could not change the project's folders", |_| {}, cx);
}

fn add_folder(checkout: Checkout, window: &mut Window, cx: &mut Context<Settings>) {
    let view = cx.entity();
    ask("Add folder", "A folder the project works in besides its own. A Git repository there gets its own history and review.", "Add", vec![Ask::new("Path", "", Kind::Line).placeholder("/home/me/other-repository").hint("An absolute path on the project's environment.")], move |given, _, cx| {
        let path = given[0].text();
        if !(path.starts_with(['/', '~']) || path.chars().nth(1) == Some(':')) {
            return Err("Enter an absolute path.".into());
        }
        let name = path.trim_end_matches(['/', '\\']).rsplit(['/', '\\']).next().filter(|name| !name.is_empty()).unwrap_or(path);
        let input = json!({ "type": "project.update", "commandId": new_id(), "projectId": checkout.project, "trackFolders": [{ "path": path, "name": name }] });
        let work = view.read(cx).hub.read(cx).call::<ChangeProject>(&checkout.environment, input, cx);
        Ok(cx.background_spawn(async move { work.await.map(drop) }))
    }, window, cx);
}

fn danger(this: &Settings, cx: &mut Context<Settings>) -> AnyElement {
    let chosen = this.now.scope.checkouts.clone();
    let all = this.now.groups.iter().find(|group| Some(&group.key) == this.choice.project.as_ref()).map_or(chosen.len(), |group| group.checkouts.len());
    let (title, text, label) = if chosen.len() < all {
        ("Remove checkout", "Deletes the selected machine's checkout entries and their threads. Other machines and files on disk are not touched.".to_owned(), "Remove checkout")
    } else if all > 1 {
        ("Remove this project everywhere", format!("Deletes all {all} checkout entries and their threads on every machine. Files on disk are not touched."), "Remove all entries")
    } else {
        ("Remove project", "Deletes the project entry and its threads. Files on disk are not touched.".to_owned(), "Remove project")
    };
    let button = Button::new("remove-project").danger().sm().label(label).disabled(refused(this, "orchestration:operate", cx).is_some()).on_click(cx.listener(move |this, _, window, cx| remove_checkouts(this, chosen.clone(), window, cx)));
    section("Danger", None, vec![Line::new("project-remove", title, text).control(button).into_any_element()], cx)
}

fn remove_checkouts(this: &mut Settings, chosen: Vec<Checkout>, window: &mut Window, cx: &mut Context<Settings>) {
    let group = this.now.groups.iter().find(|group| Some(&group.key) == this.choice.project.as_ref());
    let (all, name) = group.map_or((0, String::new()), |group| (group.checkouts.len(), group.name.clone()));
    let live = this.hub.read(cx).live.read(cx);
    // Counted once here: what the question names is all that the server may delete.
    let counted: Vec<_> = chosen.iter().map(|checkout| live.project_threads(&checkout.environment, &checkout.project)).collect();
    let threads: usize = counted.iter().flatten().map(|(_, listed, _)| listed).sum();
    let what = if chosen.len() < all { "checkout" } else { "project" };
    let title = match threads {
        0 => format!("Remove {what} \"{name}\"?"),
        1 => format!("Remove {what} \"{name}\" and delete its 1 thread?"),
        threads => format!("Remove {what} \"{name}\" and delete its {threads} threads?"),
    };
    // The last copy tells the other nodes, so the ones here go first, with the threads counted for them.
    let ids: Vec<Option<String>> = chosen.iter().map(|checkout| live.project_shells(&checkout.environment).iter().find(|project| project["id"] == checkout.project.as_str())?["sharedId"].as_str().map(str::to_owned)).collect();
    let tells: Vec<bool> = ids.iter().enumerate().map(|(at, id)| id.is_some() && !ids[at + 1..].contains(id)).collect();
    let is_shared = tells.contains(&true);
    let mut text = vec![
        if let [only] = chosen.as_slice() { format!("Path: {}", only.root) } else { format!("This removes {} grouped project entries.", chosen.len()) },
        if threads > 0 { "Those threads and any archived threads are deleted from rs3. Provider sessions are kept." } else { "Any archived threads are deleted from rs3. Provider sessions are kept." }.into(),
        if chosen.len() < all && !is_shared { "Other entries in this grouped project are unaffected." } else { "This removes only the project entries, not the files on disk." }.into(),
        "This action cannot be undone.".into(),
    ];
    if is_shared {
        text.insert(2, SHARED_PROJECT.into());
    }
    let text = text.join("\n");
    let here = if chosen.len() == 1 { "Remove only here" } else { "Remove only these entries" };
    let view = cx.entity();
    let remove = move |everywhere: bool, window: &mut Window, cx: &mut App| {
        view.update(cx, |this, cx| {
            for ((checkout, counted), tells) in chosen.iter().zip(&counted).zip(&tells) {
                let mut input = json!({ "type": "project.delete", "commandId": new_id(), "projectId": checkout.project, "force": true });
                if let Some((threads, _, sequence)) = counted {
                    (input["expectedThreadIds"], input["snapshotSequence"]) = (json!(threads), json!(sequence));
                }
                if everywhere && *tells {
                    input["onAllNodes"] = true.into();
                }
                let work = this.hub.read(cx).call::<ChangeProject>(&checkout.environment, input, cx);
                report(work, "Failed to remove project", |_| {}, cx);
            }
            if chosen.len() == all {
                let next = Choice { project: None, checkout: None, ..this.choice.clone() };
                this.choose(next, window, cx);
            }
        });
    };
    if is_shared {
        confirm_removal(title, text, here, remove, window, cx);
    } else {
        confirm(title, text, "Remove", move |window, cx| remove(false, window, cx), window, cx);
    }
}

// Actions

fn scripts(settings: &Value) -> Vec<Value> {
    settings["defaultProjectScripts"].as_array().cloned().unwrap_or_default()
}

fn actions(this: &mut Settings, cx: &mut Context<Settings>) -> AnyElement {
    let is_project = this.now.scope.is_project();
    let title = if is_project { "Actions" } else { "Default actions" };
    let targets = &this.now.targets;
    let Some(first) = targets.first() else { return section(title, None, vec![note("Reconnect the selected environment to change its actions.", cx)], cx) };
    let held = scripts(&first.settings);
    let is_mixed = targets.iter().any(|target| !same(&target.settings["defaultProjectScripts"], &first.settings["defaultProjectScripts"]));
    let is_own = targets.iter().any(|target| target.sources.get("defaultProjectScripts") == Some(&rs3_core::settings::project::Source::Project));
    let hub = this.hub.read(cx);
    let may = targets.iter().all(|target| hub.remote(&target.environment).is_some_and(|remote| remote.may("settings:write") && remote.may("orchestration:operate")));
    let lock = targets.iter().find_map(|target| managed(this, &target.environment, "defaultProjectScripts", cx)).or_else(|| (!may).then(|| "This connection cannot change environment settings.".to_owned()));
    let locked = lock.is_some();
    let mut rows: Vec<AnyElement> = lock.map(|why| note(why, cx)).into_iter().collect();
    if is_mixed {
        rows.push(Line::new("actions-mixed", "Different actions across checkouts", "Narrow the selection above to one checkout to edit its list. Adding an action here adds it to every selected checkout.").into_any_element());
    } else {
        rows.extend(held.iter().map(|script| {
            let text = |key: &str| script[key].as_str().unwrap_or_default().to_owned();
            let (name, edited, removed) = (text("name"), script.clone(), text("id"));
            let icon = ICONS.iter().find(|(kind, ..)| script["icon"] == *kind).map_or(IconName::Play, |(.., icon)| icon.clone());
            let marks = [("runOnWorktreeCreate", "setup"), ("runOnSettle", "on settle")].into_iter().filter(|(key, _)| script[*key] == true);
            let mut line = Line::new(format!("action-{removed}"), name.clone(), text("command")).beside(component::Icon::new(icon).size_3p5().text_color(cx.theme().colors.muted_foreground));
            for (_, mark) in marks {
                line = line.beside(badge(mark, cx));
            }
            line.control(
                h_flex()
                    .gap_1()
                    .child(Button::new("edit").ghost().small().icon(IconName::Pencil).disabled(locked).tooltip("Edit").accessibility_label(format!("Edit {name}")).on_click(cx.listener(move |this, _, window, cx| edit_action(this, Some(edited.clone()), window, cx))))
                    .child(Button::new("delete").ghost().small().icon(IconName::Trash).disabled(locked).tooltip("Delete").accessibility_label(format!("Delete {name}")).on_click(cx.listener(move |_, _, window, cx| {
                        let (view, id) = (cx.entity(), removed.clone());
                        confirm(format!("Delete action \"{name}\"?"), "This action cannot be undone.", "Delete", move |_, cx| view.update(cx, |this, cx| write_actions(this, None, |held| held.retain(|script| script["id"] != id.as_str()), cx)), window, cx);
                    }))),
            )
            .into_any_element()
        }));
        if held.is_empty() {
            rows.push(note("No actions configured.", cx));
        }
    }
    let importable: Vec<Value> = this
        .now
        .scope
        .checkouts
        .first()
        .and_then(|checkout| this.files.get(&checkout.key()))
        .and_then(|file| file["scripts"].as_array())
        .into_iter()
        .flatten()
        .filter(|script| script["name"].is_string() && script["command"].is_string() && !held.iter().any(|held| held["command"] == script["command"] || held["name"].as_str().map(str::to_lowercase) == script["name"].as_str().map(str::to_lowercase)))
        .cloned()
        .collect();
    let import = (!importable.is_empty()).then(|| Button::new("import-scripts").outline().xs().label("Import scripts").disabled(locked).on_click(cx.listener(move |_, _, window, cx| {
        let entries = importable.iter().enumerate().map(|(index, script)| picker::Entry::new(&index.to_string(), script["name"].as_str().unwrap_or_default()).second(script["command"].as_str().unwrap_or_default())).collect();
        let (view, all) = (cx.entity(), importable.clone());
        picker::open("Import from rs3.json", entries, None, move |index, _, cx| {
            let Some(script) = index.parse::<usize>().ok().and_then(|index| all.get(index)).cloned() else { return };
            view.update(cx, |this, cx| save_action(this, None, script, None, cx));
        }, window, cx);
    })));
    let reset = (is_project && is_own && !locked).then(|| Button::new("reset-actions").ghost().xsmall().icon(IconName::RotateCcw).tooltip("Reset to inherited value").accessibility_label("Reset to inherited value: Actions").on_click(cx.listener(|this, _, _, cx| this.save(Change::Clear { keys: vec!["defaultProjectScripts"], fields: vec![] }, cx))));
    let add = Button::new("add-action").outline().xs().icon(IconName::Plus).label("Add action").disabled(locked).on_click(cx.listener(|this, _, window, cx| edit_action(this, None, window, cx)));
    let action = h_flex().gap_2().children(reset).children(import).child(add).into_any_element();
    let section = section(title, Some(action), rows, cx);
    if is_project { section } else { v_flex().gap_2().child(section).child(div().px_4().text_xs().text_color(cx.theme().colors.muted_foreground).child("Inherited by every project on this environment unless overridden.")).into_any_element() }
}

/// Changes the actions of every target, each from its own list.
fn write_actions(this: &mut Settings, shortcut: Option<Shortcut>, change: impl Fn(&mut Vec<Value>), cx: &mut Context<Settings>) {
    let mut lists: Vec<Vec<Value>> = this.now.targets.iter().map(|target| scripts(&target.settings)).collect();
    lists.iter_mut().for_each(change);
    let is_same = lists.windows(2).all(|pair| pair[0] == pair[1]);
    if is_same {
        if let Some(list) = lists.pop() {
            this.hub.update(cx, |hub, cx| hub.save_with_shortcut(&this.now.scope, Change::Set(json!({ "defaultProjectScripts": list })), false, shortcut, cx));
        }
        return;
    }
    let scopes: Vec<_> = this.now.targets.iter().map(|target| {
        let choice = Choice { environment: Some(target.environment.clone()), project: this.choice.project.clone(), checkout: this.now.scope.checkouts.iter().find(|checkout| checkout.environment == target.environment && Some(&checkout.project) == target.project.as_ref()).map(Checkout::key) };
        rs3_core::settings::scope::resolve(&choice, &this.now.groups, &this.now.known)
    }).collect();
    for (scope, list) in scopes.into_iter().zip(lists) {
        this.hub.update(cx, |hub, cx| hub.save_with_shortcut(&scope, Change::Set(json!({ "defaultProjectScripts": list })), false, shortcut.clone(), cx));
    }
}

fn edit_action(this: &Settings, old: Option<Value>, window: &mut Window, cx: &mut Context<Settings>) {
    let held = old.clone().unwrap_or_default();
    let text = |key: &str| held[key].as_str().unwrap_or_default().to_owned();
    let icon = ICONS.iter().position(|(kind, ..)| held["icon"] == *kind).unwrap_or(0);
    let command = format!("script.{}.run", text("id"));
    let hub = this.hub.read(cx);
    let mut keys = this.now.targets.iter().map(|target| hub.shortcut(&target.environment, &command).unwrap_or_default());
    let first = keys.next().unwrap_or_default();
    let mixed = keys.any(|key| key != first);
    let current = if mixed { String::new() } else { first };
    let locked = this.now.targets.iter().any(|target| managed(this, &target.environment, "keybindings", cx).is_some());
    let mut asks = vec![
        Ask::new("Name", text("name"), Kind::Line).placeholder("Test"),
        Ask::new("Command", text("command"), Kind::Lines).placeholder("bun test").hint("Runs in the project's checkout or worktree."),
        Ask::new("Icon", "", Kind::Choice(ICONS.iter().map(|(_, name, _)| (*name).into()).collect(), icon)),
        Ask::new("Run automatically on worktree creation", "", Kind::Switch(held["runOnWorktreeCreate"] == true)).hint("Only one action has this."),
        Ask::new("Wait for it before the agent starts", "", Kind::Switch(held["async"] == false)).hint("For an action that runs on worktree creation."),
        Ask::new("Run when a thread settles", "", Kind::Switch(held["runOnSettle"] == true)).hint("Only one action has this."),
        Ask::new("Stop when a thread settles", "", Kind::Switch(held["stopOnSettle"] == true)),
    ];
    if !locked {
        asks.push(Ask::new("Shortcut", current.clone(), Kind::Line).placeholder(if mixed { "Mixed" } else { "mod+shift+k" }).hint("Applies to this action across the environment."));
    }
    let view = cx.entity();
    ask(if old.is_some() { "Edit action" } else { "Add action" }, "", if old.is_some() { "Save" } else { "Add" }, asks, move |given, _, cx| {
        let (name, command) = (given[0].text(), given[1].text());
        if name.is_empty() {
            return Err("Name is required.".into());
        }
        if command.is_empty() {
            return Err("Command is required.".into());
        }
        let mut script = json!({ "name": name, "command": command, "icon": ICONS[given[2].choice()].0, "runOnWorktreeCreate": given[3].is_on() });
        if given[3].is_on() && given[4].is_on() {
            script["async"] = false.into();
        }
        for (index, key) in [(5, "runOnSettle"), (6, "stopOnSettle")] {
            if given[index].is_on() {
                script[key] = true.into();
            }
        }
        let id = old.as_ref().and_then(|old| old["id"].as_str().map(str::to_owned));
        let key = given.get(7).map(|key| key.text()).filter(|key| *key != current);
        if key.is_some_and(|key| !key.is_empty() && rs3_core::settings::keys::parse(key).is_none()) {
            return Err("Invalid keybinding.".into());
        }
        view.update(cx, |this, cx| save_action(this, id, script, key, cx));
        Ok(Task::ready(Ok(())))
    }, window, cx);
}

fn save_action(this: &mut Settings, id: Option<String>, mut script: Value, key: Option<&str>, cx: &mut Context<Settings>) {
    let id = id.unwrap_or_else(|| {
        let mut taken: Vec<String> = Vec::new();
        for settings in this.now.environments.iter().filter_map(|environment| environment.settings.as_ref()) {
            let projects = settings["projectSettingsOverrides"].as_object().into_iter().flat_map(|projects| projects.values());
            taken.extend(projects.chain([settings]).flat_map(scripts).filter_map(|script| script["id"].as_str().map(str::to_owned)));
        }
        let words: Vec<String> = script["name"].as_str().unwrap_or_default().to_lowercase().split(|c: char| !c.is_ascii_alphanumeric()).filter(|word| !word.is_empty()).map(str::to_owned).collect();
        let base = if words.is_empty() { "script".to_owned() } else { words.join("-").chars().take(24).collect::<String>().trim_end_matches('-').to_owned() };
        (1..).map(|count| if count == 1 { base.clone() } else { format!("{base}-{count}") }).find(|id| !taken.contains(id)).expect("some number is free")
    });
    let (runs_first, runs_last) = (script["runOnWorktreeCreate"] == true, script["runOnSettle"] == true);
    script["id"] = id.clone().into();
    if script["icon"].is_null() {
        script["icon"] = "play".into();
    }
    script["runOnWorktreeCreate"] = runs_first.into();
    let shortcut = key.map(|key| Shortcut { command: format!("script.{id}.run"), key: key.to_owned() });
    write_actions(this, shortcut, move |held| {
        let mut is_new = true;
        for other in held.iter_mut() {
            if other["id"] == id.as_str() {
                *other = script.clone();
                is_new = false;
                continue;
            }
            // Only one action has each of these roles.
            if runs_first && other["runOnWorktreeCreate"] == true {
                other["runOnWorktreeCreate"] = false.into();
            }
            if runs_last && other["runOnSettle"] == true {
                other["runOnSettle"] = false.into();
            }
        }
        if is_new {
            held.push(script.clone());
        }
    }, cx);
}

fn edit_icon(icon: &Value, path: &str, window: &mut Window, cx: &mut Context<Settings>) {
    const COLORS: [&str; 18] = ["gray", "red", "orange", "amber", "yellow", "lime", "green", "emerald", "teal", "cyan", "sky", "blue", "indigo", "violet", "purple", "fuchsia", "pink", "rose"];
    let choice = match icon["kind"].as_str() {
        Some("monogram") => 1,
        Some("emoji") => 2,
        Some("lucide") => 3,
        _ if !path.is_empty() => 4,
        _ => 0,
    };
    let text = |field: &str| icon[field].as_str().unwrap_or_default().to_owned();
    let colors = || Kind::Choice(COLORS.map(Into::into).into(), COLORS.iter().position(|color| icon["color"] == *color).unwrap_or(11));
    let asks = vec![
        Ask::new("Icon", "", Kind::Choice(["Automatic", "Monogram", "Emoji", "Lucide", "Image"].map(Into::into).into(), choice)),
        Ask::new("Monogram", text("text"), Kind::Line).placeholder("RS").only(0, 1),
        Ask::new("Color", "", colors()).only(0, 1),
        Ask::new("Emoji", text("emoji"), Kind::Line).only(0, 2),
        Ask::new("Icon name", text("name"), Kind::Line).placeholder("folder").only(0, 3),
        Ask::new("Color", "", colors()).only(0, 3),
        Ask::new("Image path", path, Kind::Line).placeholder("public/favicon.svg").only(0, 4),
    ];
    let view = cx.entity();
    ask("Project icon", "", "Save", asks, move |given, _, cx| {
        let kind = given[0].choice();
        let value = match kind {
            1 => json!({"kind":"monogram","text":given[1].text(),"color":COLORS[given[2].choice()]}),
            2 => json!({"kind":"emoji","emoji":given[3].text()}),
            3 => json!({"kind":"lucide","name":given[4].text(),"color":COLORS[given[5].choice()]}),
            _ => Value::Null,
        };
        if kind != 0 && given[[0,1,3,4,6][kind]].text().is_empty() { return Err("Choose an icon or select Automatic.".into()); }
        let fields = json!({"projectIcon": value, "faviconPath": (kind == 4).then(|| given[6].text())});
        view.update(cx, |this, cx| update(this, fields, "Failed to update project icon", cx));
        Ok(Task::ready(Ok(())))
    }, window, cx);
}
