//! The menus of threads, groups and folders, and of the list itself.
use super::{Event, Sidebar, dialog, row::{GroupRow, ThreadRow}};
use crate::{live::Act, model::{now, split}};
use gpui_kit::{
    component::{button::ButtonVariant, WindowExt as _, menu::{PopupMenu, PopupMenuItem}},
    prelude::FluentBuilder as _,
    *,
};
use rs3_core::state::list::{self, ListThread, ProjectOrder, RunState, Section};
use std::sync::Arc;

type Keys = Vec<Arc<str>>;

pub const ELSEWHERE: &str = "Continue on another node…";

/// An item that calls the sidebar.
fn item(label: impl Into<SharedString>, sidebar: &Entity<Sidebar>, act: impl Fn(&mut Sidebar, &mut Window, &mut Context<Sidebar>) + 'static) -> PopupMenuItem {
    let sidebar = sidebar.clone();
    PopupMenuItem::new(label).on_click(move |_, window, cx| sidebar.update(cx, |sidebar, cx| act(sidebar, window, cx)))
}

fn copy(label: &'static str, text: String) -> PopupMenuItem {
    PopupMenuItem::new(label).on_click(move |_, _, cx| cx.write_to_clipboard(ClipboardItem::new_string(text.clone())))
}

/// The times to snooze a thread until.
pub fn snooze_times(key: &str, sidebar: &Sidebar, cx: &App) -> Vec<list::Preset> {
    let rules = sidebar.model.read(cx).lists.get(split(key).0).map(|listed| listed.presets.clone());
    let is_24_hour = crate::preferences::get(cx).client.get("timestampFormat").is_none_or(|value| value != "12-hour");
    list::clock_presets(&rules.unwrap_or_else(list::default_presets), &jiff_sidebar::ZonedDateTime::now(), is_24_hour)
}

/// Threads of several environments share the times of the first.
pub fn snooze_items(menu: PopupMenu, keys: Keys, sidebar: &Entity<Sidebar>, cx: &App) -> PopupMenu {
    let presets = keys.first().map(|key| snooze_times(key, sidebar.read(cx), cx)).unwrap_or_default();
    let menu = presets.into_iter().fold(menu.min_w(px(210.)), |menu, preset| {
        let (keys, until, minutes) = (keys.clone(), preset.until, preset.minutes);
        let (label, when) = (SharedString::from(preset.label), SharedString::from(preset.when));
        let spoken = format!("{label} {when}");
        let element = PopupMenuItem::element(move |_, cx| {
            use component::ActiveTheme as _;
            component::h_flex().w_full().justify_between().gap_4().child(label.clone()).child(div().text_xs().text_color(cx.theme().muted_foreground).child(when.clone()))
        });
        let sidebar = sidebar.clone();
        menu.item(element.accessibility_label(spoken).on_click(move |_, _, cx| {
            // "In 3 hours" counts from now, however long the menu was open.
            let until = minutes.map_or(until, |minutes| now() + minutes * 60_000);
            sidebar.update(cx, |sidebar, cx| sidebar.snooze(keys.clone(), until, cx));
        }))
    });
    let sidebar = sidebar.clone();
    menu.separator().item(PopupMenuItem::new("Custom…").on_click(move |_, window, cx| dialog::custom_snooze(keys.clone(), &sidebar, window, cx)))
}

pub fn for_row(menu: PopupMenu, row: &ThreadRow, sidebar: &Entity<Sidebar>, window: &mut Window, cx: &mut Context<PopupMenu>) -> PopupMenu {
    let targets = sidebar.read(cx).targets(&row.key);
    if targets.len() > 1 { for_several(menu, targets, sidebar, window, cx) } else { thread_menu(menu, &row.key, sidebar, window, cx) }
}

fn can_mark_unread(thread: &ListThread) -> bool {
    let ended = thread.run.as_ref().is_some_and(|run| run.completed_at.is_some() && !matches!(run.state, RunState::Interrupted | RunState::Cancelled));
    ended && !thread.quiet && thread.can_archive()
}

/// Which of the things that not every thread allows can be done with one.
pub struct Offers {
    pub snooze: bool,
    pub group: bool,
    pub ungroup: bool,
    pub move_project: bool,
    pub promote: bool,
    /// Another node of its group could take it.
    pub elsewhere: bool,
}

/// None where this device may only read.
pub fn offers(key: &str, sidebar: &Sidebar, cx: &App) -> Option<Offers> {
    let thread = sidebar.thread(key).filter(|thread| !sidebar.forbidden.contains(thread.environment()))?;
    let (moves, promotes) = sidebar.live.read(cx).project_actions(key);
    let is_scratch = || sidebar.projects.iter().any(|project| project.is_scratch && split(&project.key) == (thread.environment(), &thread.project));
    let group = sidebar.has_groups(&thread);
    Some(Offers {
        snooze: list::can_snooze(&thread, now()),
        group,
        ungroup: group && thread.group.is_some(),
        move_project: moves && !thread.nested && !thread.moves,
        elsewhere: !thread.nested && !thread.moves && thread.delegated_from.is_none() && sidebar.live.read(cx).has_nodes(key),
        promote: promotes && !thread.nested && thread.worktree.is_some() && is_scratch(),
    })
}

/// What can be done with a thread, for its row and for the open thread's header.
pub fn thread_menu(menu: PopupMenu, key: &str, sidebar: &Entity<Sidebar>, window: &mut Window, cx: &mut Context<PopupMenu>) -> PopupMenu {
    let view = sidebar.read(cx);
    let id = SharedString::from(key.to_owned());
    let Some(thread) = view.model.read(cx).listed(key).cloned() else {
        let model = view.model.read(cx);
        if !model.archived.iter().flatten().any(|row| row.id == id) || !model.lists.get(split(key).0).is_some_and(|list| list.may_change) {
            return menu.item(PopupMenuItem::new("This connection cannot change threads or projects.").disabled(true));
        }
        let live = view.live.clone();
        let deleted: Arc<str> = key.into();
        return menu
            .item(PopupMenuItem::new("Unarchive thread").on_click(move |_, _, cx| live.update(cx, |live, cx| live.unarchive(id.clone(), cx))))
            .separator()
            .item(delete_item(vec![deleted], sidebar));
    };
    let menu = if crate::preferences::get(cx).thread_popout_windows_enabled || view.live.read(cx).is_popped(key) {
        let id = id.clone();
        menu.item(item("Pop out into window", sidebar, move |_, _, cx| cx.emit(Event::PopOut(id.clone()))))
    } else { menu };
    let thread = view.thread(key).unwrap_or(thread);
    let key = thread.key.clone();
    let keys = vec![key.clone()];
    let one = |label: &'static str, act: fn(&mut Sidebar, Keys, &mut Window, &mut Context<Sidebar>)| {
        let keys = keys.clone();
        item(label, sidebar, move |sidebar, window, cx| act(sidebar, keys.clone(), window, cx))
    };
    let folder = thread.worktree.clone().or_else(|| view.projects.iter().find(|project| split(&project.key) == (thread.environment(), &thread.project)).map(|project| project.root.clone()));
    let address = view.model.read(cx).environment(&key).map(|known| known.address.trim_end_matches('/').to_owned()).filter(|address| !address.is_empty());
    let offers = offers(&key, view, cx);
    let may_change = offers.is_some();
    let is_snoozed = list::is_snoozed(&thread, now());
    let mut menu = menu.min_w(px(190.));
    if let Some(offers) = offers {
        menu = menu.item(if thread.is_pinned() { one("Unpin", |sidebar, keys, _, cx| sidebar.unpin(keys, cx)) } else { one("Pin", |sidebar, keys, _, cx| sidebar.pin(keys, cx)) });
        menu = match (is_snoozed, offers.snooze) {
            (true, _) => menu.item(one("Wake", |sidebar, keys, _, cx| sidebar.wake(keys, cx))),
            (_, false) => menu.item(PopupMenuItem::new("Snooze").disabled(true)),
            _ => {
                let (sidebar, keys) = (sidebar.clone(), keys.clone());
                menu.submenu("Snooze", window, cx, move |menu, _, cx| snooze_items(menu, keys.clone(), &sidebar, cx))
            }
        };
        menu = menu
            .item(if thread.settled { one("Un-settle", |sidebar, keys, _, cx| sidebar.unsettle(keys, cx)) } else { one("Settle", |sidebar, keys, window, cx| sidebar.settle(keys, window, cx)) })
            .when(can_mark_unread(&thread), |menu| menu.item(one("Mark unread", |sidebar, keys, _, cx| sidebar.act_on(keys, Act::MarkUnread, "mark thread unread", cx))))
            .separator();
        if offers.move_project {
            let (owner, row) = (sidebar.clone(), thread.clone());
            menu = menu.item(PopupMenuItem::new("Move to project…").on_click(move |_, window, cx| dialog::move_project(row.clone(), &owner, window, cx)));
        }
        if offers.elsewhere {
            // The server refuses a move the user starts while a turn runs.
            let is_running = !thread.can_archive();
            menu = menu.item(item(ELSEWHERE, sidebar, { let key = id.clone(); move |this, window, cx| crate::moves::open(&this.live, &this.model, key.clone(), window, cx) }).disabled(is_running));
        }
        if offers.promote {
            menu = menu.item(one("Turn into project", |sidebar, keys, _, cx| sidebar.live.update(cx, |live, cx| live.change_project(&keys[0], None, cx))));
        }
        let renamed = id.clone();
        menu = menu
            .item(item("Fork thread", sidebar, { let key = renamed.clone(); move |_, _, cx| cx.emit(Event::Fork(key.clone())) }))
            .item(item("Link pull request…", sidebar, { let key = renamed.clone(); move |this, window, cx| crate::forge::link_dialog(&this.live, &key, window, cx) }))
            .item(item("Rename…", sidebar, move |_, _, cx| cx.emit(Event::Rename(renamed.clone()))))
            .item(if thread.retitling { PopupMenuItem::new("Regenerating…").disabled(true) } else { one("Regenerate title", |sidebar, keys, _, cx| sidebar.act_on(keys, Act::Retitle, "regenerate the title", cx)) })
            .when(offers.group, |menu| {
                let (sidebar, picked) = (sidebar.clone(), keys.clone());
                menu.item(PopupMenuItem::new(if thread.group.is_some() { "Move to group…" } else { "Add to group…" }).on_click(move |_, window, cx| dialog::pick_group(picked.clone(), &sidebar, window, cx)))
                    .when(offers.ungroup, |menu| menu.item(one("Remove from group", |sidebar, keys, _, cx| sidebar.set_group(keys, None, cx))))
            })
            .separator();
    }
    let texts = [Some(("Thread ID", thread.id().to_owned())), thread.branch.clone().map(|branch| ("Branch", branch)), folder.map(|folder| ("Path", folder))];
    menu = menu
        .when_some(address, |menu, address| menu.item(copy("Copy link", format!("{address}/{}/{}", thread.environment(), thread.id()))))
        .submenu("Copy other", window, cx, move |menu, _, _| texts.iter().flatten().fold(menu, |menu, (label, text)| menu.item(copy(label, text.clone()))));
    if may_change {
        menu = menu.separator().item(one("Archive", |sidebar, keys, _, cx| { sidebar.leave(&keys, cx); sidebar.act_on(keys, Act::Archive, "archive thread", cx) }).disabled(!thread.can_archive())).item(delete_item(keys, sidebar));
    }
    menu
}

fn delete_item(keys: Keys, sidebar: &Entity<Sidebar>) -> PopupMenuItem {
    let count = keys.len();
    let sidebar = sidebar.clone();
    let label = if count == 1 { "Delete…".to_owned() } else { format!("Delete ({count})…") };
    PopupMenuItem::new(label).danger().on_click(move |_, window, cx| {
        if count == 1 {
            return crate::workspace::confirm_delete(sidebar.read(cx).live.clone(), keys[0].clone().into(), window, cx);
        }
        let title = sidebar.read(cx).model.read(cx).thread(&keys[0]).map(|thread| thread.title.clone()).unwrap_or_default();
        let (title, text) = match count {
            1 => (format!("Delete thread \"{title}\"?"), "This permanently clears conversation history for this thread."),
            _ => (format!("Delete {count} threads?"), "This permanently clears conversation history for these threads."),
        };
        let (sidebar, keys) = (sidebar.clone(), keys.clone());
        window.open_alert_dialog(cx, move |dialog, _, _| {
            let (sidebar, keys) = (sidebar.clone(), keys.clone());
            dialog.title(title.clone()).description(text).ok_text("Delete").ok_variant(ButtonVariant::Danger).show_cancel(true).on_ok(move |_, _, cx| {
                sidebar.update(cx, |sidebar, cx| {
                    sidebar.leave(&keys, cx);
                    sidebar.act_on(keys.clone(), Act::Delete, "delete thread", cx);
                });
                true
            })
        });
    })
}

fn for_several(menu: PopupMenu, keys: Keys, sidebar: &Entity<Sidebar>, window: &mut Window, cx: &mut Context<PopupMenu>) -> PopupMenu {
    let view = sidebar.read(cx);
    let threads: Vec<Arc<ListThread>> = keys.iter().filter_map(|key| view.thread(key)).filter(|thread| !view.forbidden.contains(thread.environment())).collect();
    if threads.is_empty() {
        return menu.item(PopupMenuItem::new("This connection cannot change threads or projects.").disabled(true));
    }
    let of = |is: &dyn Fn(&ListThread) -> bool| threads.iter().filter(|thread| is(thread)).map(|thread| thread.key.clone()).collect::<Keys>();
    let several = |label: &str, keys: Keys, act: fn(&mut Sidebar, Keys, &mut Window, &mut Context<Sidebar>)| {
        (!keys.is_empty()).then(|| item(format!("{label} ({})", keys.len()), sidebar, move |sidebar, window, cx| act(sidebar, keys.clone(), window, cx)))
    };
    let all: Keys = of(&|_| true);
    let mut menu = menu.min_w(px(200.));
    menu = menu.when_some(several("Unpin", of(&ListThread::is_pinned), |sidebar, keys, _, cx| sidebar.unpin(keys, cx)), PopupMenu::item);
    if threads.iter().all(|thread| list::can_snooze(thread, now())) {
        let (sidebar, keys) = (sidebar.clone(), all.clone());
        menu = menu.submenu(format!("Snooze ({})", all.len()), window, cx, move |menu, _, cx| snooze_items(menu, keys.clone(), &sidebar, cx));
    }
    let grouped = of(&|thread| thread.group.is_some());
    let view = sidebar.read(cx);
    let can_group = threads.iter().all(|thread| view.has_groups(thread));
    menu = menu
        .when_some(several("Settle", of(&|thread| !thread.settled), |sidebar, keys, window, cx| sidebar.settle(keys, window, cx)), PopupMenu::item)
        .when_some(several("Mark unread", of(&can_mark_unread), |sidebar, keys, _, cx| sidebar.act_on(keys, Act::MarkUnread, "mark threads unread", cx)), PopupMenu::item)
        .separator()
        .when_some(several("Regenerate titles", of(&|thread| !thread.retitling), |sidebar, keys, _, cx| sidebar.act_on(keys, Act::Retitle, "regenerate titles", cx)), PopupMenu::item);
    if can_group {
        let (picker, picked) = (sidebar.clone(), all.clone());
        let label = if grouped.is_empty() { "Add to group…" } else { "Move to group…" };
        menu = menu
            .item(PopupMenuItem::new(label).on_click(move |_, window, cx| dialog::pick_group(picked.clone(), &picker, window, cx)))
            .when_some(several("Remove from group", grouped, |sidebar, keys, _, cx| sidebar.set_group(keys, None, cx)), PopupMenu::item);
    }
    menu.separator().item(delete_item(all, sidebar))
}

pub fn for_group(menu: PopupMenu, row: &GroupRow, sidebar: &Entity<Sidebar>, window: &mut Window, cx: &mut Context<PopupMenu>) -> PopupMenu {
    let (section, id) = (row.section, row.id.clone());
    let view = sidebar.read(cx);
    let members: Vec<Arc<ListThread>> = row.members.iter().filter_map(|key| view.thread(key)).collect();
    if members.iter().any(|thread| view.forbidden.contains(thread.environment())) {
        return menu.item(PopupMenuItem::new("This connection cannot change threads or projects.").disabled(true));
    }
    let Some(group) = view.group(&id) else { return menu };
    let keys = row.members.clone();
    // Any pinned member out of sight would bring the group back.
    let pinned: Keys = view.threads.iter().filter(|thread| !thread.archived && thread.is_pinned() && thread.group_id() == Some(&*id)).map(|thread| thread.key.clone()).collect();
    let mut projects: Vec<(SharedString, SharedString)> = Vec::new();
    for thread in &members {
        let key = SharedString::from(format!("{}/{}", thread.environment(), thread.project));
        let is_open = view.projects.iter().any(|project| project.key == *key && !project.archived);
        if is_open && !projects.iter().any(|(held, _)| *held == key) {
            let place = view.model.read(cx).environment(&thread.key).map(|known| known.label.clone()).unwrap_or_default();
            projects.push((key, format!("{} on {place}", view.project_name(thread)).into()));
        }
    }
    let blocked = members.iter().find(|thread| !list::can_snooze(thread, now())).cloned();
    let on_all = |label: &'static str, keys: Keys, act: fn(&mut Sidebar, Keys, &mut Window, &mut Context<Sidebar>)| item(label, sidebar, move |sidebar, window, cx| act(sidebar, keys.clone(), window, cx));
    let start = |project: SharedString| {
        let group = group.clone();
        move |sidebar: &mut Sidebar, _: &mut Window, cx: &mut Context<Sidebar>| {
            sidebar.live.update(cx, |live, _| live.next_group = Some(group.clone()));
            cx.emit(Event::New(project.clone()));
        }
    };
    let mut menu = menu.min_w(px(190.));
    menu = match &projects[..] {
        [] => menu,
        [(only, _)] => menu.item(item("New thread in group", sidebar, start(only.clone()))).separator(),
        several => {
            let choices: Vec<_> = several.iter().map(|(project, label)| (label.clone(), std::rc::Rc::new(start(project.clone())))).collect();
            let owner = sidebar.clone();
            menu.submenu("New thread in group", window, cx, move |menu, _, _| {
                choices.iter().cloned().fold(menu, |menu, (label, start)| menu.item(item(label, &owner, move |sidebar, window, cx| start(sidebar, window, cx))))
            })
            .separator()
        }
    };
    if !list::starts_collapsed(section) {
        menu = menu.item(if section == Section::Pinned { on_all("Unpin group", pinned, |sidebar, keys, _, cx| sidebar.unpin(keys, cx)) } else { on_all("Pin group", keys.clone(), |sidebar, keys, _, cx| sidebar.pin(keys, cx)) });
    }
    menu = menu.item(if section == Section::Settled { on_all("Reopen group", keys.clone(), |sidebar, keys, _, cx| sidebar.unsettle(keys, cx)) } else { on_all("Settle group", keys.clone(), |sidebar, keys, window, cx| sidebar.settle(keys, window, cx)) });
    menu = match (section, blocked) {
        (Section::Snoozed, _) => menu.item(on_all("Wake group", keys.clone(), |sidebar, keys, _, cx| sidebar.wake(keys, cx))),
        (_, Some(_)) => menu.item(PopupMenuItem::new("Snooze group").disabled(true)),
        _ => {
            let (sidebar, keys) = (sidebar.clone(), keys.clone());
            menu.submenu("Snooze group", window, cx, move |menu, _, cx| snooze_items(menu, keys.clone(), &sidebar, cx))
        }
    };
    let (edited, ungrouped) = (sidebar.clone(), sidebar.clone());
    let name = group.name.clone();
    menu.separator()
        .item(PopupMenuItem::new("Edit group…").on_click(move |_, window, cx| dialog::edit_group(group.clone(), &edited, window, cx)))
        .item(PopupMenuItem::new("Ungroup threads…").on_click(move |_, window, cx| {
            let (sidebar, id, name) = (ungrouped.clone(), id.clone(), name.clone());
            window.open_alert_dialog(cx, move |dialog, _, _| {
                let (sidebar, id) = (sidebar.clone(), id.clone());
                dialog.title(format!("Ungroup threads in \"{name}\"?")).description("Threads stay in their current lists.").ok_text("Ungroup threads").show_cancel(true).on_ok(move |_, _, cx| {
                    sidebar.update(cx, |sidebar, cx| {
                        let members = sidebar.members(&id);
                        sidebar.set_group(members, None, cx);
                    });
                    true
                })
            });
        }))
}

pub fn for_folder(menu: PopupMenu, key: &SharedString, sidebar: &Entity<Sidebar>, cx: &App) -> PopupMenu {
    let view = sidebar.read(cx);
    let Some(at) = view.groups.iter().position(|group| group.key == **key) else { return menu };
    let project = view.groups[at].members.iter().map(|at| &view.projects[*at])
        .find(|project| !project.archived && !view.forbidden.contains(project.environment()))
        .map(|project| SharedString::from(project.key.clone()));
    let group = &view.groups[at];
    let lead = &view.projects[group.members[0]];
    let (path, id) = (lead.root.clone(), SharedString::from(lead.key.clone()));
    let pin = view.may_pin(group, cx).then(|| {
        let project = lead.key.clone();
        item(if group.pinned { "Unpin project" } else { "Pin project" }, sidebar, move |sidebar, _, cx| sidebar.toggle_project_pin(&project, cx))
    });
    let only = key.to_string();
    let visible: Vec<_> = view.rows.iter().filter_map(|row| match &**row {
        super::Row::Folder(row) => Some(&row.key),
        _ => None,
    }).collect();
    let Some(at) = visible.iter().position(|id| *id == key) else { return menu };
    let moves = |label: &'static str, up: bool| {
        let key = key.clone();
        let neighbor = at.checked_add_signed(if up { -1 } else { 1 }).and_then(|i| visible.get(i)).map(|id| (*id).clone());
        let disabled = neighbor.is_none();
        item(label, sidebar, move |sidebar, _, cx| {
            let mut order: Vec<String> = sidebar.groups.iter().map(|group| group.key.clone()).collect();
            let Some(at) = order.iter().position(|id| id == key.as_ref()) else { return };
            let Some(to) = order.iter().position(|id| Some(id.as_str()) == neighbor.as_deref()) else { return };
            if (at > to) != up { return; }
            order.swap(at, to);
            sidebar.set_prefs(|prefs| (prefs.project_order, prefs.manual_order) = (ProjectOrder::Manual, order), cx);
        }).disabled(disabled)
    };
    menu.when_some(project, |menu, project| menu.item(item("New thread", sidebar, move |_, _, cx| cx.emit(Event::New(project.clone())))))
        .item(copy("Copy path", path))
        .when_some(pin, |menu, pin| menu.item(pin))
        .item(item("Project settings", sidebar, move |_, _, cx| cx.emit(Event::ProjectSettings(id.clone()))))
        .separator()
        .item(item("Show only this project", sidebar, move |sidebar, _, cx| sidebar.set_prefs(|prefs| prefs.projects = [only.clone()].into(), cx)))
        .separator()
        .item(moves("Move up", true))
        .item(moves("Move down", false))
}
