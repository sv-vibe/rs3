//! Provider instances and their models, as one environment has them.
use crate::{
    live::Notice,
    settings::{
        Settings,
        dialogs::{Ask, Kind, ask, confirm},
        picker::Entry,
        rows::{Line, choice, fold, note, section},
        rpc::{RefreshProviders, UpdateProvider, UpdateSettings},
        table::Setting,
        time,
    },
};
use crate::settings::look::{self, Sizes as _, Switch};
use gpui_kit::{
    assets::IconName,
    component::{
        ActiveTheme as _, Disableable as _, Icon, Sizable as _,
        button::{Button, ButtonVariants as _},
        h_flex,
        v_flex,
    },
    prelude::FluentBuilder as _,
    *,
};
use rs3_core::settings::{object, project, scoped::{self, Change}};
use serde_json::{Value, json};
use std::collections::HashSet;

/// Stands for a stored secret in what a server sends. Sent back, it keeps the secret.
const STORED: &str = "••••••";
const NAME_LIMIT: usize = 64;

#[derive(Default)]
pub struct State {
    updating: HashSet<String>,
    checking: bool,
    /// Whose settings stand beside the list.
    chosen: Option<String>,
}

fn list(value: &Value) -> Vec<Value> {
    value.as_array().cloned().unwrap_or_default()
}

/// The environment whose providers a setting is about: the first of the scope that is connected.
fn environment(this: &Settings) -> Option<String> {
    this.now.targets.first().map(|target| target.environment.clone())
}

struct Instance {
    id: String,
    name: String,
    /// As the server runs it now. Null before it did.
    state: Value,
    is_enabled: bool,
}

fn instances(this: &Settings, id: &str, cx: &App) -> Vec<Instance> {
    let Some(remote) = this.hub.read(cx).remote(id) else { return vec![] };
    let settings = this.now.environments.iter().find(|environment| environment.id == id).and_then(|environment| environment.settings.clone()).unwrap_or_default();
    let saved = object(&settings["providerInstances"]);
    let running = list(remote.config("providers"));
    let mut found: Vec<Instance> = Vec::new();
    for state in running {
        let Some(id) = state["instanceId"].as_str().map(str::to_owned) else { continue };
        let name = saved.get(&id).and_then(|own| own["displayName"].as_str()).or(state["displayName"].as_str()).unwrap_or(&id).to_owned();
        found.push(Instance { is_enabled: project::provider_enabled(&settings, None, &id) && state["enabled"] != false, id, name, state });
    }
    for (id, own) in &saved {
        if !found.iter().any(|instance| instance.id == *id) {
            found.push(Instance { id: id.clone(), name: own["displayName"].as_str().or(own["driver"].as_str()).unwrap_or(id).to_owned(), state: Value::Null, is_enabled: own["enabled"] != false });
        }
    }
    found
}

// Models, for the settings that choose one

/// The models to choose from, instance by instance. The value of one is `<instance>\n<model>`.
pub fn model_entries(this: &Settings, none: Option<&'static str>, writes_text: bool, cx: &App) -> Vec<Entry> {
    let mut entries: Vec<Entry> = none.map(|none| Entry::new("", none)).into_iter().collect();
    let Some(id) = environment(this) else { return entries };
    let settings = &this.now.targets[0].settings;
    let project = this.now.targets[0].project.as_deref();
    if writes_text {
        for (key, generator) in object(&settings["textGenerators"]) {
            if generator["enabled"] == true {
                entries.push(Entry::new(&format!("generator:{key}"), generator["label"].as_str().unwrap_or(&key)).second("Text generator · Show models"));
            }
        }
    }
    let instances = instances(this, &id, cx);
    let many = instances.len() > 1;
    for instance in &instances {
        if writes_text && instance.state["supportsTextGeneration"] == false {
            continue;
        }
        let refused = if !project::provider_enabled(settings, project, &instance.id) { Some("Switched off".to_owned()) } else if instance.state["installed"] == false { Some("Not installed".into()) } else { None };
        let hidden = list(&settings["providerModelPreferences"][&instance.id]["hiddenModels"]);
        for model in ordered(&instance.state, settings, &instance.id) {
            let slug = model["slug"].as_str().unwrap_or_default();
            if hidden.iter().any(|hidden| hidden == slug) {
                continue;
            }
            let place = [Some(instance.name.as_str()).filter(|_| many), model["subProvider"].as_str()].into_iter().flatten().collect::<Vec<_>>().join(" · ");
            entries.push(Entry::new(&format!("{}\n{slug}", instance.id), model["name"].as_str().unwrap_or(slug)).second(&if place.is_empty() { slug.to_owned() } else { format!("{place} · {slug}") }).refused(refused.clone()));
        }
    }
    entries
}

/// A provider's models in the order the user gave them.
fn ordered(state: &Value, settings: &Value, instance: &str) -> Vec<Value> {
    let order = list(&settings["providerModelPreferences"][instance]["modelOrder"]);
    let favorites = list(&settings["favorites"]);
    let mut models = list(&state["models"]);
    let place = |model: &Value| {
        let is_favorite = favorites.iter().any(|favorite| favorite["provider"] == instance && favorite["model"] == model["slug"]);
        (!is_favorite, order.iter().position(|slug| *slug == model["slug"]).unwrap_or(usize::MAX))
    };
    models.sort_by_key(place);
    models
}

fn find_model(this: &Settings, instance: &str, model: &str, cx: &App) -> Option<Value> {
    let id = environment(this)?;
    let state = instances(this, &id, cx).into_iter().find(|held| held.id == instance)?.state;
    let is_named = |held: &Value| held["slug"] == model || held["aliases"].as_array().is_some_and(|names| names.iter().any(|name| name == model));
    list(&state["models"]).into_iter().find(is_named)
}

pub fn model_name(this: &Settings, instance: &str, model: &str, cx: &App) -> String {
    find_model(this, instance, model, cx).and_then(|found| found["name"].as_str().map(str::to_owned)).unwrap_or_else(|| model.to_owned())
}

/// The options of a chosen model, such as its reasoning effort.
pub fn traits(this: &Settings, selection: &Value, disabled: bool, setting: &'static Setting, cx: &mut Context<Settings>) -> Option<AnyElement> {
    let model = find_model(this, selection["instanceId"].as_str()?, selection["model"].as_str()?, cx)?;
    let menus: Vec<AnyElement> = list(&model["capabilities"]["optionDescriptors"])
        .into_iter()
        .filter(|option| option["type"] == "select")
        .map(|option| {
            let id = option["id"].as_str().unwrap_or_default().to_owned();
            let name = option["label"].as_str().unwrap_or("Option").to_owned();
            let choices = list(&option["options"]);
            let chosen = list(&selection["options"]).into_iter().find(|held| held["id"] == id.as_str()).map(|held| held["value"].clone()).unwrap_or(option["currentValue"].clone());
            let label = choices.iter().find(|choice| choice["id"] == chosen).and_then(|choice| choice["label"].as_str()).unwrap_or("Default").to_owned();
            let entries = choices.iter().map(|choice| (choice["label"].as_str().unwrap_or_default().to_owned().into(), choice["id"] == chosen, None)).collect();
            let (selection, view) = (selection.clone(), cx.entity());
            choice(format!("trait-{}-{id}", setting.id()), format!("{name} for {}", setting.title), label, entries, disabled, move |index, _, cx| {
                let mut next = selection.clone();
                let mut options: Vec<Value> = list(&next["options"]).into_iter().filter(|held| held["id"] != id.as_str()).collect();
                // The provider's own default is the absence of a choice.
                if choices[index]["id"].as_str().is_some_and(|value| !value.ends_with(":default")) {
                    options.push(json!({ "id": id, "value": choices[index]["id"] }));
                }
                next["options"] = options.into();
                view.update(cx, |this, cx| this.set(setting, next, cx));
            }, cx)
        })
        .collect();
    (!menus.is_empty()).then(|| h_flex().gap_1().children(menus).into_any_element())
}

// The page

pub fn render(this: &mut Settings, window: &mut Window, cx: &mut Context<Settings>) -> Vec<AnyElement> {
    let Some(id) = environment(this) else {
        let text = if this.now.known.is_empty() { return vec![] } else { "Reconnect the selected environment to see its providers." };
        return vec![section("Providers", None, vec![note(text, cx)], cx)];
    };
    let Some(remote) = this.hub.read(cx).remote(&id) else { return vec![] };
    let (may_change, label) = (remote.may("providers:manage"), remote.label.clone());
    let instances = instances(this, &id, cx);
    let checking = this.pages.providers.checking;
    let (check_id, add_id) = (id.clone(), id.clone());
    let checked = instances.iter().map(|instance| &instance.state["checkedAt"]).find(|at| at.is_string());
    let checked = match checked {
        _ if checking => "Checking…".into(),
        None => "Check again".into(),
        Some(at) => format!("Checked {}", time::ago(at)),
    };
    let refresh = Button::new("refresh-providers").ghost().xs().text_color(cx.theme().colors.muted_foreground).icon(IconName::RefreshCw).label(checked).disabled(checking).tooltip("Refresh provider status").accessibility_label("Refresh provider status").on_click(cx.listener(move |this, _, _, cx| check(this, &check_id, cx)));
    let colors = cx.theme().colors;
    let line = colors.border.opacity(0.6);
    let chosen = instances.iter().find(|instance| Some(&instance.id) == this.pages.providers.chosen.as_ref()).or(instances.first());
    let mut rows: Vec<AnyElement> = instances.iter().map(|instance| instance_row(&id, instance, chosen.is_some_and(|chosen| chosen.id == instance.id), may_change, cx)).collect();
    if instances.is_empty() {
        rows.push(note("No providers reported by this environment yet.", cx));
    }
    if may_change {
        let words = h_flex().w_full().gap_3().text_sm().text_color(colors.muted_foreground).child(Icon::new(IconName::Plus).size_4()).child("Add provider");
        rows.push(Button::new("add-provider").ghost().w_full().h(px(44.)).px_4().rounded(px(0.)).accessibility_label("Add provider").child(words).on_click(cx.listener(move |this, _, window, cx| add(this, add_id.clone(), window, cx))).into_any_element());
    }
    let is_narrow = crate::settings::rows::page_width(window) < 672.;
    let list = v_flex().flex_none().map(|list| if is_narrow { list.w_full().border_b_1() } else { list.w(px(272.)).border_r_1() }).border_color(line).children(rows);
    let details = chosen.map(|instance| details(this, &id, instance, may_change, cx));
    let card = look::card(cx).when(!is_narrow, |card| card.flex_row().items_stretch()).child(list).children(details.map(|details| div().flex_1().min_w_0().child(details)));
    let mut parts = vec![];
    if !may_change {
        parts.push(note(format!("This connection can see the providers of {label}, but not change them."), cx));
    }
    parts.push(crate::settings::rows::plain_section("Providers", Some(refresh.into_any_element()), card.into_any_element()));
    parts.extend(super::sources::render(this, &id, cx));
    parts
}

/// How a provider is doing, in a word or two.
fn health(instance: &Instance) -> SharedString {
    let state = &instance.state;
    match state["status"].as_str() {
        _ if !instance.is_enabled => "Switched off".into(),
        _ if state.is_null() => "Starting…".into(),
        _ if state["installed"] == false => "Not installed".into(),
        Some("ready") if state["auth"]["status"] == "unauthenticated" => "Not signed in".into(),
        Some("ready") if state["auth"]["status"] == "authenticated" => "Authenticated".into(),
        Some("ready") => "Ready".into(),
        Some("warning") => "Needs attention".into(),
        Some("error") => "Unavailable".into(),
        Some(other) => other.to_owned().into(),
        None => "Checking…".into(),
    }
}

fn mark(instance: &Instance, cx: &App) -> AnyElement {
    if instance.state["driver"] == "opencode" || instance.id == "opencode" { crate::theme::provider_icon(px(16.), cx).into_any_element() } else { Icon::new(IconName::Bot).size_4().flex_none().into_any_element() }
}

fn version(instance: &Instance, cx: &App) -> Option<Div> {
    let version = instance.state["version"].as_str()?;
    Some(div().flex_none().font_family(cx.theme().mono_font_family.clone()).text_xs().text_color(cx.theme().colors.muted_foreground).child(format!("v{version}")))
}

fn instance_row(environment: &str, instance: &Instance, is_chosen: bool, may_change: bool, cx: &mut Context<Settings>) -> AnyElement {
    let colors = cx.theme().colors;
    let health = health(instance);
    let tone = match instance.state["status"].as_str() {
        _ if !instance.is_enabled => colors.muted_foreground,
        Some("error") => colors.danger,
        Some("ready") | None => colors.muted_foreground,
        _ => colors.warning,
    };
    let (switch_id, switch_instance, chosen) = (environment.to_owned(), instance.id.clone(), instance.id.clone());
    let pick = cx.listener(move |this, _: &ClickEvent, _, cx| {
        this.pages.providers.chosen = Some(chosen.clone());
        cx.notify();
    });
    h_flex()
        .w_full()
        .border_b_1()
        .border_color(colors.border.opacity(0.6))
        .when(is_chosen, |row| row.bg(colors.foreground.opacity(0.06)))
        .child(
            div()
                .id(ElementId::Name(format!("provider-{}", instance.id).into()))
                .role(Role::Button)
                .aria_label(format!("{}, {health}", instance.name))
                .aria_selected(is_chosen)
                .focusable()
                .tab_index(0)
                .cursor_pointer()
                .flex()
                .flex_1()
                .min_w_0()
                .gap_3()
                .pl(px(18.))
                .py_4()
                .when(!is_chosen, |row| row.hover(|row| row.bg(colors.foreground.opacity(0.03))))
                .focus_visible(|row| row.bg(colors.accent))
                .on_click(pick)
                .child(div().pt(px(2.)).child(mark(instance, cx)))
                .child(
                    v_flex()
                        .flex_1()
                        .min_w_0()
                        .child(h_flex().gap_2().child(div().min_w_0().truncate().text_sm().line_height(px(20.)).font_weight(FontWeight::MEDIUM).child(instance.name.clone())).children(version(instance, cx)))
                        .child(div().truncate().text_xs().line_height(px(18.)).text_color(tone).child(health)),
                ),
        )
        .child(div().flex_none().px_4().child(Switch::new(ElementId::Name(format!("enabled-{}", instance.id).into())).checked(instance.is_enabled).disabled(!may_change).accessibility_label(format!("Enable {}", instance.name)).on_click(cx.listener(move |this, on: &bool, _, cx| {
            let on = *on;
            change(this, &switch_id, &switch_instance, move |own| own["enabled"] = on.into(), cx);
        }))))
        .into_any_element()
}

/// Installs the version the server knows of, where it can.
fn update_button(this: &Settings, environment: &str, instance: &Instance, cx: &mut Context<Settings>) -> Option<Button> {
    let advisory = &instance.state["versionAdvisory"];
    if advisory["status"] != "behind_latest" || advisory["canUpdate"] != true {
        return None;
    }
    let version = advisory["latestVersion"].as_str().unwrap_or_default();
    let is_updating = this.pages.providers.updating.contains(&instance.id);
    let (environment, id, driver) = (environment.to_owned(), instance.id.clone(), instance.state["driver"].clone());
    Some(Button::new("update-provider").outline().xs().label(if is_updating { "Updating".to_owned() } else if version.is_empty() { "Update now".into() } else { format!("Install {version}") }).disabled(is_updating).on_click(cx.listener(move |this, _, _, cx| {
        let work = this.hub.read(cx).call::<UpdateProvider>(&environment, json!({ "instanceId": id, "provider": driver }), cx);
        this.pages.providers.updating.insert(id.clone());
        report(work, "Could not update the provider", { let id = id.clone(); move |this| { this.pages.providers.updating.remove(&id); } }, cx);
    })))
}

/// Which fields of this driver's instances the administrator keeps.
fn locked_fields(this: &Settings, environment: &str, driver: &str, cx: &App) -> Vec<String> {
    let hub = this.hub.read(cx);
    let policy = hub.remote(environment).map(|remote| remote.policy().clone()).unwrap_or_default();
    list(&policy["limits"]["providers"]["lockedInstanceFields"][driver]).iter().filter_map(|field| field.as_str().map(str::to_owned)).collect()
}

fn saved(this: &Settings, environment: &str, instance: &str, cx: &App) -> Value {
    let held = this.now.environments.iter().find(|held| held.id == environment).and_then(|held| held.settings.as_ref());
    let own = held.map(|settings| settings["providerInstances"][instance].clone()).unwrap_or_default();
    if !own.is_null() {
        return own;
    }
    let driver = instances(this, environment, cx).into_iter().find(|held| held.id == instance).and_then(|held| held.state["driver"].as_str().map(str::to_owned));
    json!({ "driver": driver.unwrap_or_else(|| instance.to_owned()) })
}

fn details(this: &mut Settings, environment: &str, instance: &Instance, may_change: bool, cx: &mut Context<Settings>) -> AnyElement {
    let colors = cx.theme().colors;
    let own = saved(this, environment, &instance.id, cx);
    let driver = own["driver"].as_str().unwrap_or_default().to_owned();
    let locks = locked_fields(this, environment, &driver, cx);
    let is_locked = |field: &str| locks.iter().any(|locked| locked == field || field.starts_with(&format!("{locked}.")));
    let config = &own["config"];
    let is_stored = config["serverPassword"].as_str().is_some_and(|value| !value.is_empty()) || scoped::is_secret_reference(&config["serverPassword"]);
        let environment_id = environment.to_owned();
    // Shown as the field it stands for. The value is written in a dialog, where a lock or an error can be told.
    let row = |title: &'static str, text: &'static str, shown: &str, empty: &'static str, value: (&'static [&'static str], Kind, String), cx: &mut Context<Settings>| {
        let (path, kind, held) = value;
        let (held_at, id) = (environment_id.clone(), instance.id.clone());
        let is_secret = matches!(kind, Kind::Secret(_));
        let (label, tone) = if shown.is_empty() { (empty.to_owned(), colors.muted_foreground) } else { (shown.to_owned(), colors.foreground) };
        let field = Button::new(title).outline().small().h(px(28.)).w(px(224.)).max_w_full().px(px(9.)).bg(look::fill(cx)).border_color(colors.input).disabled(!may_change || is_locked(&path.join("."))).accessibility_label(format!("Edit {title}: {label}")).child(div().w_full().truncate().text_left().text_color(tone).child(label)).on_click(cx.listener(move |_, _, window, cx| {
            edit(title, path, is_secret.then_some(is_stored), held.clone(), held_at.clone(), id.clone(), window, cx);
        }));
        let lock = value_lock(this, environment, title, &locks, cx);
        Line::new(format!("{}-{title}", instance.id), title, text).control(field).when_some(lock, |line, why| line.below(div().text_xs().text_color(colors.muted_foreground).child(why))).into_any_element()
    };
    let held = |value: &Value| value.as_str().unwrap_or_default().to_owned();
    let is_default = instance.id == driver;
    let (name, binary, url) = (held(&own["displayName"]), held(&config["binaryPath"]), held(&config["serverUrl"]));
    let about = instance.state["message"].as_str().filter(|_| instance.is_enabled);
    let status = std::iter::once(health(instance).as_ref()).chain(about).collect::<Vec<_>>().join(" · ");
    let mut general = vec![
        Line::new(format!("{}-status", instance.id), "Status", status).into_any_element(),
        row("Display name", "", &name, "OpenCode", (&["displayName"], Kind::Line, name.clone()), cx),
    ];
    let runtime = vec![
        row("Binary path", "Path to the OpenCode binary.", &binary, "opencode", (&["config", "binaryPath"], Kind::Line, binary.clone()), cx),
        row("Server URL", "Leave blank to let rs3 spawn the server when needed.", &url, "http://127.0.0.1:4096", (&["config", "serverUrl"], Kind::Line, url.clone()), cx),
        row("Server password", "Stored separately on the host.", if is_stored { STORED } else { "" }, "Not set", (&["config", "serverPassword"], Kind::Secret(is_stored), String::new()), cx),
    ];
    let (env, id) = (environment.to_owned(), instance.id.clone());
    let access = Switch::new("usage-access").checked(own["usageAccess"] == "allowed")
        .disabled(!may_change || is_locked("usageAccess"))
        .accessibility_label(format!("Usage access for {}", instance.name))
        .on_click(cx.listener(move |this, allowed: &bool, _, cx| {
            let value = if *allowed { "allowed" } else { "denied" };
            change(this, &env, &id, |own| own["usageAccess"] = value.into(), cx);
        }));
    general.push(Line::new(format!("usage-{}", instance.id), "Usage access", "Reads its usage database, and its Go key to ask OpenCode for your Go limits.").control(access).into_any_element());
    let lock = value_lock(this, environment, "Variables", &locks, cx);
    let variables = vec![variables(environment, instance, &own, may_change, lock, cx)];
    let models = vec![models(this, environment, instance, &own, may_change, cx)];
    let mut remove = None;
    if may_change && !own["driver"].is_null() && this.now.environments.iter().any(|held| held.id == environment && held.settings.as_ref().is_some_and(|settings| !settings["providerInstances"][&instance.id].is_null())) {
        let (environment, id, name) = (environment.to_owned(), instance.id.clone(), instance.name.clone());
        let label = if is_default { "Reset to defaults…" } else { "Delete instance…" };
        remove = Some(h_flex().px_4().py_3().justify_end().child(Button::new("remove-instance").outline().sm().label(label).on_click(cx.listener(move |_, _, window, cx| {
            let title = if is_default { format!("Reset the {name} provider to its defaults?") } else { format!("Remove the {name} provider instance?") };
            let (view, environment, id) = (cx.entity(), environment.clone(), id.clone());
            confirm(title, "Its settings, variables and stored secrets on this environment are deleted. Threads that used it stay.", if is_default { "Reset" } else { "Remove" }, move |_, cx| {
                view.update(cx, |this, cx| {
                    let work = mutate(this, &environment, json!({ "operation": "remove", "instanceId": id }), cx);
                    report(work, "Could not delete provider instance", |_| {}, cx);
                });
            }, window, cx);
        }))));
    }
    let head = h_flex().px_4().pt_4().pb_3().gap(px(10.)).child(mark(instance, cx)).child(look::heading(instance.name.clone()).flex_1()).children(may_change.then(|| update_button(this, environment, instance, cx)).flatten()).children(version(instance, cx));
    let part = |title: &'static str, rows: Vec<AnyElement>| {
        v_flex().w_full().when(!title.is_empty(), |part| part.child(div().px_4().pt_7().pb_2().child(look::heading(title)))).children(rows.into_iter().enumerate().map(|(index, row)| look::divided(index, row, cx)).collect::<Vec<_>>())
    };
    v_flex().w_full().child(head).child(part("", general)).child(part("Runtime", runtime)).child(part("Environment", variables)).child(part("Models", models)).children(remove).into_any_element()
}

fn value_lock(this: &Settings, environment: &str, title: &str, locks: &[String], cx: &App) -> Option<String> {
    let field = match title {
        "Binary path" => "config.binaryPath",
        "Server URL" => "config.serverUrl",
        "Server password" => "config.serverPassword",
        "Variables" => "environment",
        _ => return None,
    };
    let is_locked = locks.iter().any(|locked| locked == field || locked == "config");
    is_locked.then(|| format!("Managed by {}.", this.hub.read(cx).remote(environment).and_then(|remote| remote.policy()["organization"].as_str().map(str::to_owned)).unwrap_or("your organization".into())))
}

/// Asks for one field. An empty text removes it; an empty secret keeps the stored one.
#[allow(clippy::too_many_arguments)]
fn edit(title: &'static str, path: &'static [&'static str], secret: Option<bool>, held: String, environment: String, instance: String, window: &mut Window, cx: &mut Context<Settings>) {
    let view = cx.entity();
    let mut asks = vec![Ask::new(title, held, secret.map_or(Kind::Line, Kind::Secret)).placeholder(match title {
        "Binary path" => "opencode",
        "Server URL" => "http://127.0.0.1:4096",
        "Server password" => "Optional",
        _ => "OpenCode",
    })];
    if secret == Some(true) {
        asks.push(Ask::new("Remove the stored password", "", Kind::Switch(false)));
    }
    ask(title, "", "Save", asks, move |given, _, cx| {
        let text = given[0].text().to_owned();
        let removes = given.get(1).is_some_and(|given| given.is_on());
        if secret.is_some() && text.is_empty() && !removes {
            return Ok(Task::ready(Ok(())));
        }
        Ok(view.update(cx, |this, cx| {
            let mut own = saved(this, &environment, &instance, cx);
            set_path(&mut own, path, (!text.is_empty()).then(|| text.into()));
            mutate(this, &environment, json!({ "operation": "upsert", "instanceId": instance, "instance": own }), cx)
        }))
    }, window, cx);
}

fn set_path(value: &mut Value, path: &[&str], next: Option<Value>) {
    let [first, rest @ ..] = path else { return };
    if !value.is_object() {
        *value = json!({});
    }
    match (rest, next) {
        ([], Some(next)) => value[*first] = next,
        ([], None) => drop(value.as_object_mut().map(|fields| fields.remove(*first))),
        (rest, next) => set_path(&mut value[*first], rest, next),
    }
}

fn mutate(this: &Settings, environment: &str, mutation: Value, cx: &App) -> Task<Result<(), String>> {
    let work = this.hub.read(cx).call::<UpdateSettings>(environment, json!({ "patch": {}, "providerInstanceMutation": mutation }), cx);
    cx.background_spawn(async move { work.await.map(drop) })
}

/// Changes one instance as it is saved now.
fn change(this: &mut Settings, environment: &str, instance: &str, change: impl FnOnce(&mut Value), cx: &mut Context<Settings>) {
    let mut own = saved(this, environment, instance, cx);
    change(&mut own);
    let work = mutate(this, environment, json!({ "operation": "upsert", "instanceId": instance, "instance": own }), cx);
    report(work, "Could not update provider instance", |_| {}, cx);
}

/// Waits for `work`, tells what went wrong, and runs `after` either way.
pub fn report<T: 'static>(work: Task<Result<T, String>>, title: &'static str, after: impl FnOnce(&mut Settings) + 'static, cx: &mut Context<Settings>) {
    cx.spawn(async move |this, cx| {
        let result = work.await;
        let _ = this.update(cx, |this, cx| {
            after(this);
            if let Err(why) = result {
                this.tell(Notice::failed(title, why), cx);
            }
            cx.notify();
        });
    })
    .detach();
    cx.notify();
}

fn check(this: &mut Settings, environment: &str, cx: &mut Context<Settings>) {
    this.pages.providers.checking = true;
    let work = this.hub.read(cx).call::<RefreshProviders>(environment, json!({}), cx);
    report(work, "Could not refresh providers", |this| this.pages.providers.checking = false, cx);
}

// Environment variables

fn variables(environment: &str, instance: &Instance, own: &Value, may_change: bool, lock: Option<String>, cx: &mut Context<Settings>) -> AnyElement {
    let may_change = may_change && lock.is_none();
    let colors = cx.theme().colors;
    let held = list(&own["environment"]);
    let view = cx.entity();
    let open = |index: Option<usize>| {
        let (view, environment, id, held) = (view.clone(), environment.to_owned(), instance.id.clone(), held.clone());
        move |_: &ClickEvent, window: &mut Window, cx: &mut App| view.update(cx, |_, cx| variable(environment.clone(), id.clone(), held.clone(), index, window, cx))
    };
    let add = may_change.then(|| Button::new("add-variable").outline().sm().icon(IconName::Plus).label("Add variable").on_click(open(None)));
    let rows: Vec<AnyElement> = held
        .iter()
        .enumerate()
        .map(|(index, variable)| {
            let name = variable["name"].as_str().unwrap_or_default().to_owned();
            let value = if variable["valueRedacted"] == true || variable["sensitive"] == true { STORED.to_owned() } else { variable["value"].as_str().unwrap_or_default().to_owned() };
            let (environment, id) = (environment.to_owned(), instance.id.clone());
            h_flex()
                .id(("variable", index))
                .role(Role::ListItem)
                .aria_label(name.clone())
                .gap_2()
                .text_xs()
                .font_family(cx.theme().mono_font_family.clone())
                .child(div().child(name.clone()))
                .child(div().flex_1().min_w_0().truncate().text_color(colors.muted_foreground).child(value))
                .when(may_change, |line| {
                    line.child(Button::new("edit").ghost().xsmall().icon(IconName::Pencil).accessibility_label(format!("Edit {name}")).tooltip("Edit").on_click(open(Some(index)))).child(Button::new("remove").ghost().xsmall().icon(IconName::X).accessibility_label(format!("Remove environment variable {name}")).tooltip("Remove").on_click(cx.listener(move |this, _, _, cx| {
                        change(this, &environment, &id, move |own| drop(own["environment"].as_array_mut().map(|held| held.remove(index))), cx);
                    })))
                })
                .into_any_element()
        })
        .collect();
    Line::new(format!("{}-variables", instance.id), "Variables", "API keys, base URLs, and other per-instance CLI settings. Sensitive values are stored separately and never returned to the app.").when_some(add, |line, add| line.control(add)).when_some(lock, |line, why| line.below(div().text_xs().text_color(colors.muted_foreground).child(why))).below(v_flex().gap_1().children(rows)).into_any_element()
}

fn variable(environment: String, instance: String, held: Vec<Value>, index: Option<usize>, window: &mut Window, cx: &mut Context<Settings>) {
    let old = index.map(|index| held[index].clone()).unwrap_or(json!({ "sensitive": true }));
    let is_stored = old["valueRedacted"] == true;
    let was_sensitive = old["sensitive"] == true;
    let name = old["name"].as_str().unwrap_or_default().to_owned();
    let value = if was_sensitive { String::new() } else { old["value"].as_str().unwrap_or_default().to_owned() };
    let asks = vec![
        Ask::new("Name", name.clone(), Kind::Line).placeholder("API_KEY"),
        Ask::new("Value", value, Kind::Secret(is_stored)),
        Ask::new("Sensitive", "", Kind::Switch(was_sensitive)).hint("Stored separately, and never returned to the app."),
    ];
    let view = cx.entity();
    ask(if index.is_some() { "Edit variable" } else { "Add variable" }, "", "Save", asks, move |given, _, cx| {
        let (next, value, sensitive) = (given[0].text(), given[1].text(), given[2].is_on());
        let is_name = next.chars().next().is_some_and(|c| c.is_ascii_alphabetic() || c == '_') && next.chars().all(|c| c.is_ascii_alphanumeric() || c == '_');
        if !is_name {
            return Err("Use letters, digits and underscores, and start with a letter or an underscore.".into());
        }
        if held.iter().enumerate().any(|(at, held)| Some(at) != index && held["name"] == next) {
            return Err(format!("{next} is already set."));
        }
        // Only the server knows a stored value, so it cannot move to another name or become plain.
        if is_stored && value.is_empty() && (next != name || !sensitive) {
            return Err("Enter a new value to rename a saved one or make it plain text.".into());
        }
        let entry = if is_stored && value.is_empty() { json!({ "name": next, "value": "", "sensitive": true, "valueRedacted": true }) } else { json!({ "name": next, "value": value, "sensitive": sensitive }) };
        Ok(view.update(cx, |this, cx| {
            let mut own = saved(this, &environment, &instance, cx);
            let mut variables = list(&own["environment"]);
            match variables.iter_mut().find(|held| held["name"] == name.as_str()).filter(|_| index.is_some()) {
                Some(held) => *held = entry,
                None => variables.push(entry),
            }
            own["environment"] = variables.into();
            mutate(this, &environment, json!({ "operation": "upsert", "instanceId": instance, "instance": own }), cx)
        }))
    }, window, cx);
}

// Models

fn models(this: &mut Settings, environment: &str, instance: &Instance, own: &Value, may_change: bool, cx: &mut Context<Settings>) -> AnyElement {
    let settings = this.now.environments.iter().find(|held| held.id == environment).and_then(|held| held.settings.clone()).unwrap_or_default();
    let may_prefer = this.hub.read(cx).remote(environment).is_some_and(|remote| remote.may("settings:write"));
    let hidden = list(&settings["providerModelPreferences"][&instance.id]["hiddenModels"]);
    let favorites = list(&settings["favorites"]);
    let models = ordered(&instance.state, &settings, &instance.id);
    let key = format!("models {}", instance.id);
    let is_open = this.open.contains(&key);
    let count = |count: usize, one: &str, many: &str| if count == 1 { format!("1 {one}") } else { format!("{count} {many}") };
    let hidden_count = models.iter().filter(|model| hidden.contains(&model["slug"])).count();
    let title = [Some(format!("Models: {}", count(models.len(), "model", "models"))), (hidden_count > 0).then(|| format!("{hidden_count} hidden"))].into_iter().flatten().collect::<Vec<_>>().join(" · ");
    let head = fold(&key, title, is_open, cx);
    if !is_open {
        return head;
    }
    let all_hidden = !models.is_empty() && models.iter().filter(|model| model["isCustom"] != true).all(|model| hidden.contains(&model["slug"]));
    let slugs: Vec<Value> = models.iter().map(|model| model["slug"].clone()).collect();
    let (provider, scope_id) = (instance.id.clone(), environment.to_owned());
    let prefer = move |this: &mut Settings, patch: Value, cx: &mut Context<Settings>| {
        let choice = rs3_core::settings::scope::Choice { environment: Some(scope_id.clone()), ..Default::default() };
        let scope = rs3_core::settings::scope::resolve(&choice, &[], &this.now.known);
        this.hub.update(cx, |hub, cx| hub.save(&scope, Change::Set(patch), false, cx));
    };
    let rows: Vec<AnyElement> = models
        .iter()
        .enumerate()
        .map(|(index, model)| {
            let slug = model["slug"].as_str().unwrap_or_default().to_owned();
            let name = model["name"].as_str().unwrap_or(&slug).to_owned();
            let (is_hidden, is_custom) = (hidden.contains(&model["slug"]), model["isCustom"] == true);
            let is_favorite = favorites.iter().any(|favorite| favorite["provider"] == instance.id.as_str() && favorite["model"] == slug.as_str());
            let step = |label: &'static str, icon: IconName, to: Option<usize>, cx: &mut Context<Settings>| {
                let (slugs, provider, prefer) = (slugs.clone(), provider.clone(), prefer.clone());
                let to = to.filter(|to| *to < slugs.len());
                Button::new(label).ghost().xsmall().icon(icon).disabled(to.is_none() || !may_prefer).accessibility_label(format!("{label}: {name}")).tooltip(label).on_click(cx.listener(move |this, _, _, cx| {
                    let mut order = slugs.clone();
                    if let Some(to) = to {
                        order.swap(index, to);
                        prefer(this, json!({ "setProviderModelOrder": { "provider": provider, "modelOrder": order } }), cx);
                    }
                }))
            };
            let (up, down) = (step("Move up", IconName::ArrowUp, index.checked_sub(1), cx), step("Move down", IconName::ArrowDown, Some(index + 1), cx));
            let star = {
                let (provider, slug, prefer) = (provider.clone(), slug.clone(), prefer.clone());
                Button::new("favorite").ghost().xsmall().icon(if is_favorite { IconName::StarOff } else { IconName::Star }).disabled(!may_prefer).toggled(is_favorite).tooltip(if is_favorite { "Remove from favorites" } else { "Add to favorites" }).accessibility_label(if is_favorite { format!("Remove {name} from favorites") } else { format!("Add {name} to favorites") }).on_click(cx.listener(move |this, _, _, cx| {
                    prefer(this, json!({ "setModelFavorites": [{ "provider": provider, "model": slug, "favorite": !is_favorite }] }), cx);
                }))
            };
            let last = if is_custom {
                let (environment, id, slug) = (environment.to_owned(), instance.id.clone(), slug.clone());
                Button::new("remove-model").ghost().xsmall().icon(IconName::X).disabled(!may_change).tooltip("Remove custom model").accessibility_label(format!("Remove {name}")).on_click(cx.listener(move |this, _, _, cx| {
                    let slug = slug.clone();
                    change(this, &environment, &id, move |own| {
                        if let Some(models) = own["config"]["customModels"].as_array_mut() {
                            models.retain(|model| *model != slug.as_str() && model["slug"] != slug.as_str());
                        }
                    }, cx);
                })).into_any_element()
            } else {
                let (provider, slug, prefer) = (provider.clone(), slug.clone(), prefer.clone());
                Switch::new("shown").small().checked(!is_hidden).disabled(!may_prefer).accessibility_label(format!("Show {name} in the model picker")).on_click(cx.listener(move |this, on: &bool, _, cx| {
                    prefer(this, json!({ "setModelsHidden": [{ "provider": provider, "model": slug, "hidden": !on }] }), cx);
                })).into_any_element()
            };
            let muted = cx.theme().colors.muted_foreground;
            h_flex()
                .id(ElementId::Name(format!("model-{slug}").into()))
                .role(Role::ListItem)
                .aria_label(name.clone())
                .px_4()
                .py_1()
                .gap_2()
                .text_sm()
                .when(is_hidden, |line| line.opacity(0.6))
                .child(star)
                .child(v_flex().flex_1().min_w_0().child(div().truncate().child(name.clone())).child(div().truncate().text_xs().text_color(muted).child(slug.clone())))
                .child(up)
                .child(down)
                .child(last)
                .into_any_element()
        })
        .collect();
    let built_in: Vec<Value> = models.iter().filter(|model| model["isCustom"] != true).map(|model| json!({ "provider": instance.id, "model": model["slug"], "hidden": !all_hidden })).collect();
    let custom = list(&own["config"]["customModels"]);
    let (environment, id) = (environment.to_owned(), instance.id.clone());
    let known: Vec<String> = slugs.iter().filter_map(|slug| slug.as_str().map(str::to_owned)).collect();
    let actions = h_flex()
        .px_4()
        .py_2()
        .gap_2()
        .child(Button::new("all-models").outline().xs().label(if all_hidden { "Enable all" } else { "Disable all" }).disabled(!may_prefer || built_in.is_empty()).on_click(cx.listener(move |this, _, _, cx| prefer(this, json!({ "setModelsHidden": built_in }), cx))))
        .child(Button::new("add-model").outline().xs().icon(IconName::Plus).label("Add custom model").disabled(!may_change).on_click(cx.listener(move |_, _, window, cx| {
            let (view, environment, id, known, custom) = (cx.entity(), environment.clone(), id.clone(), known.clone(), custom.clone());
            ask("Add custom model", "", "Add", vec![Ask::new("Model ID", "", Kind::Line).placeholder("provider/model"), Ask::new("Name", "", Kind::Line).placeholder("Optional")], move |given, _, cx| {
                let (slug, name) = (given[0].text().to_owned(), given[1].text().to_owned());
                if slug.is_empty() {
                    return Err("Enter a model slug.".into());
                }
                if custom.iter().any(|model| *model == slug.as_str() || model["slug"] == slug.as_str()) {
                    return Err("That custom model is already saved.".into());
                }
                if known.contains(&slug) {
                    return Err("That model is already built in.".into());
                }
                Ok(view.update(cx, |this, cx| {
                    let mut own = saved(this, &environment, &id, cx);
                    let mut models = list(&own["config"]["customModels"]);
                    models.push(if name.is_empty() { json!(slug) } else { json!({ "slug": slug, "name": name }) });
                    set_path(&mut own, &["config", "customModels"], Some(models.into()));
                    mutate(this, &environment, json!({ "operation": "upsert", "instanceId": id, "instance": own }), cx)
                }))
            }, window, cx);
        })));
    v_flex().child(head).child(actions).child(v_flex().id("models").max_h(px(420.)).overflow_y_scroll().pb_2().children(rows)).into_any_element()
}

/// Another instance of a driver this environment has.
fn add(this: &mut Settings, environment: String, window: &mut Window, cx: &mut Context<Settings>) {
    let mut drivers: Vec<String> = instances(this, &environment, cx).iter().filter_map(|instance| instance.state["driver"].as_str().map(str::to_owned)).collect();
    drivers.sort();
    drivers.dedup();
    let taken: HashSet<String> = instances(this, &environment, cx).into_iter().map(|instance| instance.id).chain(drivers.iter().cloned()).collect();
    if drivers.is_empty() {
        return this.tell(Notice::failed("Could not add provider instance", "This environment has not reported its providers yet."), cx);
    }
    let label = this.hub.read(cx).remote(&environment).map(|remote| remote.label.clone()).unwrap_or_default();
    let mut asks = vec![
        Ask::new("Label", "", Kind::Line).placeholder("Work").hint("How the model picker names it."),
        Ask::new("Instance ID", "", Kind::Line).placeholder("Made from the label").hint("Threads remember it. It cannot be changed later."),
    ];
    if drivers.len() > 1 {
        asks.push(Ask::new("Provider", "", Kind::Choice(drivers.iter().cloned().map(Into::into).collect(), 0)));
    }
    let view = cx.entity();
    ask("Add provider", format!("Add an account or configure a provider on {label}."), "Add", asks, move |given, _, cx| {
        let driver = &drivers[given.get(2).map_or(0, |given| given.choice())];
        let name = given[0].text();
        if name.is_empty() {
            return Err("Enter a label.".into());
        }
        let id = if given[1].text().is_empty() { instance_id(driver, name, &taken) } else { given[1].text().to_owned() };
        check_id(&id, &taken)?;
        let instance = json!({ "driver": driver, "enabled": true, "displayName": name });
        Ok(view.update(cx, |this, cx| mutate(this, &environment, json!({ "operation": "create", "instanceId": id, "instance": instance }), cx)))
    }, window, cx);
}

fn instance_id(driver: &str, name: &str, taken: &HashSet<String>) -> String {
    let words: String = name.to_lowercase().chars().map(|c| if c.is_ascii_alphanumeric() { c } else { '_' }).collect();
    let words = words.split('_').filter(|word| !word.is_empty()).collect::<Vec<_>>().join("_");
    let base: String = format!("{driver}_{words}").trim_end_matches('_').chars().take(NAME_LIMIT - 4).collect();
    (1..).map(|count| if count == 1 { base.clone() } else { format!("{base}_{count}") }).find(|id| !taken.contains(id)).unwrap_or(base)
}

fn check_id(id: &str, taken: &HashSet<String>) -> Result<(), String> {
    if id.len() > NAME_LIMIT {
        return Err("Instance ID must be 64 characters or fewer.".into());
    }
    if !id.starts_with(|c: char| c.is_ascii_alphabetic()) || !id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_') {
        return Err("Instance ID must start with a letter and use only letters, digits, '-', or '_'.".into());
    }
    if taken.contains(id) {
        return Err(format!("An instance named '{id}' already exists."));
    }
    Ok(())
}
