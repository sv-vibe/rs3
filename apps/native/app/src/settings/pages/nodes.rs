//! The group of nodes an environment is in, as that environment sees it.
use crate::{
    live::Notice,
    settings::{
        Settings,
        dialogs::{Ask, Kind, ask, confirm},
        hub::{Hub, Watching},
        look::Sizes as _,
        rows::{Line, choice, note, problem, section},
        rpc::{CreateGroup, LeaveGroup, RemoveNode, SetNodeAddress, WatchGroup},
    },
};
use gpui_kit::{
    assets::IconName,
    component::{
        ActiveTheme as _, Disableable as _, Sizable as _,
        button::{Button, ButtonVariants as _},
        h_flex,
        input::{Input, InputEvent, InputState},
        menu::{DropdownMenu as _, PopupMenuItem},
    },
    prelude::FluentBuilder as _,
    *,
};
use rs3_core::settings::scope::names;
use rs3_core::settings::nodes::{BAD_ADDRESS, GIVES_ACCESS, NAME_LIMIT, Pair, pairs, parse};
use rs3_wire::{
    Rpc,
    generated::{Group, NodeGroupMemberState as Member, NodeGroupMemberStateStatus as Status, NodeGroupState, PeerLinkStatus},
};
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet};

/// `None` until it has answered.
type Heard = Option<Result<NodeGroupState, String>>;

#[derive(Default)]
pub struct State {
    /// The environment whose view of its group is shown, once the user picked one.
    chosen: Option<String>,
    /// What each environment that can be in a group says.
    groups: HashMap<String, (Option<Watching>, Heard)>,
    name: Option<(Entity<InputState>, Subscription)>,
    is_creating: bool,
    /// Members on their way out.
    leaving: HashSet<String>,
}

pub fn refresh(this: &mut Settings, cx: &mut Context<Settings>) {
    let hub = this.hub.read(cx);
    let able: Vec<String> = hub.remotes.iter().filter(|remote| remote.is_connected() && remote.can("nodeGroups") && remote.may("access:read")).map(|remote| remote.id.clone()).collect();
    let state = &this.pages.nodes;
    let new: Vec<_> = able.iter().filter(|id| !state.groups.contains_key(*id)).map(|id| {
        let (view, key) = (cx.entity().downgrade(), id.clone());
        let watching = hub.watch::<WatchGroup>(id, json!({}), move |event, cx| drop(view.update(cx, |this, cx| {
            let event = event.and_then(|event| serde_json::from_value(event).map_err(|error| error.to_string()));
            if let Some((_, state)) = this.pages.nodes.groups.get_mut(&key) {
                *state = Some(event);
            }
            cx.notify();
        })), cx);
        (id.clone(), (watching, None))
    }).collect();
    this.pages.nodes.groups.retain(|id, _| able.contains(id));
    this.pages.nodes.groups.extend(new);
}

/// Its name, with its address where another machine has the same one.
pub fn shown_name(this: &Settings, id: &str, label: &SharedString) -> SharedString {
    let named = this.now.known.iter().find(|known| known.id == id).map(|known| names(known, &this.now.known));
    named.filter(|(_, second)| !second.is_empty()).map_or(label.clone(), |(name, second)| format!("{name} · {second}").into())
}

/// Whether the user may make this environment and others work on each other.
pub fn may_give_access(hub: &Hub, id: &str) -> bool {
    hub.remote(id).is_some_and(|remote| GIVES_ACCESS.iter().all(|access| remote.may(access)))
}

pub fn render(this: &mut Settings, window: &mut Window, cx: &mut Context<Settings>) -> Option<AnyElement> {
    let state = &this.pages.nodes;
    let hub = this.hub.read(cx);
    let hosts: Vec<(String, SharedString)> = hub.remotes.iter().filter(|remote| state.groups.contains_key(&remote.id)).map(|remote| (remote.id.clone(), remote.label.clone())).collect();
    let is_in_one = |id: &str| matches!(state.groups.get(id), Some((_, Some(Ok(NodeGroupState { group: Some(_), .. })))));
    let host = hosts.iter().find(|(id, _)| Some(id) == state.chosen.as_ref()).or_else(|| hosts.iter().find(|(id, _)| is_in_one(id))).or(hosts.first())?.clone();
    let (id, label) = host;
    let held = state.groups.get(&id).and_then(|(_, state)| state.clone());
    let (may_add, may_change) = (may_give_access(hub, &id), hub.remote(&id).is_some_and(|remote| remote.may("access:write")));
    let picker = (hosts.len() > 1).then(|| {
        let options = hosts.iter().map(|(other, label)| (shown_name(this, other, label), *other == id, None)).collect();
        let (view, ids) = (cx.entity(), hosts.iter().map(|(id, _)| id.clone()).collect::<Vec<_>>());
        choice("group-host", "Show the group as seen from", format!("Seen from {}", shown_name(this, &id, &label)), options, false, move |index, _, cx| view.update(cx, |this, cx| {
            this.pages.nodes.chosen = Some(ids[index].clone());
            cx.notify();
        }), cx)
    });
    let mut title = "Linked environments".to_owned();
    let mut add = None;
    let rows = match held {
        None => vec![note("Loading the node group…", cx)],
        Some(Err(why)) => vec![problem(format!("Could not load the node group. {why}"), cx)],
        Some(Ok(NodeGroupState { group, unavailable, .. })) => {
            let is_off = unavailable.is_some();
            let mut rows: Vec<AnyElement> = unavailable.map(|why| Line::new("groups-off", "Node groups are off here", why).into_any_element()).into_iter().collect();
            match group {
                Some(group) => {
                    title = format!("{title} · {}", group.name);
                    let (host, name, members) = (id.clone(), group.name.clone(), group.members.iter().map(|member| member.environment_id.clone()).collect::<Vec<_>>());
                    add = (may_add && !is_off).then(|| Button::new("add-node").primary().xs().icon(IconName::Plus).label("Add node").on_click(cx.listener(move |this, _, window, cx| super::join::open(this, &host, &name, &members, window, cx))));
                    rows.extend(group.members.iter().map(|member| member_row(this, &id, &group, member, may_change, is_off, cx)));
                    rows.extend(pairs(&group).into_iter().map(|pair| pair_row(&id, &group, pair, may_change && !is_off, cx)));
                }
                None if !is_off => rows.push(create_row(this, &id, &label, may_add, window, cx)),
                None => {}
            }
            rows
        }
    };
    let action = (picker.is_some() || add.is_some()).then(|| h_flex().gap_2().children(picker).children(add).into_any_element());
    Some(section(title, action, rows, cx))
}

fn create_row(this: &mut Settings, id: &str, label: &str, may_create: bool, window: &mut Window, cx: &mut Context<Settings>) -> AnyElement {
    let line = Line::new("no-group", format!("{label} is in no group"), "In a group of Linux machines, agents see every machine's load, start helpers there and can ask to move a thread. To join an existing group, add this machine from one of its nodes.");
    if !may_create {
        return line.into_any_element();
    }
    let id = id.to_owned();
    let (name, _) = this.pages.nodes.name.get_or_insert_with(|| {
        let name = cx.new(|cx| InputState::new(window, cx).placeholder("Group name"));
        let id = id.clone();
        let hearing = cx.subscribe(&name, move |this: &mut Settings, _, event, cx| match event {
            InputEvent::PressEnter { .. } => create(this, &id, cx),
            _ => cx.notify(),
        });
        (name, hearing)
    });
    let name = name.clone();
    let is_creating = this.pages.nodes.is_creating;
    let is_empty = name.read(cx).value().trim().is_empty();
    let button = Button::new("create-group").primary().sm().label(if is_creating { "Creating…" } else { "Create group" }).disabled(is_creating || is_empty).on_click(cx.listener(move |this, _, _, cx| create(this, &id, cx)));
    line.control(h_flex().gap_2().child(div().w(px(160.)).child(Input::new(&name).small().min_h(px(28.)).disabled(is_creating).aria_label("Group name"))).child(button)).into_any_element()
}

fn create(this: &mut Settings, id: &str, cx: &mut Context<Settings>) {
    let Some((field, _)) = &this.pages.nodes.name else { return };
    let name = field.read(cx).value().trim().to_owned();
    if name.is_empty() || this.pages.nodes.is_creating {
        return;
    }
    if name.encode_utf16().count() > NAME_LIMIT {
        return this.tell(Notice::failed("Could not create the group", format!("Use a name of at most {NAME_LIMIT} characters.")), cx);
    }
    this.pages.nodes.is_creating = true;
    let work = this.hub.read(cx).call::<CreateGroup>(id, json!({ "name": name }), cx);
    finish(work, "Could not create the group".into(), |state| {
        state.is_creating = false;
        state.name = None;
    }, cx);
}

/// The new state of the group comes over its stream, so an answer only ends the waiting.
fn finish(work: Task<Result<Value, String>>, failed: String, done: impl FnOnce(&mut State) + 'static, cx: &mut Context<Settings>) {
    cx.notify();
    cx.spawn(async move |this, cx| {
        let result = work.await;
        let _ = this.update(cx, |this, cx| {
            done(&mut this.pages.nodes);
            if let Err(why) = result {
                this.tell(Notice::failed(failed, why), cx);
            }
            cx.notify();
        });
    })
    .detach();
}

fn mono(text: &str, cx: &App) -> Div {
    div().w_full().truncate().text_xs().font_family(cx.theme().mono_font_family.clone()).text_color(cx.theme().colors.muted_foreground).child(text.to_owned())
}

fn name_of(group: &Group, id: &str) -> String {
    group.members.iter().find(|member| member.environment_id == id).map_or_else(|| id.to_owned(), |member| member.label.clone())
}

fn member_row(this: &Settings, host: &str, group: &Group, member: &Member, may_change: bool, is_off: bool, cx: &mut Context<Settings>) -> AnyElement {
    let colors = cx.theme().colors;
    let id = member.environment_id.clone();
    let is_here = member.status == Status::Here;
    let is_leaving = this.pages.nodes.leaving.contains(&id);
    let (status, tone) = match member.status {
        Status::Here => ("This node", colors.success),
        Status::Online => ("Online", colors.success),
        Status::Connecting => ("Connecting…", colors.warning),
        _ => ("Offline", colors.muted_foreground.opacity(0.4)),
    };
    let status = if !is_leaving { status } else if is_here { "Leaving…" } else { "Removing…" };
    let version = this.hub.read(cx).remote(&id).and_then(|remote| remote.config("environment")["serverVersion"].as_str().map(|version| format!("rs3 {version}")));
    let late = (!member.up_to_date).then(|| "Does not have the latest change to the group yet".to_owned());
    let text = [Some(status.to_owned()), version, late].into_iter().flatten().collect::<Vec<_>>().join(" · ");
    let line = Line::new(format!("node-{id}"), member.label.clone(), text).beside(div().flex_none().size(px(7.)).rounded_full().bg(tone)).below(mono(&member.address, cx));
    // Leaving stays possible while a policy turns groups off.
    if !may_change || is_off && !is_here {
        return line.into_any_element();
    }
    let (view, host, member, name) = (cx.entity(), host.to_owned(), member.clone(), group.name.clone());
    let menu = Button::new("node-menu").ghost().small().icon(IconName::Ellipsis).disabled(is_leaving).accessibility_label(format!("More actions for {}", member.label)).dropdown_menu_with_anchor(Anchor::TopRight, move |menu, _, _| {
        let address = {
            let (view, host, member) = (view.clone(), host.clone(), member.clone());
            PopupMenuItem::new("Change address…").on_click(move |_, window, cx| change_address(&view, &host, None, (&member.environment_id, &member.label), &member.address, window, cx))
        };
        let (view, host, member, name) = (view.clone(), host.clone(), member.clone(), name.clone());
        menu.when(!is_off, |menu| menu.item(address)).item(PopupMenuItem::new(if is_here { "Leave group…" } else { "Remove from group…" }).danger().on_click(move |_, window, cx| take_out(&view, &host, &member, &name, window, cx)))
    });
    line.control(menu).into_any_element()
}

fn take_out(view: &Entity<Settings>, host: &str, member: &Member, group: &str, window: &mut Window, cx: &mut App) {
    let (is_here, label, id) = (member.status == Status::Here, member.label.clone(), member.environment_id.clone());
    let stays = "Projects, threads and files stay where they are.";
    let (title, text) = if is_here {
        (format!("Leave {group}?"), format!("{label} and the other nodes can no longer work on each other. {stays}"))
    } else {
        let later = if member.status == Status::Offline { " It is offline and hears of this when it is back." } else { "" };
        (format!("Remove {label} from {group}?"), format!("It and the other nodes can no longer work on each other. {stays}{later}"))
    };
    let (view, host) = (view.clone(), host.to_owned());
    confirm(title, text, if is_here { "Leave" } else { "Remove" }, move |_, cx| view.update(cx, |this, cx| {
        this.pages.nodes.leaving.insert(id.clone());
        let hub = this.hub.read(cx);
        let work = if is_here { hub.call::<LeaveGroup>(&host, json!({}), cx) } else { hub.call::<RemoveNode>(&host, json!({ "environmentId": id }), cx) };
        let (id, failed) = (id.clone(), if is_here { "Could not leave the group".into() } else { format!("Could not remove {label}") });
        finish(work, failed, move |state| _ = state.leaving.remove(&id), cx);
    }), window, cx);
}

fn pair_row(host: &str, group: &Group, pair: Pair, may_change: bool, cx: &mut Context<Settings>) -> AnyElement {
    let (from, to) = (name_of(group, &pair.from), name_of(group, &pair.to));
    let title = format!("{from} {} {to}", if pair.failing.is_some() { "does not reach" } else { "has its own address for" });
    let key = format!("pair-{}-{}", pair.from, pair.to);
    let line = Line::new(key, title, "");
    let line = match &pair.failing {
        None => line,
        Some(link) => {
            let why = link.failure.as_ref().map_or("The link failed.", |failure| &failure.message);
            let again = if link.status == PeerLinkStatus::Connecting { " Trying again…" } else { "" };
            line.below(div().w_full().text_xs().line_height(relative(1.5)).text_color(cx.theme().colors.danger).child(format!("{why}{again}")))
        }
    };
    let line = line.below(mono(&pair.address, cx));
    if !may_change {
        return line.into_any_element();
    }
    let (view, host) = (cx.entity(), host.to_owned());
    let usual = pair.has_own_address.then(|| {
        let (host, input) = (host.clone(), json!({ "from": pair.from, "to": pair.to, "address": null }));
        Button::new("usual-address").ghost().xs().label("Use the usual address").accessibility_label(format!("Use the usual address of {to}")).on_click(cx.listener(move |this, _, _, cx| {
            let work = this.hub.read(cx).call::<SetNodeAddress>(&host, input.clone(), cx);
            finish(work, "Could not change the address".into(), |_| {}, cx);
        }))
    });
    let change = Button::new("change-address").outline().xs().label(if pair.has_own_address { "Change address" } else { "Use another address" }).on_click(move |_, window, cx| change_address(&view, &host, Some((&pair.from, &from)), (&pair.to, &to), &pair.address, window, cx));
    line.control(h_flex().gap_2().children(usual).child(change)).into_any_element()
}

/// Asks how all others reach a node, or how `from` alone does.
fn change_address(view: &Entity<Settings>, host: &str, from: Option<(&str, &str)>, (to, label): (&str, &str), address: &str, window: &mut Window, cx: &mut App) {
    let text = from.map_or("Where the other nodes reach it over SSH.".to_owned(), |(_, from)| format!("Where {from} alone reaches it over SSH. The other nodes keep theirs."));
    let (view, host, from, to) = (view.clone(), host.to_owned(), from.map(|(from, _)| from.to_owned()), to.to_owned());
    ask(format!("Address of {label}"), text, "Save", vec![Ask::new("SSH address", address, Kind::Line).placeholder("user@host")], move |given, _, cx| {
        let address = given[0].text();
        if parse(address).is_none() {
            return Err(BAD_ADDRESS.into());
        }
        Ok(call::<SetNodeAddress>(&view, &host, json!({ "from": from, "to": to, "address": address }), cx))
    }, window, cx);
}

fn call<R: Rpc<Input = Value, Output = Value, Error = Value> + 'static>(view: &Entity<Settings>, host: &str, input: Value, cx: &App) -> Task<Result<(), String>> {
    let work = view.read(cx).hub.read(cx).call::<R>(host, input, cx);
    cx.background_spawn(async move { work.await.map(drop) })
}
