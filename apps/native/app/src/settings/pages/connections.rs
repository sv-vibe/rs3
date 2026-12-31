//! The environments this device knows, their routes, and what it may do there.
use crate::{
    model::Link,
    settings::{Event, Settings, hub::Remote, rows::{Line, choice, note, section}},
};
use crate::settings::look::{Sizes as _, Switch};
use gpui_kit::{
    assets::IconName,
    component::{
        ActiveTheme as _, Disableable as _, Sizable as _, WindowExt as _,
        button::{Button, ButtonVariant, ButtonVariants as _},
        dialog::{DialogAction, DialogButtonProps, DialogClose, DialogFooter},
        h_flex,
        input::{Input, InputState},
        menu::{DropdownMenu as _, PopupMenuItem},
        v_flex,
    },
    prelude::FluentBuilder as _,
    *,
};
use rs3_core::{net::Route, settings::{contract, scope::{Known, names}, scoped::Change}, store::SavedEnvironment};
use serde_json::json;

#[derive(Default)]
pub struct State {
    adding_route: bool,
    route_error: Option<SharedString>,
}

/// The dot that tells an environment's state at a glance.
pub fn dot(link: &Link, cx: &App) -> Div {
    let colors = cx.theme().colors;
    div().flex_none().size(px(7.)).rounded_full().bg(match link {
        Link::Connected => colors.success,
        Link::Off | Link::Offline => colors.muted_foreground.opacity(0.4),
        Link::Connecting | Link::Reconnecting(_) => colors.warning,
        Link::Failed(_) | Link::Unsupported => colors.danger,
    })
}

pub fn render(this: &mut Settings, window: &mut Window, cx: &mut Context<Settings>) -> Vec<AnyElement> {
    let saved = this.hub.read(cx).live.read(cx).saved();
    let ids: Vec<String> = this.hub.read(cx).remotes.iter().map(|remote| remote.id.clone()).collect();
    let add = Button::new("add-environment").outline().xs().icon(IconName::Plus).label("Add environment").on_click(cx.listener(|_, _, _, cx| cx.emit(Event::AddEnvironment)));
    let mut rows: Vec<AnyElement> = ids.iter().enumerate().filter_map(|(index, id)| row(this, index, ids.len(), saved.iter().find(|saved| saved.id == *id), id, cx)).collect();
    if rows.is_empty() {
        rows.push(note("No environments yet. Add one by its pairing link: run “rs3 pair” on that computer to get one.", cx));
    }
    let mut sections = vec![section("Environments", Some(add.into_any_element()), rows, cx)];
    sections.extend(super::nodes::render(this, window, cx));
    let live = this.hub.read(cx).live.clone();
    if let Some(warning) = live.read(cx).keyring_warning() {
        let unlock = (live.read(cx).keeping == rs3_core::store::Keeping::Locked).then(|| {
            let live = live.clone();
            Button::new("unlock").outline().sm().label("Unlock").on_click(move |_, _, cx| live.read(cx).unlock())
        });
        let line = Line::new("keyring", "Sign-ins are not saved", warning);
        sections.push(section("Keyring", None, vec![match unlock { Some(unlock) => line.control(unlock), None => line }.into_any_element()], cx));
    }
    let computer = Button::new("this-computer").outline().sm().label("This computer…").on_click(move |_, window, cx| crate::desktop::open_computer(&live, window, cx));
    sections.push(section("This computer", None, vec![Line::new("local-server", "Local server", "Manage the server on this computer and access from other devices.").control(computer).into_any_element()], cx));
    if ids.len() > 1 {
        const WEIGHTS: [(i64, &str); 4] = [(100, "Prefer"), (50, "Normal"), (25, "Less often"), (0, "Manual only")];
        let weights = this.hub.read(cx).client("loadBalancingWeights");
        let choices = ids.into_iter().map(|id| {
            let label = saved.iter().find(|item| item.id == id).map_or_else(|| id.clone(), |item| item.label.clone());
            let weight = weights[&id].as_i64().unwrap_or(50);
            let name = WEIGHTS.iter().find(|(w, _)| *w == weight).map_or("Normal", |(_, name)| *name);
            let options = WEIGHTS.iter().map(|(w, title)| ((*title).into(), *w == weight, None)).collect();
            let hub = this.hub.clone();
            let key = format!("weight-{id}");
            let select = choice(key.clone(), label.clone(), name, options, false, move |index, _, cx| {
                hub.update(cx, |hub, cx| {
                    let mut weights = hub.client("loadBalancingWeights");
                    weights[&id] = WEIGHTS[index].0.into();
                    hub.save_client([("loadBalancingWeights".into(), weights)].into_iter().collect(), cx);
                });
            }, cx);
            Line::new(key, label, "Preference when Auto balance is on in General.").control(select).into_any_element()
        }).collect();
        sections.push(section("Auto balance", None, choices, cx));
    }
    sections
}

fn row(this: &mut Settings, index: usize, count: usize, saved: Option<&SavedEnvironment>, id: &str, cx: &mut Context<Settings>) -> Option<AnyElement> {
    let (shows_routes, shows_access) = (this.open.contains(&format!("routes {id}")), this.open.contains(&format!("permissions {id}")));
    let hub = this.hub.read(cx);
    let remote = hub.remote(id)?;
    let known: Vec<Known> = this.now.known.clone();
    let own = known.iter().find(|known| known.id == id)?;
    let (name, second) = names(own, &known);
    let status = remote.link.text();
    let route_count = saved.map_or(0, |saved| saved.routes.len());
    let version = remote.config("environment")["serverVersion"].as_str().unwrap_or_default().to_owned();
    let subtitle = [second, remote.address.to_string(), status.clone(), if version.is_empty() { version } else { format!("rs3 {version}") }].into_iter().filter(|part| !part.is_empty()).collect::<Vec<_>>().join(" · ");
    let is_on = remote.link != Link::Off;
    let is_blocked = remote.link == Link::Unsupported;
    let is_connected = remote.is_connected();
    let can_rename = is_connected && remote.can("environmentName") && remote.may("settings:write");
    let address = remote.address.to_string();
    let access = shows_access.then(|| permissions(remote, is_connected, cx));
    let retry = matches!(remote.link, Link::Offline | Link::Reconnecting(_) | Link::Failed(_));
    let dot = dot(&remote.link, cx);
    let key = SharedString::from(id.to_owned());
    let view = cx.entity();
    let toggle = |what: &'static str, label: String, is_open: bool, cx: &mut Context<Settings>| {
        let id = format!("{what} {key}");
        Button::new(ElementId::Name(id.clone().into())).ghost().xs().label(label.clone()).icon(if is_open { IconName::ChevronDown } else { IconName::ChevronRight }).accessibility_label(format!("{label} of {name}")).aria_expanded(is_open).on_click(cx.listener(move |this, _, _, cx| this.fold(&id, cx)))
    };
    let routes_label = if route_count == 1 { "1 route".to_owned() } else { format!("{route_count} routes") };
    let details = h_flex().gap_1().child(toggle("routes", if shows_routes { "Routes".into() } else { routes_label }, shows_routes, cx)).child(toggle("permissions", "Permissions".into(), shows_access, cx));
    let menu = {
        let (view, id, name) = (view.clone(), key.clone(), name.clone());
        let live = this.hub.read(cx).live.clone();
        let via = live.read(cx).via(&id);
        let is_ssh = matches!(via, Some(rs3_core::store::Via::Ssh(_)));
        let is_disconnected = via.as_ref().is_some_and(|via| live.read(cx).ssh_disconnected(via));
        let can_forward = is_connected && live.read(cx).forward_refusal(&id).is_none();
        Button::new("environment-menu").ghost().small().icon(IconName::Ellipsis).accessibility_label(format!("More actions for {name}")).dropdown_menu_with_anchor(Anchor::TopRight, move |menu, _, _| {
            let act = |run: fn(&mut Settings, SharedString, &mut Window, &mut Context<Settings>)| {
                let (view, id) = (view.clone(), id.clone());
                move |_: &ClickEvent, window: &mut Window, cx: &mut App| view.update(cx, |this, cx| run(this, id.clone(), window, cx))
            };
            let address = address.clone();
            menu.item(PopupMenuItem::new("Rename…").disabled(!can_rename).on_click(act(rename)))
                .item(PopupMenuItem::new("Move up").disabled(index == 0).on_click(act(|this, id, _, cx| step(this, &id, -1, cx))))
                .item(PopupMenuItem::new("Move down").disabled(index + 1 == count).on_click(act(|this, id, _, cx| step(this, &id, 1, cx))))
                .item(PopupMenuItem::new("Copy MCP URL").on_click(move |_, _, cx| cx.write_to_clipboard(ClipboardItem::new_string(format!("{}/mcp", address.trim_end_matches('/'))))))
                .separator()
                .item({
                    let (live, id) = (live.clone(), id.clone());
                    PopupMenuItem::new("Forward a port…").disabled(!can_forward).on_click(move |_, window, cx| crate::desktop::open_forwards(&live, Some(id.clone()), window, cx))
                })
                .when(is_ssh, |menu| {
                    let (live, id) = (live.clone(), id.clone());
                    menu.item(if is_disconnected { PopupMenuItem::new("Reconnect SSH").on_click(move |_, _, cx| live.read(cx).retry(&id)) } else { PopupMenuItem::new("Disconnect SSH").on_click(move |_, _, cx| live.update(cx, |live, cx| live.disconnect(&id, cx))) })
                })
                .item(PopupMenuItem::new("Remove from this device…").danger().on_click(act(|_, id, _, cx| cx.emit(Event::RemoveEnvironment(id)))))
        })
    };
    let live = this.hub.read(cx).live.clone();
    let controls = h_flex()
        .gap_2()
        .when(retry, |line| {
            let (live, id) = (live.clone(), key.clone());
            line.child(Button::new("retry").ghost().small().icon(IconName::RefreshCw).tooltip("Retry now").accessibility_label(format!("Retry {name} now")).on_click(move |_, _, cx| live.read(cx).retry(&id)))
        })
        .child({
            let id = key.clone();
            Switch::new("is-on").checked(is_on).disabled(is_blocked).accessibility_label(format!("Switch {} {name}", if is_on { "off" } else { "on" })).tooltip(if is_blocked { "Client not supported" } else if is_on { "Switch off" } else { "Switch on" }).on_click(cx.listener(move |this, on: &bool, _, cx| {
                let on = *on;
                this.hub.read(cx).live.clone().update(cx, |live, cx| live.switch(&id, on, cx));
            }))
        })
        .child(menu);
    let mut line = Line::new(format!("environment-{id}"), name.clone(), subtitle).beside(dot).control(controls).below(details);
    if shows_routes && let Some(saved) = saved {
        line = line.below(routes(saved, &name, cx));
    }
    if let Some(access) = access {
        line = line.below(access);
    }
    Some(line.into_any_element())
}

fn step(this: &mut Settings, id: &str, by: isize, cx: &mut Context<Settings>) {
    let hub = this.hub.read(cx);
    let Some(index) = hub.remotes.iter().position(|remote| remote.id == id) else { return };
    hub.live.clone().update(cx, |live, cx| live.move_environment(id, index.saturating_add_signed(by), cx));
}

/// What this device may do there.
fn permissions(remote: &Remote, is_connected: bool, cx: &App) -> AnyElement {
    let colors = cx.theme().colors;
    let small = |text: &'static str| div().text_xs().text_color(colors.muted_foreground).child(text);
    if !is_connected || remote.session.as_ref().is_none_or(|session| session["authenticated"] != true) {
        return small(if is_connected { "Loading permissions…" } else { "Connect this environment to see its permissions." }).into_any_element();
    }
    let has = remote.permissions();
    let lines = contract().scopes.iter().map(|scope| {
        let allowed = has.contains(&scope.scope.as_str());
        let state = if allowed { "Allowed" } else { "Not granted" };
        h_flex().id(ElementId::Name(scope.scope.clone().into())).role(Role::ListItem).aria_label(format!("{}: {state}", scope.title)).w_full().text_xs().gap_3().child(div().flex_1().child(scope.title.clone())).child(div().text_color(colors.muted_foreground).child(state))
    });
    v_flex().w_full().max_w(px(460.)).gap_1().child(small("These permissions apply to this client’s current connection.")).children(lines).into_any_element()
}

fn routes(saved: &SavedEnvironment, name: &str, cx: &mut Context<Settings>) -> AnyElement {
    let colors = cx.theme().colors;
    let first = usize::from(saved.via.is_some());
    let count = saved.routes.len();
    let list = saved.routes().unwrap_or_default();
    let lines: Vec<AnyElement> = list
        .iter()
        .enumerate()
        .map(|(index, route)| {
            let address = SharedString::from(route.address().to_owned());
            let in_use = saved.last_route.as_deref() == Some(route.address());
            let id = saved.id.clone();
            let reorder = |label: &'static str, icon: IconName, by: isize, disabled: bool, cx: &mut Context<Settings>| {
                let (id, list) = (id.clone(), list.clone());
                Button::new(label).ghost().xsmall().icon(icon).disabled(disabled).accessibility_label(format!("{label} {address}")).tooltip(label).on_click(cx.listener(move |this, _, _, cx| {
                    let mut list = list.clone();
                    list.swap(index, index.saturating_add_signed(by));
                    set_routes(this, &id, list, cx);
                }))
            };
            let (up, down) = (reorder("Move up", IconName::ArrowUp, -1, index <= first, cx), reorder("Move down", IconName::ArrowDown, 1, index < first || index + 1 == count, cx));
            let drop = {
                let (id, list, address, view) = (id.clone(), list.clone(), address.clone(), cx.entity());
                Button::new("remove-route").ghost().xsmall().icon(IconName::X).disabled(count == 1 || index < first).accessibility_label(format!("Remove {address}")).tooltip(if count == 1 { "The only route" } else { "Remove route" }).on_click(move |_, window, cx| {
                    let (id, list, address, view) = (id.clone(), list.clone(), address.clone(), view.clone());
                    window.open_alert_dialog(cx, move |dialog, _, _| {
                        let (id, list, view) = (id.clone(), list.clone(), view.clone());
                        dialog.title(format!("Remove {address} route?")).description("Its credential is forgotten too. The other routes stay.").ok_text("Remove").ok_variant(ButtonVariant::Danger).show_cancel(true).on_ok(move |_, _, cx| {
                            let mut list = list.clone();
                            list.remove(index);
                            view.update(cx, |this, cx| set_routes(this, &id, list, cx));
                            true
                        })
                    });
                })
            };
            h_flex()
                .id(ElementId::Name(address.clone()))
                .role(Role::ListItem)
                .aria_label(if in_use { format!("{address}, in use") } else { address.to_string() })
                .gap_1()
                .text_xs()
                .child(div().min_w_0().truncate().child(address.clone()))
                .when(in_use, |line| line.child(div().px_1p5().rounded(px(6.)).bg(colors.success.opacity(0.12)).text_color(colors.success).child("In use")))
                .child(div().flex_1())
                .child(up)
                .child(down)
                .child(drop)
                .into_any_element()
        })
        .collect();
    let (id, name) = (saved.id.clone(), name.to_owned());
    v_flex()
        .w_full()
        .gap_1()
        .child(div().text_xs().text_color(colors.muted_foreground).child(format!("Routes to {name}, preferred first")))
        .children(lines)
        .child(h_flex().child(Button::new("add-route").outline().xs().icon(IconName::Plus).label("Add route").on_click(cx.listener(move |this, _, window, cx| add_route(this, id.clone(), name.clone(), window, cx)))))
        .into_any_element()
}

fn set_routes(this: &mut Settings, id: &str, routes: Vec<Route>, cx: &mut Context<Settings>) {
    this.hub.read(cx).live.clone().update(cx, |live, cx| live.set_routes(id, routes, cx));
}

fn add_route(this: &mut Settings, id: String, name: String, window: &mut Window, cx: &mut Context<Settings>) {
    this.pages.connections = State::default();
    let link = cx.new(|cx| InputState::new(window, cx).placeholder("http://192.168.1.20:3773/pair#token=…"));
    let view = cx.entity();
    let starts = std::cell::Cell::new(true);
    window.open_dialog(cx, move |dialog, window, cx| {
        if starts.replace(false) {
            link.focus_handle(cx).focus(window, cx);
        }
        let State { adding_route, route_error } = &view.read(cx).pages.connections;
        let (view, id, link_now, adding) = (view.clone(), id.clone(), link.clone(), *adding_route);
        let danger = cx.theme().danger;
        let body = v_flex()
            .gap_3()
            .child(div().text_sm().text_color(cx.theme().muted_foreground).child("Pair this machine again over another address, such as its LAN address. It joins the existing routes instead of adding a second machine."))
            .child(Input::new(&link).aria_label("Pairing URL").disabled(adding))
            .children(route_error.clone().map(|error| div().id("route-error").role(Role::Alert).aria_label(error.clone()).text_sm().text_color(danger).child(error)));
        let footer = DialogFooter::new().child(DialogClose::new().child(Button::new("cancel").outline().label("Cancel"))).child(DialogAction::new().child(Button::new("add").primary().disabled(adding).label(if adding { "Adding…" } else { "Add route" })));
        dialog.title(format!("Add a route to {name}")).w(px(460.)).child(body).footer(footer).button_props(DialogButtonProps::default().ok_text("Add route").show_cancel(true)).on_ok(move |_, window, cx| {
            let link = link_now.read(cx).value().trim().to_owned();
            if !link.is_empty() {
                view.update(cx, |this, cx| send_route(this, id.clone(), link, window, cx));
            }
            false
        })
    });
}

fn send_route(this: &mut Settings, id: String, link: String, window: &mut Window, cx: &mut Context<Settings>) {
    if std::mem::replace(&mut this.pages.connections.adding_route, true) {
        return;
    }
    let live = this.hub.read(cx).live.clone();
    let adding = live.read(cx).add_route(link, id.clone());
    cx.spawn_in(window, async move |this, cx| {
        let result = adding.await.unwrap_or_else(|error| Err(error.to_string()));
        let _ = this.update_in(cx, |this, window, cx| {
            this.pages.connections.adding_route = false;
            match result {
                Ok(()) => {
                    live.update(cx, |live, cx| live.reload_routes(&id, cx));
                    window.close_dialog(cx);
                }
                Err(why) => this.pages.connections.route_error = Some(why.into()),
            }
            window.refresh();
            cx.notify();
        });
    })
    .detach();
    window.refresh();
}

fn rename(this: &mut Settings, id: SharedString, window: &mut Window, cx: &mut Context<Settings>) {
    let Some(remote) = this.hub.read(cx).remote(&id) else { return };
    let saved = remote.config("settings")["environmentName"].as_str().unwrap_or_default().to_owned();
    let label = remote.label.clone();
    let name = cx.new(|cx| InputState::new(window, cx).placeholder("Machine name").default_value(saved.clone()));
    let (view, starts) = (cx.entity(), std::cell::Cell::new(true));
    window.open_dialog(cx, move |dialog, window, cx| {
        if starts.replace(false) {
            name.focus_handle(cx).focus(window, cx);
        }
        let (view, id, value, saved) = (view.clone(), id.clone(), name.clone(), saved.clone());
        let footer = DialogFooter::new().child(DialogClose::new().child(Button::new("cancel").outline().label("Cancel"))).child(DialogAction::new().child(Button::new("save").primary().label("Save")));
        dialog.title(format!("Rename {label}")).w(px(420.)).child(v_flex().gap_2().child(Input::new(&name).aria_label("Environment name")).child(div().text_xs().text_color(cx.theme().muted_foreground).child("Shown to every client. Leave empty to use the machine's own name."))).footer(footer).button_props(DialogButtonProps::default().ok_text("Save").show_cancel(true)).on_ok(move |_, _, cx| {
            let next = value.read(cx).value().trim().to_owned();
            if next != saved {
                view.update(cx, |this, cx| {
                    let choice = rs3_core::settings::scope::Choice { environment: Some(id.to_string()), ..Default::default() };
                    let scope = rs3_core::settings::scope::resolve(&choice, &[], &this.now.known);
                    this.hub.update(cx, |hub, cx| hub.save(&scope, Change::Set(json!({ "environmentName": next })), false, cx));
                });
            }
            true
        })
    });
}

/// A menu of the known environments, for a page that shows one of its own choice.
pub fn environment_menu(this: &Settings, current: Option<&str>, pick: fn(&mut Settings, String, &mut Context<Settings>), cx: &mut Context<Settings>) -> AnyElement {
    let known = this.now.known.clone();
    let label = known.iter().find(|known| Some(known.id.as_str()) == current).map_or("Choose an environment".into(), |known| names(known, &this.now.known).0);
    let options = known.iter().map(|item| {
        let (name, second) = names(item, &known);
        let title = if second.is_empty() { name } else { format!("{name} · {second}") };
        (title.into(), Some(item.id.as_str()) == current, None)
    });
    let (options, view) = (options.collect(), cx.entity());
    choice("page-environment", "Environment", label, options, false, move |index, _, cx| {
        let id = known[index].id.clone();
        view.update(cx, |this, cx| pick(this, id, cx));
    }, cx)
}
