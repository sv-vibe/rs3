//! MCP servers: the environment's own, a project's own, and rs3's sign-ins to them.
use super::{managed, patch, providers::report, some};
use crate::{
    live::Notice,
    settings::{
        Settings,
        dialogs::{Ask, Kind, ask, confirm},
        rows::{Line, note, problem, section},
        rpc::{ListTools, McpServers, McpSignIn, McpSignInComplete, McpSignOut},
    },
};
use crate::settings::look::{Sizes as _, Switch};
use gpui_kit::{
    assets::IconName,
    component::{
        ActiveTheme as _, Disableable as _, Sizable as _,
        button::{Button, ButtonVariants as _},
        h_flex,
        v_flex,
    },
    prelude::FluentBuilder as _,
    *,
};
use rs3_core::settings::{object, scoped::Change};
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet};

/// The gateway's servers and what agents have, by environment or by project within it.
type Place = (String, Option<String>);

#[derive(Default)]
pub struct State {
    /// The servers each place was last asked about, so a change asks again.
    asked: HashMap<Place, Value>,
    gateway: HashMap<Place, Result<Value, String>>,
    skills: HashMap<Place, Vec<Value>>,
    signing_out: HashSet<String>,
}

fn places(this: &Settings) -> Vec<Place> {
    let Some(id) = this.single() else { return vec![] };
    let mut places = vec![(id.clone(), None)];
    if this.now.scope.is_project() {
        places.extend(this.now.scope.checkouts.iter().filter(|checkout| checkout.environment == id).map(|checkout| (id.clone(), Some(checkout.project.clone()))));
    }
    places
}

/// The saved servers of an environment, or those a project adds.
fn configs(this: &Settings, (id, project): &Place) -> Value {
    let settings = this.now.environments.iter().find(|environment| environment.id == *id && environment.is_connected).and_then(|environment| environment.settings.as_ref());
    let Some(settings) = settings else { return Value::Null };
    match project {
        None => settings["mcpServers"].clone(),
        Some(project) => object(&settings["projectSettingsOverrides"][project]["mcpServers"]).into_iter().filter(|(_, server)| server["transport"].is_object()).collect::<serde_json::Map<_, _>>().into(),
    }
}

pub fn refresh(this: &mut Settings, cx: &mut Context<Settings>) {
    for place in places(this) {
        let held = configs(this, &place);
        if held.is_null() || this.pages.tools.asked.get(&place) == Some(&held) {
            continue;
        }
        this.pages.tools.asked.insert(place.clone(), held);
        check(this, place, cx);
    }
}

fn check(this: &Settings, place: Place, cx: &mut Context<Settings>) {
    let input = place.1.as_ref().map_or(json!({}), |project| json!({ "projectId": project }));
    let hub = this.hub.read(cx);
    let may = hub.remote(&place.0).is_some_and(|remote| remote.may("providers:manage"));
    let gateway = hub.call::<McpServers>(&place.0, input.clone(), cx);
    let tools = may.then(|| hub.call::<ListTools>(&place.0, input, cx));
    cx.spawn(async move |this, cx| {
        let gateway = gateway.await;
        let found = this.update(cx, |this, cx| {
            this.pages.tools.gateway.insert(place.clone(), gateway);
            cx.notify();
        });
        if let (Ok(()), Some(tools)) = (found, tools) {
            let skills = tools.await.ok().and_then(|tools| tools["skills"].as_array().cloned()).unwrap_or_default();
            let _ = this.update(cx, |this, cx| {
                this.pages.tools.skills.insert(place, skills);
                cx.notify();
            });
        }
    })
    .detach();
}

pub fn render(this: &mut Settings, cx: &mut Context<Settings>) -> Vec<AnyElement> {
    let Some(id) = this.single() else { return vec![] };
    let Some(remote) = this.hub.read(cx).remote(&id) else { return vec![] };
    if !remote.is_connected() {
        return vec![section("MCP servers", None, vec![note(format!("Reconnect {} to change its tools.", remote.label), cx)], cx)];
    }
    let (may_manage, may_write) = (remote.may("providers:manage"), remote.may("settings:write"));
    let is_project = this.now.scope.is_project();
    let refusal = if !may_manage || !may_write {
        Some("This connection lacks permission to change settings on the selected environment.")
    } else {
        is_project.then_some("These servers apply to the whole environment. Select All projects to change them.")
    };
    let mut parts = Vec::new();
    if may_manage {
        parts.extend(failures(this, &id, remote.config("providers"), remote.config("settings"), may_write, cx));
    }
    for place in places(this).into_iter().rev() {
        let (title, why, can_change) = match place.1 {
            Some(_) => ("This project's servers", None, may_manage && may_write),
            None => ("MCP servers", refusal, refusal.is_none()),
        };
        let held = configs(this, &place);
        if place.1.is_some() && held.as_object().is_none_or(|held| held.is_empty()) {
            continue;
        }
        parts.push(servers(this, place, title, held, why, can_change, cx));
    }
    parts.extend(skills(this, &id, cx));
    parts
}

fn servers(this: &Settings, place: Place, title: &'static str, held: Value, why: Option<&'static str>, can_change: bool, cx: &mut Context<Settings>) -> AnyElement {
    let mut rows: Vec<AnyElement> = why.map(|why| note(why, cx)).into_iter().collect();
    if place.1.is_some() {
        rows.push(note("Only agents working in this project get these.", cx));
    }
    let found = this.pages.tools.gateway.get(&place);
    let statuses: Vec<Value> = found.and_then(|found| found.as_ref().ok()).and_then(|found| found["servers"].as_array().cloned()).unwrap_or_default();
    if let Some(Ok(found)) = found
        && found["enabled"] == false
        && statuses.iter().any(|server| server["signIn"] != "no-sign-in" && server["signIn"] != "unreachable")
    {
        rows.push(note("The MCP gateway is off. Turn it on in Maintenance to use sign-ins here.", cx));
    }
    if let Some(Err(error)) = found {
        let place = place.clone();
        rows.push(problem(format!("Couldn't check your MCP servers. {error}"), cx));
        rows.push(h_flex().px_4().py_2().child(Button::new("again").outline().sm().label("Try again").on_click(cx.listener(move |this, _, _, cx| check(this, place.clone(), cx)))).into_any_element());
    }
    let held = object(&held);
    let locked = managed(this, &place.0, "mcpServers", cx);
    rows.extend(locked.clone().map(|why| note(why, cx)));
    if held.is_empty() {
        rows.push(Line::new("no-servers", "No MCP servers", if can_change && locked.is_none() { "Add one here." } else { "None is configured on this environment." }).into_any_element());
    }
    for (name, config) in &held {
        let status = statuses.iter().find(|server| server["name"] == name.as_str());
        rows.push(server_row(this, &place, name, config, status, found.is_none(), can_change, cx));
    }
    let taken: Vec<String> = held.keys().cloned().collect();
    let action = place.1.is_none().then(|| {
        let id = place.0.clone();
        Button::new("add-server").outline().xs().icon(IconName::Plus).label("Add server").disabled(!can_change || locked.is_some()).when_some(locked, |button, why| button.tooltip(why)).on_click(cx.listener(move |_, _, window, cx| edit(id.clone(), None, taken.clone(), window, cx))).into_any_element()
    });
    section(title, action, rows, cx)
}

#[allow(clippy::too_many_arguments)]
fn server_row(this: &Settings, place: &Place, name: &str, config: &Value, status: Option<&Value>, is_checking: bool, can_change: bool, cx: &mut Context<Settings>) -> AnyElement {
    let colors = cx.theme().colors;
    let transport = &config["transport"];
    let is_http = transport["type"] == "http";
    let words: Vec<&str> = [transport["command"].as_str()].into_iter().flatten().chain(transport["args"].as_array().into_iter().flatten().filter_map(Value::as_str)).collect();
    let address = if is_http { transport["url"].as_str().unwrap_or_default().to_owned() } else { words.join(" ") };
    let is_on = config["enabled"] != false;
    let sign_in = status.and_then(|status| status["signIn"].as_str()).unwrap_or_default();
    let (state, color) = match (is_on, sign_in) {
        (false, _) => ("Turned off", colors.muted_foreground),
        (_, "signed-in") => ("Signed in", colors.success),
        (_, "signed-out") => ("Needs sign-in", colors.warning),
        (_, "unreachable") => (if status.is_some_and(|status| status["unreachableReason"] == "untrusted-certificate") { "Certificate not trusted" } else { "Couldn't reach it" }, colors.danger),
        _ if is_checking => ("Checking…", colors.muted_foreground),
        _ => ("", colors.success),
    };
    let lock = managed(this, &place.0, &format!("mcpServers.{name}"), cx);
    let can_edit = can_change && lock.is_none();
    let key = format!("server {name} {}", place.1.clone().unwrap_or_default());
    let is_open = this.open.contains(&key);
    let may_sign = this.hub.read(cx).remote(&place.0).is_some_and(|remote| remote.may("providers:manage"));
    let input = match &place.1 {
        Some(project) => json!({ "server": name, "projectId": project }),
        None => json!({ "server": name }),
    };
    let sign = match sign_in {
        "signed-in" if may_sign => {
            let busy = this.pages.tools.signing_out.contains(name);
            let (place, name) = (place.clone(), name.to_owned());
            Some(Button::new("sign-out").outline().sm().label(if busy { "Signing out…" } else { "Sign out" }).disabled(busy).accessibility_label(format!("Sign out of {name}")).on_click(cx.listener(move |this, _, _, cx| sign_out(this, place.clone(), name.clone(), input.clone(), cx))))
        }
        "signed-out" if may_sign && is_on => {
            let (place, name) = (place.clone(), name.to_owned());
            Some(Button::new("sign-in").primary().sm().label("Sign in").accessibility_label(format!("Sign in to {name}")).on_click(cx.listener(move |this, _, window, cx| start_sign_in(this, place.clone(), name.clone(), input.clone(), window, cx))))
        }
        "unreachable" => {
            let place = place.clone();
            Some(Button::new("check").outline().sm().label("Check again").accessibility_label(format!("Check {name} again")).on_click(cx.listener(move |this, _, _, cx| check(this, place.clone(), cx))))
        }
        _ => None,
    };
    let is_own = place.1.is_none();
    let (turn_id, turn_name) = (place.0.clone(), name.to_owned());
    let turn = is_own.then(|| Switch::new("enabled").checked(is_on).disabled(!can_edit).accessibility_label(format!("{name} on")).on_click(cx.listener(move |this, on: &bool, _, cx| {
        let on = *on;
        let work = write(this, &turn_id, &turn_name, move |config| config["enabled"] = on.into(), cx);
        report(work, "Could not change the server", |_| {}, cx);
    })));
    let fold = key.clone();
    let controls = h_flex()
        .gap_2()
        .children(sign)
        .children(turn)
        .child(Button::new("details").ghost().small().icon(if is_open { IconName::ChevronDown } else { IconName::ChevronRight }).aria_expanded(is_open).accessibility_label(format!("Details of {name}")).on_click(cx.listener(move |this, _, _, cx| this.fold(&fold, cx))));
    Line::new(format!("mcp-{key}"), name.to_owned(), address)
        .when(!state.is_empty(), |line| line.beside(div().size(px(7.)).rounded_full().bg(color)).beside(div().text_xs().text_color(colors.muted_foreground).child(state)))
        .control(controls)
        .when_some(lock, |line, why| line.below(div().text_xs().text_color(colors.muted_foreground).child(why)))
        .when(is_open, |line| line.below(details(this, place, name, config, can_edit, cx)))
        .into_any_element()
}

fn details(this: &Settings, place: &Place, name: &str, config: &Value, can_edit: bool, cx: &mut Context<Settings>) -> AnyElement {
    let colors = cx.theme().colors;
    let transport = &config["transport"];
    let is_http = transport["type"] == "http";
    let is_own = place.1.is_none();
    let field = if is_http { "headers" } else { "env" };
    let variables: Vec<Value> = transport[field].as_array().cloned().unwrap_or_default();
    let what = if is_http { "Headers" } else { "Environment variables" };
    let can_vary = can_edit && is_own;
    let id = place.0.clone();
    let rows: Vec<AnyElement> = variables.iter().enumerate().map(|(index, held)| {
        let label = held["name"].as_str().unwrap_or_default().to_owned();
        let value = if held["sensitive"] == true || held["valueRedacted"] == true { "••••••".to_owned() } else { held["value"].as_str().unwrap_or_default().to_owned() };
        let (edit_id, edit_name, held, all) = (id.clone(), name.to_owned(), held.clone(), variables.clone());
        let (drop_id, drop_name) = (id.clone(), name.to_owned());
        h_flex()
            .id(("variable", index))
            .role(Role::ListItem)
            .aria_label(label.clone())
            .gap_2()
            .text_xs()
            .font_family(cx.theme().mono_font_family.clone())
            .child(label.clone())
            .child(div().flex_1().min_w_0().truncate().text_color(colors.muted_foreground).child(value))
            .when(can_vary, |line| {
                line.child(Button::new("edit").ghost().xsmall().icon(IconName::Pencil).tooltip("Edit").accessibility_label(format!("Edit {label}")).on_click(cx.listener(move |_, _, window, cx| variable(edit_id.clone(), edit_name.clone(), field, Some(held.clone()), all.clone(), window, cx))))
                    .child(Button::new("remove").ghost().xsmall().icon(IconName::X).tooltip("Remove").accessibility_label(format!("Remove {label}")).on_click(cx.listener(move |this, _, _, cx| {
                        let work = write(this, &drop_id, &drop_name, move |config| drop(config["transport"][field].as_array_mut().map(|held| held.remove(index))), cx);
                        report(work, "Could not change the server", |_| {}, cx);
                    })))
            })
            .into_any_element()
    }).collect();
    let settings = this.now.environments.iter().find(|environment| environment.id == place.0).and_then(|environment| environment.settings.as_ref());
    let eager = settings.filter(|settings| is_own && !is_http && settings["mcpGatewayEnabled"] == true).map(|settings| {
        let is_eager = settings["eagerMcpServers"].as_array().is_some_and(|names| names.iter().any(|held| held == name));
        let locked = managed(this, &place.0, "eagerMcpServers", cx).is_some();
        let (id, name) = (place.0.clone(), name.to_owned());
        h_flex().gap_2().text_xs().text_color(colors.muted_foreground).child(Switch::new("eager").small().checked(is_eager).disabled(!can_edit || locked).accessibility_label("Start with every session").on_click(cx.listener(move |this, on: &bool, _, cx| {
            let work = patch(this, &id, json!({ "setMcpServerEager": { "name": name, "eager": on } }), cx);
            report(work, "Could not change the server", |_| {}, cx);
        }))).child("Start with every session")
    });
    let taken: Vec<String> = settings.map(|settings| object(&settings["mcpServers"]).keys().filter(|held| *held != name).cloned().collect()).unwrap_or_default();
    let (add_id, add_name, all) = (id.clone(), name.to_owned(), variables.clone());
    let (edit_id, edit_name, edited) = (id.clone(), name.to_owned(), config.clone());
    let (remove, remove_name, signed) = (place.clone(), name.to_owned(), config["transport"]["type"] == "http");
    v_flex()
        .gap_2()
        .children(eager)
        .child(div().text_xs().font_weight(FontWeight::MEDIUM).child(what))
        .children(rows)
        .when(variables.is_empty(), |list| list.child(div().text_xs().text_color(colors.muted_foreground).child("None")))
        .child(
            h_flex()
                .gap_2()
                .when(is_own, |line| {
                    line.child(Button::new("add-variable").outline().xs().icon(IconName::Plus).label(if is_http { "Add header" } else { "Add variable" }).disabled(!can_edit).on_click(cx.listener(move |_, _, window, cx| variable(add_id.clone(), add_name.clone(), field, None, all.clone(), window, cx))))
                        .child(Button::new("edit-server").outline().xs().icon(IconName::Pencil).label("Edit").disabled(!can_edit).accessibility_label(format!("Edit {name}")).on_click(cx.listener(move |_, _, window, cx| edit(edit_id.clone(), Some((edit_name.clone(), edited.clone())), taken.clone(), window, cx))))
                })
                .child(Button::new("remove-server").outline().xs().icon(IconName::Trash).label("Remove").disabled(!can_edit).accessibility_label(format!("Remove {name} from rs3")).on_click(cx.listener(move |_, _, window, cx| remove_server(remove.clone(), remove_name.clone(), signed, window, cx)))),
        )
        .into_any_element()
}

/// Changes one saved server from what is saved now.
fn write(this: &Settings, id: &str, name: &str, change: impl FnOnce(&mut Value), cx: &App) -> Task<Result<(), String>> {
    let mut config = configs(this, &(id.to_owned(), None))[name].clone();
    if config.is_null() {
        return Task::ready(Err("This MCP server no longer exists.".into()));
    }
    change(&mut config);
    patch(this, id, json!({ "mcpServers": { name: config } }), cx)
}

fn variable(id: String, server: String, field: &'static str, old: Option<Value>, all: Vec<Value>, window: &mut Window, cx: &mut Context<Settings>) {
    let held = old.clone().unwrap_or(json!({ "sensitive": true }));
    let is_stored = held["valueRedacted"] == true;
    let name = held["name"].as_str().unwrap_or_default().to_owned();
    let value = if held["sensitive"] == true { String::new() } else { held["value"].as_str().unwrap_or_default().to_owned() };
    let is_header = field == "headers";
    let asks = vec![
        Ask::new("Name", name.clone(), Kind::Line).placeholder(if is_header { "Authorization" } else { "API_KEY" }),
        Ask::new("Value", value, Kind::Secret(is_stored)).hint("Write ${NAME} to read a value from the environment's variables when a session starts."),
        Ask::new("Sensitive", "", Kind::Switch(held["sensitive"] == true)).hint("Stored separately, and never returned to the app."),
    ];
    let view = cx.entity();
    ask(match (old.is_some(), is_header) { (true, _) => "Edit value", (_, true) => "Add header", _ => "Add variable" }, "", "Save", asks, move |given, _, cx| {
        let (next, value, sensitive) = (given[0].text().to_owned(), given[1].text(), given[2].is_on());
        if next.is_empty() || next.contains(|c: char| c.is_whitespace() || c == '=' || c == ':') {
            return Err("Give it a name without spaces.".into());
        }
        let is_same = |held: &Value| held["name"].as_str().is_some_and(|held| if is_header { held.eq_ignore_ascii_case(&next) } else { held == next });
        if all.iter().any(|held| held["name"] != name.as_str() && is_same(held)) {
            return Err("This name is already used.".into());
        }
        let entry = if value.is_empty() && is_stored {
            if !sensitive {
                return Err("Enter a new value to make a saved one plain text.".into());
            }
            let mut kept = json!({ "name": next, "value": "", "sensitive": true, "valueRedacted": true });
            if next != name {
                kept["storedAs"] = json!({ "server": server, "variable": name });
            }
            kept
        } else if value.is_empty() && sensitive {
            return Err("Enter a value, or remove it.".into());
        } else {
            json!({ "name": next, "value": value, "sensitive": sensitive })
        };
        let (is_new, name) = (old.is_none(), name.clone());
        Ok(write(view.read(cx), &id, &server, move |config| {
            if !config["transport"][field].is_array() {
                config["transport"][field] = json!([]);
            }
            let Some(list) = config["transport"][field].as_array_mut() else { return };
            match list.iter_mut().find(|held| !is_new && held["name"] == name.as_str()) {
                Some(held) => *held = entry,
                None => list.push(entry),
            }
        }, cx))
    }, window, cx);
}

fn is_name(name: &str) -> bool {
    name.starts_with(|c: char| c.is_ascii_lowercase()) && name.len() <= 48 && name.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-' || c == '_')
}

fn is_web_address(text: &str) -> bool {
    // A reference such as ${HOST} is filled in on the server.
    text.starts_with("${") || url::Url::parse(&text.replace("${", "x").replace('}', "x")).is_ok_and(|url| matches!(url.scheme(), "http" | "https") && url.has_host())
}

fn edit(id: String, old: Option<(String, Value)>, taken: Vec<String>, window: &mut Window, cx: &mut Context<Settings>) {
    let (old_name, config) = old.clone().unwrap_or_default();
    let transport = config["transport"].clone();
    let text = |value: &Value| value.as_str().unwrap_or_default().to_owned();
    let args: Vec<String> = transport["args"].as_array().into_iter().flatten().map(text).collect();
    let oauth = transport["oauth"].clone();
    let has_secret = oauth["clientSecret"]["valueRedacted"] == true;
    let asks = vec![
        Ask::new("Name", old_name.clone(), Kind::Line).placeholder("issue-tracker"),
        Ask::new("How rs3 reaches it", "", Kind::Choice(vec!["Command".into(), "URL".into()], usize::from(transport["type"] == "http"))),
        Ask::new("Command", text(&transport["command"]), Kind::Line).placeholder("npx").only(1, 0),
        Ask::new("Arguments, one per line", args.join("\n"), Kind::Lines).only(1, 0),
        Ask::new("URL", text(&transport["url"]), Kind::Line).placeholder("https://mcp.example.com/mcp").only(1, 1),
        Ask::new("Client registration", "", Kind::Choice(vec!["Automatic".into(), "Manual".into()], usize::from(oauth.is_object()))).hint("Manual uses a client you registered with the server, for servers that don't let clients register themselves.").only(1, 1),
        Ask::new("Client ID", text(&oauth["clientId"]), Kind::Line).only(5, 1),
        Ask::new("Client secret", "", Kind::Secret(has_secret)).placeholder("Only if the client has one").only(5, 1),
        Ask::new("Issuer, if not the server's own", text(&oauth["issuer"]), Kind::Line).only(5, 1),
        Ask::new("Token endpoint, if not on the issuer's address", text(&oauth["tokenEndpoint"]), Kind::Line).only(5, 1),
    ];
    let view = cx.entity();
    let (title, ok) = if old.is_some() { (format!("Edit {old_name}"), "Save") } else { ("Add an MCP server".to_owned(), "Add server") };
    ask(title, "Every agent in this environment gets it.", ok, asks, move |given, _, cx| {
        let name = given[0].text().to_owned();
        if !is_name(&name) || matches!(name.as_str(), "rs3-code" | "rs3-code-direct") {
            return Err("Use lowercase letters, digits, - and _, starting with a letter.".into());
        }
        if taken.contains(&name) {
            return Err("rs3 already has a server with this name.".into());
        }
        let kept = |field: &str| if transport[field].is_array() { transport[field].clone() } else { json!([]) };
        let next = if given[1].choice() == 0 {
            if given[2].text().is_empty() {
                return Err("Enter the command that starts the server.".into());
            }
            let lines: Vec<&str> = given[3].text().lines().filter(|line| !line.is_empty()).collect();
            // Unchanged text keeps arguments that a line cannot hold.
            let args = if given[3].text() == args.join("\n").trim() { json!(args) } else { json!(lines) };
            json!({ "type": "stdio", "command": given[2].text(), "args": args, "env": kept("env") })
        } else {
            if given[4].text().is_empty() {
                return Err("Enter the server's URL.".into());
            }
            if !is_web_address(given[4].text()) {
                return Err("Enter an http:// or https:// URL.".into());
            }
            let mut next = json!({ "type": "http", "url": given[4].text(), "headers": kept("headers") });
            if given[5].choice() == 1 {
                if given[6].text().is_empty() {
                    return Err("Enter the client ID you registered.".into());
                }
                let mut client = json!({ "clientId": given[6].text() });
                if !given[7].text().is_empty() {
                    client["clientSecret"] = json!({ "value": given[7].text(), "sensitive": true });
                } else if has_secret {
                    client["clientSecret"] = json!({ "value": "", "sensitive": true, "valueRedacted": true });
                    if name != old_name {
                        client["clientSecret"]["storedAs"] = json!({ "server": old_name });
                    }
                }
                for (index, key) in [(8, "issuer"), (9, "tokenEndpoint")] {
                    if !given[index].text().is_empty() {
                        if !is_web_address(given[index].text()) {
                            return Err("Enter an http:// or https:// URL.".into());
                        }
                        client[key] = given[index].text().into();
                    }
                }
                next["oauth"] = client;
            }
            next
        };
        let mut next = json!({ "enabled": config["enabled"] != false, "transport": next });
        let is_renamed = old.is_some() && name != old_name;
        if is_renamed {
            // Tells the server where the stored values were, so that the save moves them.
            for field in ["env", "headers"] {
                for held in next["transport"][field].as_array_mut().into_iter().flatten().filter(|held| held["valueRedacted"] == true) {
                    held["storedAs"] = json!({ "server": old_name, "variable": held["name"] });
                }
            }
        }
        let mut servers = json!({ name.as_str(): next });
        if is_renamed {
            servers[&old_name] = Value::Null;
        }
        Ok(patch(view.read(cx), &id, json!({ "mcpServers": servers }), cx))
    }, window, cx);
}

fn remove_server(place: Place, name: String, may_be_signed_in: bool, window: &mut Window, cx: &mut Context<Settings>) {
    let view = cx.entity();
    let text = if place.1.is_some() { "Agents working in this project stop getting it." } else { "Agents in this environment stop getting it. Its stored values and sign-in are deleted." };
    confirm(format!("Remove {name}?"), text, "Remove", move |_, cx| {
        view.update(cx, |this, cx| {
            let gone = match &place.1 {
                Some(project) => json!({ "removeProjectMcpServer": { "projectId": project, "name": name } }),
                None => json!({ "mcpServers": { name.as_str(): null } }),
            };
            let input = place.1.as_ref().map_or(json!({ "server": name }), |project| json!({ "server": name, "projectId": project }));
            let signed_in = may_be_signed_in && this.pages.tools.gateway.get(&place).and_then(|found| found.as_ref().ok()).and_then(|found| found["servers"].as_array()).is_some_and(|servers| servers.iter().any(|server| server["name"] == name.as_str() && server["signIn"] == "signed-in"));
            // The sign-in goes first: once the server is gone, nothing names it any more.
            let out = signed_in.then(|| this.hub.read(cx).call::<McpSignOut>(&place.0, input, cx));
            let id = place.0.clone();
            let work = cx.spawn(async move |this, cx| {
                if let Some(out) = out {
                    out.await?;
                }
                match this.update(cx, |this: &mut Settings, cx| patch(this, &id, gone, cx)) {
                    Ok(work) => work.await,
                    Err(_) => Ok(()),
                }
            });
            report(work, "Couldn't remove the server", |_| {}, cx);
        });
    }, window, cx);
}

fn sign_out(this: &mut Settings, place: Place, name: String, input: Value, cx: &mut Context<Settings>) {
    this.pages.tools.signing_out.insert(name.clone());
    let work = this.hub.read(cx).call::<McpSignOut>(&place.0, input, cx);
    cx.spawn(async move |this, cx| {
        let result = work.await;
        let _ = this.update(cx, |this, cx| {
            this.pages.tools.signing_out.remove(&name);
            match result {
                Ok(_) => check(this, place, cx),
                Err(why) => this.tell(Notice::failed(format!("Couldn't sign out of {name}"), why), cx),
            }
            cx.notify();
        });
    })
    .detach();
    cx.notify();
}

/// Opens the server's page, then takes the address the browser ended on: that page is usually one
/// on the environment's own machine, which this device may not reach.
fn start_sign_in(this: &Settings, place: Place, name: String, input: Value, window: &mut Window, cx: &mut Context<Settings>) {
    let work = this.hub.read(cx).call::<McpSignIn>(&place.0, input.clone(), cx);
    cx.spawn_in(window, async move |this, cx| {
        let result = work.await;
        let _ = this.update_in(cx, |this, window, cx| {
            let address = match result.map(|started| started["authorizationUrl"].as_str().map(str::to_owned)) {
                Ok(Some(address)) if is_web_address(&address) => address,
                Ok(_) => return this.tell(Notice::failed(format!("Couldn't sign in to {name}"), "The server gave no sign-in page."), cx),
                Err(why) => return this.tell(Notice::failed(format!("Couldn't sign in to {name}"), why), cx),
            };
            crate::links::open(&address, cx);
            let view = cx.entity();
            let asks = vec![Ask::new("Address", "", Kind::Line).placeholder("http://localhost:…").hint("After you approve, the browser may show a page that does not load. Copy its whole address here.")];
            ask(format!("Sign in to {name}"), "Approve in the browser. If this environment is on another machine, paste the address the browser ends on.", "Finish", asks, move |given, _, cx| {
                let place = place.clone();
                if given[0].text().is_empty() {
                    // It may have finished by itself, when the browser runs on that machine.
                    view.update(cx, |this, cx| check(this, place, cx));
                    return Ok(Task::ready(Ok(())));
                }
                let mut input = input.clone();
                input["callbackUrl"] = given[0].text().into();
                let work = view.read(cx).hub.read(cx).call::<McpSignInComplete>(&place.0, input, cx);
                let view = view.clone();
                Ok(cx.spawn(async move |cx| {
                    work.await?;
                    cx.update(|cx| view.update(cx, |this, cx| check(this, place, cx)));
                    Ok(())
                }))
            }, window, cx);
        });
    })
    .detach();
}

// Skills

/// Skills agents found on the machine, and whether rs3 offers them here.
fn skills(this: &Settings, id: &str, cx: &mut Context<Settings>) -> Option<AnyElement> {
    let place = places(this).pop()?;
    let skills = this.pages.tools.skills.get(&place)?.clone();
    if skills.is_empty() {
        return None;
    }
    let is_project = place.1.is_some();
    let locked = managed(this, id, "disabledSkills", cx).is_some() || !this.hub.read(cx).remote(id).is_some_and(|remote| remote.may("settings:write"));
    let settings = this.now.targets.first().map(|target| target.settings["disabledSkills"].clone()).unwrap_or_default();
    let off: Vec<String> = settings.as_array().into_iter().flatten().filter_map(|name| name.as_str().map(str::to_owned)).collect();
    let saved = this.now.environments.iter().find(|environment| environment.id == id).and_then(|environment| environment.settings.as_ref());
    let own = place.1.as_ref().zip(saved).map(|(project, saved)| object(&saved["projectSettingsOverrides"][project]["disabledSkills"])).unwrap_or_default();
    let rows = skills.iter().map(|skill| {
        let name = skill["name"].as_str().unwrap_or_default().to_owned();
        let about = some(&skill["description"]).as_str().unwrap_or_default().to_owned();
        let is_on = !off.iter().any(|held| held.eq_ignore_ascii_case(&name));
        let (label, others, own) = (name.clone(), off.clone(), own.clone());
        Line::new(format!("skill-{name}"), name.clone(), about).control(Switch::new("skill").checked(is_on).disabled(locked).accessibility_label(label).on_click(cx.listener(move |this, on: &bool, _, cx| {
            let change = if is_project {
                let mut own = own.clone();
                own.insert(name.clone(), (!on).into());
                json!({ "disabledSkills": own })
            } else {
                let mut next: Vec<String> = others.iter().filter(|held| !held.eq_ignore_ascii_case(&name)).cloned().collect();
                if !on {
                    next.push(name.clone());
                }
                json!({ "disabledSkills": next })
            };
            this.save(Change::Set(change), cx);
        }))).into_any_element()
    }).collect();
    Some(section("Skills", None, rows, cx))
}

fn failures(this: &Settings, id: &str, providers: &Value, settings: &Value, may_write: bool, cx: &Context<Settings>) -> Vec<AnyElement> {
    let disabled = settings["disabledAgentMcpServers"].as_array().cloned().unwrap_or_default();
    let locked = !may_write || managed(this, id, "disabledAgentMcpServers", cx).is_some();
    let mut rows = vec![];
    for provider in providers.as_array().into_iter().flatten().filter(|p| p["enabled"] == true) {
        let label = provider["displayName"].as_str().or(provider["driver"].as_str()).unwrap_or("Agent");
        for failure in provider["mcpStartupFailures"].as_array().into_iter().flatten() {
            let Some(name) = failure["name"].as_str() else { continue };
            let project = failure["projectId"].as_str();
            let checkout = this.now.scope.checkouts.iter().find(|c| c.environment == id && Some(c.project.as_str()) == project);
            if this.now.scope.is_project() && project.is_some() && checkout.is_none() { continue; }
            let agent = failure["definedBy"] == "agent";
            if agent && disabled.iter().any(|entry| entry == name) { continue; }
            let thread = failure["signIn"]["threadId"].as_str();
            let reason = if thread.is_some() { format!("{label} needs a sign-in") } else { format!("Failed to start in {label}") };
            let title = project.map_or_else(|| name.to_owned(), |id| format!("{name} · {}", checkout.map_or(id, |c| c.root.as_str())));
            let mut buttons = h_flex().gap_2();
            if let Some(thread) = thread {
                let key = SharedString::from(format!("{id}/{thread}"));
                buttons = buttons.child(Button::new("thread").outline().xs().label("Open thread").on_click(cx.listener(move |_, _, _, cx| cx.emit(crate::settings::Event::OpenThread(key.clone())))));
            }
            if agent && failure["canDisable"] == true {
                let (env, server) = (id.to_owned(), name.to_owned());
                buttons = buttons.child(Button::new("disable").outline().xs().label("Disable").disabled(locked).accessibility_label(format!("Disable {name}")).on_click(cx.listener(move |this, _, _, cx| agent_server(this, &env, &server, false, cx))));
            } else if !agent {
                let place = (id.to_owned(), project.map(str::to_owned));
                let server = name.to_owned();
                let config = configs(this, &place);
                let path = project.map_or_else(|| format!("mcpServers.{name}"), |p| format!("projectSettingsOverrides.{p}.mcpServers.{name}"));
                if config[name]["transport"].is_object() {
                    let http = config[name]["transport"]["type"] == "http";
                    buttons = buttons.child(Button::new("remove").outline().xs().label("Remove").disabled(!may_write || managed(this, id, &path, cx).is_some()).accessibility_label(format!("Remove {name}")).on_click(cx.listener(move |_, _, window, cx| remove_server(place.clone(), server.clone(), http, window, cx))));
                }
            }
            rows.push(Line::new(format!("failure-{}-{name}-{project:?}", provider["instanceId"]), title, reason).control(buttons).into_any_element());
        }
    }
    let mut sections = Vec::new();
    if !rows.is_empty() { sections.push(section("Needs attention", None, rows, cx)); }
    let off = disabled.iter().filter_map(Value::as_str).map(|name| {
        let (env, server) = (id.to_owned(), name.to_owned());
        Line::new(format!("disabled-{name}"), name.to_owned(), "Turned off").control(Button::new("enable").outline().xs().label("Enable").disabled(locked).accessibility_label(format!("Enable {name}")).on_click(cx.listener(move |this, _, _, cx| agent_server(this, &env, &server, true, cx)))).into_any_element()
    }).collect::<Vec<_>>();
    if !off.is_empty() { sections.push(section("Disabled servers", None, off, cx)); }
    sections
}

fn agent_server(this: &Settings, env: &str, name: &str, enabled: bool, cx: &mut Context<Settings>) {
    let Some(remote) = this.hub.read(cx).remote(env) else { return };
    let mut disabled = remote.config("settings")["disabledAgentMcpServers"].as_array().cloned().unwrap_or_default();
    disabled.retain(|entry| entry != name);
    if !enabled { disabled.push(name.into()); }
    report(patch(this, env, json!({"disabledAgentMcpServers":disabled}), cx), "Could not update MCP servers", |_| {}, cx);
}
