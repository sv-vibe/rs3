//! An environment's keyboard shortcuts, as its keybindings.json has them.
use super::managed;
use crate::{
    live::Notice,
    settings::{
        Settings,
        dialogs::{Ask, Kind, ask},
        picker,
        rows::{note, plain_section, problem, section},
        rpc::{RemoveKeybinding, UpsertKeybinding},
    },
};
use crate::settings::look::{self, Sizes as _};
use gpui_kit::{
    assets::IconName,
    component::{
        ActiveTheme as _, Disableable as _, Sizable as _,
        button::{Button, ButtonVariants as _},
        h_flex,
        input::{Input, InputEvent, InputState},
        menu::{DropdownMenu as _, PopupMenuItem},
        v_flex,
    },
    prelude::FluentBuilder as _,
    *,
};
use rs3_core::settings::{contract, keys::{self, Row, Source}};
use serde_json::{Value, json};

const IS_MAC: bool = false;

#[derive(Default)]
pub struct State {
    query: Option<(Entity<InputState>, Subscription)>,
    draft: Option<Draft>,
    is_saving: bool,
    /// The shown list, worked out again when the bindings change.
    rows: Vec<Row>,
    from: Vec<Value>,
}

/// A shortcut being entered.
struct Draft {
    /// The row it replaces; its command has no shortcut yet when that is not bound.
    row: Row,
    key: String,
    /// Takes every key press while it is there.
    recording: bool,
}

/// A key press as keybindings.json writes it. Nothing for a lone modifier.
fn written(press: &Keystroke) -> Option<String> {
    let key = match press.key.as_str() {
        "" | "shift" | "control" | "ctrl" | "alt" | "platform" | "cmd" | "super" | "function" | "fn" | "capslock" => return None,
        "up" | "down" | "left" | "right" => format!("arrow{}", press.key),
        "escape" => "esc".into(),
        key => key.to_lowercase(),
    };
    let held = press.modifiers;
    let (main, other, name) = (held.control, held.platform, "meta");
    let parts = [(main, "mod"), (other, name), (held.alt, "alt"), (held.shift, "shift")];
    Some(parts.iter().filter(|(held, _)| *held).map(|(_, name)| *name).chain([key.as_str()]).collect::<Vec<_>>().join("+"))
}

fn record(this: &mut Settings, row: Row, cx: &mut Context<Settings>) {
    this.pages.keybindings.draft = Some(Draft { row, key: String::new(), recording: true });
    cx.notify();
}

// An assigned shortcut must be recorded before the dispatcher runs its command.
pub fn capture(press: &Keystroke, window: &Window, cx: &mut App) -> bool {
    let Some(shell) = crate::keys::commands::shell(window, cx) else { return false };
    let Some(settings) = shell.read(cx).settings() else { return false };
    let Some(draft) = settings.read(cx).pages.keybindings.draft.as_ref().filter(|draft| draft.recording) else { return false };
    let mut next = None;
    if press.key != "escape" || press.modifiers != Modifiers::default() {
        let Some(key) = written(press).filter(|key| keys::parse(key).is_some()) else { return true };
        next = Some(Draft { row: draft.row.clone(), key, recording: false });
    }
    settings.clone().update(cx, |this, cx| {
        this.pages.keybindings.draft = next;
        cx.notify();
    });
    true
}

/// Why nothing here can change.
fn lock(this: &Settings, id: &str, cx: &App) -> Option<String> {
    let remote = this.hub.read(cx).remote(id)?;
    managed(this, id, "keybindings", cx).or_else(|| (!remote.may("settings:write")).then(|| "This connection can view keybindings but cannot change them.".into()))
}

pub fn render(this: &mut Settings, window: &mut Window, cx: &mut Context<Settings>) -> Vec<AnyElement> {
    let Some(id) = this.single() else { return vec![] };
    let Some(remote) = this.hub.read(cx).remote(&id).filter(|remote| remote.is_connected() && remote.config.is_some()) else { return vec![note("Connect an environment to change keybindings.", cx)] };
    let bindings = remote.config("keybindings").as_array().cloned().unwrap_or_default();
    let issues: Vec<String> = remote.config("issues").as_array().into_iter().flatten().filter_map(|issue| issue["message"].as_str().map(str::to_owned)).collect();
    let file = remote.config("keybindingsConfigPath").as_str().unwrap_or_default().to_owned();
    if this.pages.keybindings.query.is_none() {
        let state = cx.new(|cx| InputState::new(window, cx).placeholder("Search keybindings"));
        let typing = cx.subscribe(&state, |_, _, event, cx| if matches!(event, InputEvent::Change) {
            cx.notify();
        });
        this.pages.keybindings.query = Some((state, typing));
    }
    let state = &mut this.pages.keybindings;
    if state.from != bindings || state.rows.is_empty() {
        state.rows = keys::rows(&bindings, IS_MAC);
        state.from = bindings;
    }
    let Some((input, _)) = &state.query else { return vec![] };
    let input = input.clone();
    let query = input.read(cx).value().to_string();
    let shown: Vec<Row> = state.rows.iter().filter(|row| keys::matches(row, &query, IS_MAC)).cloned().collect();
    let lock = lock(this, &id, cx);
    let is_locked = lock.is_some();
    let add_id = id.clone();
    let add = Button::new("add-keybinding").outline().sm().icon(IconName::Plus).label("Add keybinding").disabled(is_locked).on_click(cx.listener(move |_, _, window, cx| add(add_id.clone(), window, cx)));
    let colors = cx.theme().colors;
    let copied = file.clone();
    let copy = Button::new("keybindings-file").outline().sm().w(px(28.)).p_0().bg(look::fill(cx)).border_color(colors.input).icon(IconName::FileBraces).tooltip(format!("Shortcuts for this app and the web app in this environment, kept in {file}. Click to copy the path.")).accessibility_label("Copy the path of the keybindings file").on_click(move |_, _, cx| cx.write_to_clipboard(ClipboardItem::new_string(copied.clone())));
    let mut parts = vec![
        plain_section("Keybindings", None, look::card(cx).p_4().flex_row().items_center().gap_2().child(div().flex_1().child(Input::new(&input).small().min_h(px(32.)).text_sm().prefix(look::magnifier(cx)).cleanable(true).aria_label("Search keybindings"))).child(add).child(copy).into_any_element()),
    ];
    parts.extend(lock.map(|why| note(why, cx)));
    parts.extend(issues.into_iter().map(|issue| problem(issue, cx)));
    if shown.is_empty() {
        parts.push(note("No keybindings match your search.", cx));
    }
    // A command being given its first further shortcut stands above the list it is not in yet.
    if let Some(row) = this.pages.keybindings.draft.as_ref().map(|draft| draft.row.clone()).filter(|row| !shown.contains(row)) {
        parts.push(section("New keybinding", None, vec![binding_row(this, &id, row, is_locked, cx)], cx));
    }
    for (title, indexes) in keys::groups(&shown) {
        let rows = indexes.into_iter().map(|index| binding_row(this, &id, shown[index].clone(), is_locked, cx)).collect();
        parts.push(section(title, None, rows, cx));
    }
    parts
}

fn caps(key: &str, cx: &App) -> AnyElement {
    let colors = cx.theme().colors;
    h_flex()
        .gap_1()
        .children(keys::caps(key, IS_MAC).into_iter().map(|cap| div().min_w(px(20.)).h(px(20.)).px_1().rounded(px(4.)).bg(colors.foreground.opacity(0.08)).text_color(colors.muted_foreground).font_weight(FontWeight::MEDIUM).text_xs().line_height(px(20.)).text_center().child(cap)))
        .into_any_element()
}

fn binding_row(this: &Settings, environment: &str, row: Row, is_locked: bool, cx: &mut Context<Settings>) -> AnyElement {
    let colors = cx.theme().colors;
    let name = keys::label(&row.command);
    let draft = this.pages.keybindings.draft.as_ref().filter(|draft| draft.row == row);
    let is_saving = this.pages.keybindings.is_saving;
    let id = format!("binding {} {} {}", row.command, row.key, row.when);
    let has_key = !row.is_unassigned && !row.key.is_empty();
    let small = |text: String, color: Hsla| div().text_xs().text_color(color).child(text);
    let conflicts = |names: &[String]| (!names.is_empty()).then(|| format!("Conflicts with {}{}. The most recent matching binding wins when both conditions can apply.", names.iter().take(3).cloned().collect::<Vec<_>>().join(", "), if names.len() > 3 { ", and more" } else { "" }));
    let right = match draft {
        Some(Draft { recording: true, .. }) => h_flex()
            .gap_2()
            .child(div().id("recording").role(Role::Status).aria_label("Press shortcut").px_2().py_1().rounded(px(6.)).border_1().border_color(colors.ring).text_xs().child("Press shortcut"))
            .child(small("Esc cancels".into(), colors.muted_foreground)),
        Some(draft) => {
            let (key, saved, again, environment) = (draft.key.clone(), row.clone(), row.clone(), environment.to_owned());
            h_flex()
                .gap_2()
                .child(caps(&draft.key, cx))
                .child(Button::new("again").ghost().sm().label("Again").on_click(cx.listener(move |this, _, _, cx| record(this, again.clone(), cx))))
                .child(Button::new("cancel").ghost().sm().label("Cancel").on_click(cx.listener(|this, _, _, cx| {
                    this.pages.keybindings.draft = None;
                    cx.notify();
                })))
                .child(Button::new("save").primary().sm().label(if is_saving { "Saving" } else { "Save" }).disabled(is_saving).on_click(cx.listener(move |this, _, _, cx| {
                    let when = if saved.is_unassigned { saved.default_when.clone() } else { saved.when.clone() };
                    save(this, &environment, &saved, &key, &when, cx);
                })))
        }
        None => {
            let (edit, menu_row, menu_env) = (row.clone(), row.clone(), environment.to_owned());
            let label = if has_key { format!("Edit shortcut for {name}: {}", keys::caps(&row.key, IS_MAC).join(" ")) } else { format!("Edit shortcut for {name}: Unassigned") };
            let view = cx.entity();
            let shows_reset = row.default_key.as_ref().is_some_and(|key| *key != row.key || row.default_when != row.when);
            let (shows_unassign, shows_remove) = (row.source == Source::Default && has_key, row.source != Source::Default && row.is_bound && !row.is_unassigned);
            h_flex()
                .gap_1()
                .child(Button::new("shortcut").ghost().small().disabled(is_locked || is_saving).accessibility_label(label).child(if has_key { caps(&row.key, cx) } else { small("Unassigned".into(), colors.muted_foreground).into_any_element() }).on_click(cx.listener(move |this, _, _, cx| record(this, edit.clone(), cx))))
                .child(Button::new("actions").ghost().small().icon(IconName::Ellipsis).disabled(is_locked || is_saving || !(shows_reset || shows_unassign || shows_remove)).accessibility_label(format!("Actions for {name}")).dropdown_menu_with_anchor(Anchor::TopRight, move |menu, _, _| {
                    let act = |label: &'static str, run: fn(&mut Settings, &str, &Row, &mut Context<Settings>)| {
                        let (view, row, environment) = (view.clone(), menu_row.clone(), menu_env.clone());
                        PopupMenuItem::new(label).on_click(move |_, _, cx| view.update(cx, |this, cx| run(this, &environment, &row, cx)))
                    };
                    menu.when(shows_reset, |menu| menu.item(act("Reset to default", |this, environment, row, cx| save(this, environment, row, &row.default_key.clone().unwrap_or_default(), &row.default_when, cx))))
                        .when(shows_unassign, |menu| menu.item(act("Unassign", |this, environment, row, cx| save(this, environment, row, &row.key, "false", cx))))
                        .when(shows_remove, |menu| menu.item(act("Remove", |this, environment, row, cx| {
                            let work = this.hub.read(cx).call::<RemoveKeybinding>(environment, target(row), cx);
                            finish(this, work, "Unable to remove keybinding", cx);
                        })))
                }))
        }
    };
    let warning = match draft {
        Some(draft) if !draft.recording => conflicts(&keys::conflicts(&this.pages.keybindings.rows, Some(&row), &draft.key, if row.is_unassigned { &row.default_when } else { &row.when }, IS_MAC)),
        Some(_) => None,
        None if has_key => conflicts(&row.conflicts),
        None => None,
    };
    let badge = match row.source {
        Source::Default => None,
        Source::Custom => Some("Custom"),
        Source::Project => Some("Project"),
    };
    let label = name.clone();
    let condition = if row.when == "false" || !row.is_bound { None } else { Some(if row.when.is_empty() { "Always".to_owned() } else { row.when.clone() }) };
    v_flex()
        .id(ElementId::Name(id.into()))
        .role(Role::Group)
        .aria_label(name.clone())
        .px_4()
        .py(px(14.))
        .gap_1()
        .child(
            h_flex()
                .gap_3()
                .child(
                    v_flex()
                        .flex_1()
                        .min_w_0()
                        .child(h_flex().gap_2().child(div().min_w_0().truncate().text_sm().line_height(px(20.)).font_weight(FontWeight::MEDIUM).child(name)).children(badge.map(|badge| div().px_1().rounded(px(6.)).border_1().border_color(colors.border).text_xs().text_color(colors.muted_foreground).child(badge))))
                        .children(condition.map(|when| {
                            let (edited, held_at) = (row.clone(), environment.to_owned());
                            let words = div().min_w_0().truncate().font_family(cx.theme().mono_font_family.clone()).text_size(px(11.)).text_color(if when == "Always" { colors.muted_foreground } else { colors.foreground }).child(when.clone());
                            let clause = Button::new("when").ghost().xsmall().h(px(24.)).px(px(6.)).min_w_0().tooltip("Edit when clause").disabled(is_locked || is_saving || !has_key || draft.is_some()).accessibility_label(format!("Edit when clause for {label}: {when}")).child(h_flex().min_w_0().gap_1().child(words).child(look::chevron(cx).size(px(12.)))).on_click(cx.listener(move |_, _, window, cx| edit_when(held_at.clone(), edited.clone(), window, cx)));
                            h_flex().h(px(24.)).gap_1().min_w_0().text_xs().text_color(colors.muted_foreground).child("When").child(clause)
                        })),
                )
                .child(right.flex_none()),
        )
        .children(warning.map(|warning| small(warning, colors.warning)))
        .into_any_element()
}

/// What a row is in the file.
fn target(row: &Row) -> Value {
    let mut target = json!({ "command": row.command, "key": row.key });
    if !row.when.is_empty() {
        target["when"] = row.when.clone().into();
    }
    target
}

fn upsert(row: &Row, key: &str, when: &str) -> Value {
    let mut input = json!({ "command": row.command, "key": key });
    if !when.trim().is_empty() {
        input["when"] = when.trim().into();
    }
    if row.is_bound {
        input["replace"] = target(row);
    }
    input
}

fn save(this: &mut Settings, environment: &str, row: &Row, key: &str, when: &str, cx: &mut Context<Settings>) {
    let work = this.hub.read(cx).call::<UpsertKeybinding>(environment, upsert(row, key, when), cx);
    finish(this, work, "Unable to save keybinding", cx);
}

fn finish(this: &mut Settings, work: Task<Result<Value, String>>, title: &'static str, cx: &mut Context<Settings>) {
    this.pages.keybindings.is_saving = true;
    cx.spawn(async move |this, cx| {
        let result = work.await;
        let _ = this.update(cx, |this, cx| {
            this.pages.keybindings.is_saving = false;
            match result {
                Ok(_) => this.pages.keybindings.draft = None,
                Err(why) => this.tell(Notice::failed(title, why), cx),
            }
            cx.notify();
        });
    })
    .detach();
    cx.notify();
}

/// Checks a condition as the web app's editor does.
fn check_when(text: &str) -> Result<(), String> {
    let node = keys::parse_when(text)?;
    match keys::unknown_names(&node).as_slice() {
        [] => Ok(()),
        [one] => Err(format!("Unknown condition: {one}")),
        all => Err(format!("Unknown conditions: {}", all.join(", "))),
    }
}

fn edit_when(environment: String, row: Row, window: &mut Window, cx: &mut Context<Settings>) {
    let hint = format!("Leave empty for always. Join conditions with &&, || and !. Conditions: {}.", contract().keybinding_when.join(", "));
    let view = cx.entity();
    ask(format!("When clause for {}", keys::label(&row.command)), "", "Save", vec![Ask::new("When expression", row.when.clone(), Kind::Line).placeholder("Always").hint(hint)], move |given, _, cx| {
        check_when(given[0].text())?;
        let work = view.read(cx).hub.read(cx).call::<UpsertKeybinding>(&environment, upsert(&row, &row.key, given[0].text()), cx);
        Ok(cx.background_spawn(async move { work.await.map(drop) }))
    }, window, cx);
}

/// Picks a command, then takes its keys.
fn add(_: String, window: &mut Window, cx: &mut Context<Settings>) {
    let entries = contract().keybinding_commands.iter().map(|(command, name)| picker::Entry::new(command, name).second(command)).collect();
    let view = cx.entity();
    picker::open("New keybinding", entries, None, move |command, _, cx| {
        view.update(cx, |this, cx| {
            let row = Row { command, key: String::new(), when: String::new(), source: Source::Custom, is_unassigned: true, default_key: None, default_when: String::new(), is_bound: false, conflicts: vec![] };
            this.scroll.set_offset(point(px(0.), px(0.)));
            record(this, row, cx);
        });
    }, window, cx);
}
