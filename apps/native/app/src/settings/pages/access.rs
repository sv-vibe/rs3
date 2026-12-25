//! Who may connect to an environment: pairing links and signed-in clients.
use super::connections::environment_menu;
use crate::{
    live::Notice,
    settings::{
        Settings, hub::{Remote, Watching, granted}, rows::{Line, note, problem, section}, rpc::WatchAccess, time,
    },
};
use crate::settings::look::Sizes as _;
use gpui_kit::{
    assets::IconName,
    component::{
        ActiveTheme as _, Icon, Disableable as _, WindowExt as _,
        button::{Button, ButtonVariant, ButtonVariants as _},
        checkbox::Checkbox,
        dialog::{DialogAction, DialogButtonProps, DialogClose, DialogFooter},
        h_flex,
        input::{Input, InputState},
        v_flex,
    },
    prelude::FluentBuilder as _,
    *,
};
use rs3_core::settings::contract;
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet};

#[derive(Default)]
pub struct State {
    chosen: Option<String>,
    /// The environment `watching` follows.
    watched: Option<String>,
    _watching: Option<Watching>,
    links: Vec<Value>,
    clients: Vec<Value>,
    is_loaded: bool,
    error: Option<String>,
    /// Codes of links made here. The server tells them only once.
    codes: HashMap<String, String>,
    revoking: HashSet<String>,
    making: bool,
    scopes: Vec<String>,
}

const READ_ONLY: [&str; 4] = ["orchestration:read", "filesystem:read", "diagnostics:read", "terminal:read"];

pub fn refresh(this: &mut Settings, cx: &mut Context<Settings>) {
    let state = &this.pages.access;
    let hub = this.hub.read(cx);
    let chosen = state.chosen.clone().or_else(|| hub.remotes.iter().find(|remote| remote.is_connected()).or(hub.remotes.first()).map(|remote| remote.id.clone()));
    let Some(remote) = chosen.as_ref().and_then(|id| hub.remote(id)) else { return };
    let wanted = (remote.is_connected() && remote.may("access:read")).then(|| remote.id.clone());
    if wanted == state.watched {
        this.pages.access.chosen = chosen;
        return;
    }
    let view = cx.entity().downgrade();
    let watching = wanted.as_ref().and_then(|id| {
        hub.watch::<WatchAccess>(id, json!({}), move |event, cx| drop(view.update(cx, |this, cx| {
            hear(&mut this.pages.access, event);
            cx.notify();
        })), cx)
    });
    let codes = std::mem::take(&mut this.pages.access.codes);
    this.pages.access = State { chosen, watched: wanted, _watching: watching, codes, ..State::default() };
}

fn hear(state: &mut State, event: Result<Value, String>) {
    let event = match event {
        Ok(event) => event,
        Err(why) => return state.error = Some(why),
    };
    state.error = None;
    let payload = &event["payload"];
    let list = |value: &Value| value.as_array().cloned().unwrap_or_default();
    let put = |rows: &mut Vec<Value>, key: &str| match rows.iter_mut().find(|row| row[key] == payload[key]) {
        Some(row) => *row = payload.clone(),
        None => rows.insert(0, payload.clone()),
    };
    match event["type"].as_str().unwrap_or_default() {
        "snapshot" => (state.links, state.clients, state.is_loaded) = (list(&payload["pairingLinks"]), list(&payload["clientSessions"]), true),
        "pairingLinkUpserted" => put(&mut state.links, "id"),
        "pairingLinkRemoved" => state.links.retain(|link| link["id"] != payload["id"]),
        "clientUpserted" => put(&mut state.clients, "sessionId"),
        "clientRemoved" => state.clients.retain(|client| client["sessionId"] != payload["sessionId"]),
        _ => {}
    }
}

pub fn render(this: &mut Settings, cx: &mut Context<Settings>) -> Vec<AnyElement> {
    let chosen = this.pages.access.chosen.clone();
    let hub = this.hub.read(cx);
    let Some(remote) = chosen.as_ref().and_then(|id| hub.remote(id)) else { return vec![note("Add an environment to share it.", cx)] };
    let id = remote.id.clone();
    let (is_connected, may_read, may_write) = (remote.is_connected(), remote.may("access:read"), remote.may("access:write"));
    let label = remote.label.clone();
    let address = remote.address.trim_end_matches('/').to_owned();
    let version = remote.config("environment")["serverVersion"].as_str().map_or(address.clone(), |version| format!("{version} · {address}"));
    let denial = refuses_clients(remote);
    let menu = environment_menu(this, chosen.as_deref(), |this, id, cx| {
        this.pages.access = State { chosen: Some(id), ..State::default() };
        refresh(this, cx);
        cx.notify();
    }, cx);
    let tunnel = tunnel_row(this, &id, cx);
    let mcp = format!("{address}/mcp");
    let text = format!("Give this URL to an agent running on this machine: {mcp}");
    let copy = Button::new("copy-mcp").outline().sm().label("Copy").accessibility_label("Copy MCP URL").on_click(move |_, _, cx| cx.write_to_clipboard(ClipboardItem::new_string(mcp.clone())));
    let machine = [Line::new("version", "Version", version).into_any_element(), Line::new("mcp-url", "MCP URL", text).control(copy).into_any_element()].into_iter().chain(tunnel).collect();
    let action = (this.now.known.len() > 1).then_some(menu);
    let mut parts = vec![section(label.clone(), action, machine, cx)];

    let state = &this.pages.access;
    let has_others = state.clients.iter().any(|client| client["current"] != true);
    let revoking_others = state.revoking.contains("others");
    let action = (is_connected && may_write).then(|| {
        let (create_id, others_id) = (id.clone(), id.clone());
        h_flex()
            .gap_2()
            .child(Button::new("revoke-others").outline().xs().text_color(cx.theme().colors.danger).label(if revoking_others { "Revoking…" } else { "Revoke others" }).disabled(!has_others || revoking_others).on_click(cx.listener(move |this, _, window, cx| {
                let (view, id) = (cx.entity(), others_id.clone());
                let _ = this;
                window.open_alert_dialog(cx, move |dialog, _, _| {
                    let (view, id) = (view.clone(), id.clone());
                    dialog.title("Revoke all other clients?").description("Every other client is signed out of this environment and has to pair again.").ok_text("Revoke others").ok_variant(ButtonVariant::Danger).show_cancel(true).on_ok(move |_, _, cx| {
                        view.update(cx, |this, cx| revoke(this, &id, "others", "/api/auth/clients/revoke-others", json!({}), cx));
                        true
                    })
                });
            })))
            .child(Button::new("create-link").primary().xs().icon(IconName::Plus).label("Create link").disabled(denial.is_some()).when_some(denial.clone(), |button, why| button.tooltip(why)).on_click(cx.listener(move |this, _, window, cx| create(this, create_id.clone(), window, cx))))
            .into_any_element()
    });
    let mut rows: Vec<AnyElement> = Vec::new();
    if !is_connected {
        rows.push(note(format!("Reconnect {label} to see who may use it."), cx));
    } else if !may_read {
        rows.push(note(if may_write { "This connection can create access links but cannot view authorized clients." } else { "This connection cannot view or change who may use this environment." }, cx));
    } else if let Some(error) = &state.error {
        rows.push(problem(error.clone(), cx));
    } else if !state.is_loaded {
        rows.push(note("Loading…", cx));
    }
    let now = jiff::Timestamp::now();
    let links: Vec<Value> = state.links.iter().filter(|link| time::parse(&link["expiresAt"]).is_none_or(|at| at > now)).cloned().collect();
    let clients = state.clients.clone();
    if state.is_loaded && links.is_empty() && clients.is_empty() {
        rows.push(note("No pairing links or client sessions.", cx));
    }
    let state_is_plain = rows.is_empty();
    rows.extend(links.iter().map(|link| link_row(this, &id, link, may_write, cx)));
    rows.extend(clients.iter().map(|client| client_row(this, &id, client, may_write, cx)));
    let key = "authorized-clients";
    let is_open = this.open.contains(key) || !state_is_plain;
    let muted = cx.theme().colors.muted_foreground;
    let count = links.len() + clients.len();
    let title = Button::new("clients").ghost().sm().h(px(28.)).px_1().ml(px(-4.)).aria_expanded(is_open).accessibility_label(format!("Authorized clients, {count}")).child(h_flex().gap_2().child(Icon::new(if is_open { IconName::ChevronDown } else { IconName::ChevronRight }).size(px(14.)).text_color(muted)).child(div().font_weight(FontWeight::MEDIUM).child("Authorized clients")).child(div().text_xs().font_weight(FontWeight::NORMAL).text_color(muted).child(format!("{count} {}", if count == 1 { "client" } else { "clients" })))).on_click(cx.listener(move |this, _, _, cx| this.fold(key, cx)));
    let head = h_flex().w_full().h(px(44.)).pl_4().pr_4().gap_3().justify_between().child(title).children(action);
    let rows = std::iter::once(head.into_any_element()).chain(rows.into_iter().filter(|_| is_open)).collect();
    parts.push(section("", None, rows, cx));
    parts
}

fn refuses_clients(remote: &Remote) -> Option<String> {
    let clients = remote.policy()["limits"]["clients"].as_array()?;
    (!clients.iter().any(|client| client == "remote")).then(|| format!("Managed by {}.", remote.policy()["organization"].as_str().unwrap_or("your organization")))
}

/// Lets clients open pages this machine serves only to itself.
fn tunnel_row(this: &Settings, id: &str, cx: &mut Context<Settings>) -> Option<AnyElement> {
    let environment = this.now.environments.iter().find(|environment| environment.id == id)?;
    let remote = this.hub.read(cx).remote(id)?;
    if !remote.can("previewTunnelSetting") || !environment.is_connected {
        return None;
    }
    let is_on = environment.settings.as_ref()?["enablePreviewTunnel"] == true;
    let organization = remote.policy()["organization"].as_str().unwrap_or("your organization");
    let lock = if remote.policy()["limits"]["previewTunnel"] == false || rs3_core::settings::scoped::is_locked(remote.policy(), "enablePreviewTunnel") {
        Some(format!("Managed by {organization}."))
    } else {
        (!remote.may("access:write")).then(|| format!("This connection lacks permission to change settings on {}.", remote.label))
    };
    let id = id.to_owned();
    let muted = cx.theme().colors.muted_foreground;
    let switch = component::switch::Switch::new("preview-tunnel").checked(is_on).disabled(lock.is_some()).accessibility_label("Preview tunnel").on_click(cx.listener(move |this, on: &bool, _, cx| {
        let choice = rs3_core::settings::scope::Choice { environment: Some(id.clone()), ..Default::default() };
        let scope = rs3_core::settings::scope::resolve(&choice, &[], &this.now.known);
        let change = rs3_core::settings::scoped::Change::Set(json!({ "enablePreviewTunnel": on }));
        this.hub.update(cx, |hub, cx| hub.save(&scope, change, false, cx));
    }));
    let line = Line::new("preview-tunnel-row", "Preview tunnel", "Allow port forwarding so connected devices can reach local servers on this machine.").control(switch);
    Some(line.when_some(lock, |line, why| line.below(div().text_xs().text_color(muted).child(why))).into_any_element())
}

fn scope_count(holder: &Value) -> (String, String) {
    let scopes = granted(holder);
    (format!("{} scope{}", scopes.len(), if scopes.len() == 1 { "" } else { "s" }), scopes.join("\n"))
}

fn scopes_text(id: &str, holder: &Value, cx: &App) -> AnyElement {
    let (count, all) = scope_count(holder);
    let all = SharedString::from(format!("Granted scopes\n{all}"));
    div().id(ElementId::Name(format!("scopes-{id}").into())).aria_label(all.clone()).text_xs().text_color(cx.theme().colors.muted_foreground).child(count).tooltip(move |window, cx| component::tooltip::Tooltip::new(all.clone()).build(window, cx)).into_any_element()
}

/// The address others can reach the environment at: the one this device uses.
fn pairing_url(this: &Settings, id: &str, code: &str, cx: &App) -> Option<String> {
    let live = this.hub.read(cx).live.read(cx);
    let saved = live.saved().into_iter().find(|saved| saved.id == id)?;
    let address = saved.last_route.clone().or_else(|| saved.routes.first().map(|route| route.address.clone()))?;
    Some(format!("{}/pair#token={code}", address.trim_end_matches('/')))
}

fn link_row(this: &Settings, environment: &str, link: &Value, may_write: bool, cx: &mut Context<Settings>) -> AnyElement {
    let colors = cx.theme().colors;
    let id = link["id"].as_str().unwrap_or_default().to_owned();
    let title = link["label"].as_str().unwrap_or("Pairing link").to_owned();
    let expires = time::parse(&link["expiresAt"]).map(|at| format!("Expires {}", time::relative(at))).unwrap_or_default();
    let code = this.pages.access.codes.get(&id).cloned();
    let is_revoking = this.pages.access.revoking.contains(&id);
    let url = code.as_ref().and_then(|code| pairing_url(this, environment, code, cx));
    let is_local = url.as_ref().and_then(|url| url::Url::parse(url).ok()).is_some_and(|url| matches!(url.host_str(), Some("localhost" | "127.0.0.1" | "[::1]")));
    let copy = |id: &'static str, label: &'static str, text: String| Button::new(id).outline().xs().label(label).on_click(move |_, window, cx| {
        cx.write_to_clipboard(ClipboardItem::new_string(text.clone()));
        window.push_notification(component::notification::Notification::new().message("Copied").autohide(true), cx);
    });
    let (environment, revoke_id) = (environment.to_owned(), id.clone());
    let controls = h_flex()
        .gap_2()
        .children(url.clone().filter(|url| url.len() <= 271).map(|url| Button::new("qr").outline().xs().label("QR code").accessibility_label("Show pairing QR code").on_click(move |_, window, cx| {
            let Some(grid) = rs3_core::settings::qr::pairing(&url) else { return };
            window.open_dialog(cx, move |dialog, _, _| {
                let code = canvas(|_, _, _| (), move |bounds, _, window, _| {
                    window.paint_quad(fill(bounds, rgb(0xffffff)));
                    for (y, row) in grid.iter().enumerate() {
                        for (x, black) in row.iter().enumerate() {
                            if *black {
                                let at = bounds.origin + point(px((x+4) as f32 * 4.), px((y+4) as f32 * 4.));
                                window.paint_quad(fill(Bounds::new(at, size(px(4.), px(4.))), rgb(0)));
                            }
                        }
                    }
                }).size(px(260.));
                dialog.title("Pairing QR code").w(px(320.)).child(div().id("code").role(Role::Image).aria_label("Pairing QR code").flex().justify_center().child(code))
            });
        })))
        .children(url.clone().map(|url| copy("copy-link", "Copy link", url)))
        .children(code.clone().map(|code| copy("copy-code", "Copy code", code)))
        .when(may_write, |line| line.child(Button::new("revoke").outline().xs().label(if is_revoking { "Revoking…" } else { "Revoke" }).disabled(is_revoking).accessibility_label(format!("Revoke {title}")).on_click(cx.listener(move |this, _, _, cx| revoke(this, &environment, &revoke_id, "/api/auth/pairing-links/revoke", json!({ "id": revoke_id }), cx)))));
    let hint = match (&code, is_local) {
        (None, _) => Some("Create a new link to share from this client."),
        (Some(_), true) => Some("This address only works on the machine itself. On another device, use the code with an address that reaches it."),
        _ => None,
    };
    Line::new(format!("link-{id}"), title, expires)
        .beside(div().size(px(7.)).rounded_full().bg(colors.warning))
        .control(controls)
        .below(scopes_text(&id, link, cx))
        .when_some(url, |line, url| line.below(div().id("url").px_2().py_1().rounded(px(6.)).bg(colors.muted).font_family(cx.theme().mono_font_family.clone()).text_xs().child(url)))
        .when_some(hint, |line, hint| line.below(div().text_xs().text_color(colors.muted_foreground).child(hint)))
        .into_any_element()
}

fn client_row(this: &Settings, environment: &str, client: &Value, may_write: bool, cx: &mut Context<Settings>) -> AnyElement {
    let colors = cx.theme().colors;
    let id = client["sessionId"].as_str().unwrap_or_default().to_owned();
    let about = &client["client"];
    let text = |key: &str| about[key].as_str().filter(|text| !text.is_empty()).map(str::to_owned);
    let kind = match about["deviceType"].as_str() {
        Some("desktop") => Some("Desktop".to_owned()),
        Some("mobile") => Some("Mobile".into()),
        Some("tablet") => Some("Tablet".into()),
        Some("bot") => Some("Bot".into()),
        _ => None,
    };
    let is_current = client["current"] == true;
    let is_live = is_current || client["connected"] == true;
    let system: Vec<String> = [text("os"), text("browser")].into_iter().flatten().collect();
    let title = text("label").unwrap_or_else(|| if system.is_empty() { client["subject"].as_str().unwrap_or("Client").into() } else { system.join(" · ") });
    let status = match (is_live, time::parse(&client["lastConnectedAt"])) {
        (true, _) => "Connected".to_owned(),
        (false, Some(at)) => format!("Last connected {}", time::relative(at)),
        (false, None) => "Not connected yet.".into(),
    };
    let details = [Some(status), kind, text("os"), text("browser"), text("ipAddress")].into_iter().flatten().collect::<Vec<_>>().join(" · ");
    let is_revoking = this.pages.access.revoking.contains(&id);
    let (environment, revoke_id, name) = (environment.to_owned(), id.clone(), title.clone());
    let control = (!is_current && may_write).then(|| Button::new("revoke").outline().xs().label(if is_revoking { "Revoking…" } else { "Revoke" }).disabled(is_revoking).accessibility_label(format!("Revoke {name}")).on_click(cx.listener(move |this, _, _, cx| revoke(this, &environment, &revoke_id, "/api/auth/clients/revoke", json!({ "sessionId": revoke_id }), cx))));
    Line::new(format!("client-{id}"), title, details)
        .beside(div().size(px(7.)).rounded_full().bg(if is_live { colors.success } else { colors.muted_foreground.opacity(0.3) }))
        .when(is_current, |line| line.beside(div().px_1().rounded(px(6.)).border_1().border_color(colors.border).text_xs().text_color(colors.muted_foreground).child("This device")))
        .when_some(control, |line, control| line.control(control))
        .below(scopes_text(&id, client, cx))
        .into_any_element()
}

fn revoke(this: &mut Settings, environment: &str, what: &str, path: &'static str, body: Value, cx: &mut Context<Settings>) {
    this.pages.access.revoking.insert(what.to_owned());
    let work = this.hub.read(cx).http(environment, path, Some(body), cx);
    let what = what.to_owned();
    cx.spawn(async move |this, cx| {
        let result = work.await;
        let _ = this.update(cx, |this, cx| {
            this.pages.access.revoking.remove(&what);
            if let Err(why) = result {
                this.tell(Notice::failed("Could not revoke access", why), cx);
            }
            cx.notify();
        });
    })
    .detach();
    cx.notify();
}

fn create(this: &mut Settings, id: String, window: &mut Window, cx: &mut Context<Settings>) {
    let Some(remote) = this.hub.read(cx).remote(&id) else { return };
    // A link never gives more than this device has.
    let own: Vec<String> = remote.permissions().into_iter().map(str::to_owned).collect();
    let standard = || contract().standard_scopes.iter().filter(|scope| own.contains(scope)).cloned().collect::<Vec<_>>();
    this.pages.access.scopes = standard();
    let label = cx.new(|cx| InputState::new(window, cx).placeholder("e.g. Living room iPad"));
    let (view, starts) = (cx.entity(), std::cell::Cell::new(true));
    let presets: [(&'static str, Vec<String>); 2] = [("Read only", READ_ONLY.iter().filter(|scope| own.iter().any(|own| own == *scope)).map(|scope| scope.to_string()).collect()), ("Standard", standard())];
    window.open_dialog(cx, move |dialog, window, cx| {
        if starts.replace(false) {
            label.focus_handle(cx).focus(window, cx);
        }
        let colors = cx.theme().colors;
        let (chosen, making) = (view.read(cx).pages.access.scopes.clone(), view.read(cx).pages.access.making);
        let small = |text: &'static str, color: Hsla| div().text_xs().text_color(color).child(text);
        let presets = presets.iter().map(|(name, scopes)| {
            let (view, scopes) = (view.clone(), scopes.clone());
            Button::new(*name).outline().xs().label(*name).disabled(making).on_click(move |_, window, cx| {
                view.update(cx, |this, _| this.pages.access.scopes = scopes.clone());
                window.refresh();
            })
        });
        let boxes = contract().scopes.iter().filter(|scope| own.contains(&scope.scope)).map(|scope| {
            let (view, name) = (view.clone(), scope.scope.clone());
            let is_on = chosen.contains(&scope.scope);
            h_flex()
                .items_start()
                .gap_3()
                .py_2()
                .child(Checkbox::new(ElementId::Name(scope.scope.clone().into())).checked(is_on).disabled(making).accessibility_label(scope.title.clone()).on_click(move |on: &bool, window, cx| {
                    view.update(cx, |this, _| toggle(&mut this.pages.access.scopes, &name, *on));
                    window.refresh();
                }))
                .child(v_flex().flex_1().min_w_0().child(div().text_xs().font_weight(FontWeight::MEDIUM).child(scope.title.clone())).child(div().text_xs().text_color(colors.muted_foreground).child(scope.description.clone())).when(is_on && scope.scope == "terminal:operate", |lines| lines.child(small("Terminal commands can read or change files within the server account’s permissions.", colors.warning))))
        });
        let body = v_flex()
            .gap_3()
            .child(div().text_sm().text_color(colors.muted_foreground).child("Generate a one-time link that another device can use to pair with this backend as an authorized client."))
            .child(v_flex().gap_1().child(small("Client label (optional)", colors.foreground)).child(Input::new(&label).aria_label("Client label (optional)").disabled(making)))
            .child(h_flex().gap_1().child(v_flex().flex_1().child(div().text_xs().font_weight(FontWeight::MEDIUM).child("Permissions")).child(small("Limit what the paired client can do.", colors.muted_foreground))).children(presets))
            .child(v_flex().id("scopes").max_h(px(300.)).overflow_y_scroll().px_3().rounded(px(8.)).border_1().border_color(colors.border).children(boxes))
            .when(chosen.is_empty(), |body| body.child(small("Select at least one permission.", colors.danger)))
            .when(chosen.iter().any(|scope| scope == "access:write"), |body| body.child(small("This client can create or revoke access for other devices.", colors.warning)));
        let footer = DialogFooter::new().child(DialogClose::new().child(Button::new("cancel").outline().label("Cancel"))).child(DialogAction::new().child(Button::new("create").primary().disabled(making || chosen.is_empty()).label(if making { "Creating…" } else { "Create link" })));
        let (view, id, label) = (view.clone(), id.clone(), label.clone());
        dialog.title("Create pairing link").w(px(460.)).child(body).footer(footer).button_props(DialogButtonProps::default().ok_text("Create link").show_cancel(true)).on_ok(move |_, window, cx| {
            let label = label.read(cx).value().trim().to_owned();
            view.update(cx, |this, cx| send(this, id.clone(), label, window, cx));
            false
        })
    });
}

/// Using a terminal includes watching it.
fn toggle(scopes: &mut Vec<String>, name: &str, on: bool) {
    scopes.retain(|scope| scope != name);
    if on {
        scopes.push(name.into());
        if name == "terminal:operate" && !scopes.iter().any(|scope| scope == "terminal:read") {
            scopes.push("terminal:read".into());
        }
    } else if name == "terminal:read" {
        scopes.retain(|scope| scope != "terminal:operate");
    }
}

fn send(this: &mut Settings, id: String, label: String, window: &mut Window, cx: &mut Context<Settings>) {
    let state = &mut this.pages.access;
    if state.making || state.scopes.is_empty() {
        return;
    }
    state.making = true;
    let mut input = json!({ "scopes": state.scopes });
    if !label.is_empty() {
        input["label"] = label.into();
    }
    let work = this.hub.read(cx).http(&id, "/api/auth/pairing-token", Some(input), cx);
    cx.spawn_in(window, async move |this, cx| {
        let result = work.await;
        let _ = this.update_in(cx, |this, window, cx| {
            this.pages.access.making = false;
            match result {
                Ok(made) => {
                    if let (Some(id), Some(code)) = (made["id"].as_str(), made["credential"].as_str()) {
                        this.pages.access.codes.insert(id.into(), code.into());
                    }
                    window.close_dialog(cx);
                }
                Err(why) => this.tell(Notice::failed("Could not create pairing URL", why), cx),
            }
            window.refresh();
            cx.notify();
        });
    })
    .detach();
    window.refresh();
}
