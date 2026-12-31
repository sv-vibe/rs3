//! What the window can do, as commands. A feature with commands of its own adds them the same way.
use super::{Command, add, overview};
use crate::{
    app::Shell,
    live::{Live, Notice, Outcome, desk::Record, on_thread},
    model::{Link, Section, Thread, now, split},
    palette::{Intent, items, rows::{Group, Item}},
    preferences,
    sidebar::{self, Sidebar},
};
use gpui_kit::{assets::IconName, component::{WindowExt as _, notification::{Notification, NotificationType}}, *};
use rs3_core::store::Theme;
use rs3_wire::methods::{OrchestrationGetThreadProjection, ServerRefreshProviders};
use serde_json::json;
use std::sync::Arc;

/// The window and where the user has been in it.
struct Desk {
    visited: Vec<SharedString>,
    at: usize,
    warned: usize,
}

impl Global for Desk {}

pub use crate::desktop::shell;

/// Notes the thread the window shows, for Back and Forward.
pub fn visited(thread: &SharedString, cx: &mut App) {
    if !cx.has_global::<Desk>() || thread.is_empty() || split(thread).1.starts_with("new:") {
        return;
    }
    let desk = cx.global_mut::<Desk>();
    if desk.visited.get(desk.at) != Some(thread) {
        desk.visited.truncate(desk.at + 1);
        desk.visited.push(thread.clone());
        desk.at = desk.visited.len() - 1;
    }
}

/// What leads the project's name, which the palette sets in bold.
pub const NEW_THREAD_IN: &str = "New thread in ";

const APPEARANCES: [(Theme, &str, IconName); 3] = [(Theme::System, "System", IconName::Monitor), (Theme::Light, "Light", IconName::Sun), (Theme::Dark, "Dark", IconName::Moon)];

/// Adds the window's commands, first those of the web app's palette in its order.
pub fn init(cx: &mut App) {
    cx.set_global(Desk { visited: vec![], at: 0, warned: 0 });
    // The panel's commands go below those the web app has.
    let others = super::take_all(cx);
    let act = |act: fn(&mut Shell, &mut Window, &mut Context<Shell>)| move |window: &mut Window, cx: &mut App| items::with_shell(window, cx, |shell, window, cx| act(shell, window, cx));
    let live = |act: fn(&mut Live, SharedString, &Record, &mut Context<Live>)| {
        move |window: &mut Window, cx: &mut App| {
            items::with_shell(window, cx, |shell, _, cx| {
                let thread = shell.thread.clone();
                shell.live.update(cx, |live, cx| if let Some(record) = live.record(&thread) {
                    act(live, thread, &record, cx);
                });
            })
        }
    };
    let connected = |window: &Window, cx: &App| read(window, cx, |shell, cx| shell.connected(cx).next()).is_some();
    let browse = |page: &'static str| move |window: &mut Window, cx: &mut App| items::with_shell(window, cx, |shell, window, cx| shell.browse(page, window, cx));

    add(Command::new("commandPalette.toggle", "Command palette", IconName::Search, act(|shell, window, cx| shell.open_palette(Intent::Search, window, cx))).hidden(), cx);
    add(
        Command::new("chat.newLocal", "New thread", IconName::SquarePen, act(|shell, window, cx| match shell.current_project(cx) {
            Some(project) => shell.start_in(&project, window, cx),
            None => shell.open_palette(Intent::NewThreadIn, window, cx),
        }))
        .words(&["new thread", "chat", "create", "draft"])
        .offered(|window, cx| project_name(window, cx).map(|title| format!("{NEW_THREAD_IN}{title}").into())),
        cx,
    );
    add(
        Command::new("action:new-thread-in", "New thread in...", IconName::SquarePen, act(|shell, window, cx| shell.open_palette(Intent::NewThreadIn, window, cx)))
            .words(&["new thread", "project", "pick", "choose", "select"])
            .when(|window, cx| read(window, cx, |shell, cx| (!shell.model.read(cx).projects.is_empty()).then_some(())).is_some())
            .menu(|window, cx| read(window, cx, |shell, cx| Some(items::new_thread_in(shell.live.read(cx), shell.model.read(cx), shell.sidebar.read(cx), shell.current_project(cx).as_deref(), shell.scratch_environment(cx)))).unwrap_or_default()),
        cx,
    );
    add(
        Command::new("chat.new", "New thread", IconName::SquarePen, act(|shell, window, cx| match &shell.model.read(cx).projects[..] {
            [project] => shell.start_in(&project.id.clone(), window, cx),
            _ => shell.open_palette(Intent::NewThreadIn, window, cx),
        }))
        .hidden(),
        cx,
    );
    add(
        Command::new("chat.newWithoutProject", "New thread without a project", IconName::MessageSquareDashed, act(|shell, window, cx| if let Some(environment) = shell.scratch_environment(cx) {
            shell.start_without_project(&environment, window, cx);
        }))
        .words(&["new thread", "no project", "without project", "none", "chat"])
        .when(|window, cx| read(window, cx, |shell, cx| shell.scratch_environment(cx)).is_some()),
        cx,
    );

    // The open thread.
    let is_thread = |window: &Window, cx: &App| record(window, cx).is_some();
    let on = |offer: fn(&Record) -> Option<&'static str>| move |window: &Window, cx: &App| record(window, cx).as_ref().and_then(offer).map(Into::into);
    let can = |can: fn(&sidebar::Offers) -> bool| move |window: &Window, cx: &App| read(window, cx, |shell, cx| sidebar::offers(&shell.thread, shell.sidebar.read(cx), cx)).as_ref().is_some_and(can);
    add(Command::new("chat.find", "Find in current thread", IconName::TextSearch, act(|shell, window, cx| shell.conversation(window, cx).timeline.update(cx, |timeline, cx| timeline.open_find(window, cx)))).words(&["find", "search", "messages", "plans"]).when(is_thread), cx);
    add(Command::new("action:port-forwards", "Forwarded ports", IconName::Cable, |window, cx| window.dispatch_action(Box::new(crate::desktop::OpenForwards), cx)).words(&["forward port", "port forwarding", "forwarded ports", "ports", "tunnel"]).when(connected), cx);
    add(
        Command::new("thread.copyReference", "Copy thread", IconName::Link, act(|shell, window, cx| shell.copy_link(window, cx)))
            .words(&["copy", "thread", "thread id", "link", "reference"])
            .when(is_thread)
            .about(|window, cx| open_thread(window, cx).map(|thread| thread.title)),
        cx,
    );
    add(
        Command::new("action:link-pull-request", "Link pull request to thread", IconName::Link2, |window, cx| {
            let found = shell(window, cx).map(|shell| (shell.read(cx).live.clone(), shell.read(cx).thread.clone()));
            if let Some((live, thread)) = found {
                crate::forge::link_dialog(&live, &thread, window, cx);
            }
        })
        .words(&["link", "pull request", "pr", "attach", "stack"])
        .when(can(|_| true)),
        cx,
    );
    add(
        Command::new("action:subagents", "Show subagents", IconName::Bot, act(|shell, _, cx| shell.work.space.update(cx, |_, cx| cx.emit(crate::workspace::Event::Agents))))
            .words(&["subagents", "agents", "lineage", "delegated", "children", "panel"])
            .when(is_thread)
            .idle(|window, cx| read(window, cx, |shell, cx| {
                let listed = shell.model.read(cx).lists.get(split(&shell.thread).0)?;
                listed.threads.iter().find(|thread| thread.nested && thread.parent.as_deref() == Some(&*shell.thread)).map(|_| ())
            }).is_none()),
        cx,
    );
    add(Command::new("action:restart-agent-session", "Restart agent session", IconName::RotateCcw, act(Shell::restart_agent)).words(&["restart", "reset", "reload", "agent", "session", "skills", "plugins", "mcp"]).when(can(|_| true)), cx);
    add(
        Command::new("thread.popout", "Pop out into window", IconName::SquareArrowOutUpRight, |window, cx| window.dispatch_action(Box::new(crate::desktop::PopOut), cx))
            .words(&["popout", "pop out", "detach", "window", "new window"])
            .when(move |window, cx| preferences::get(cx).thread_popout_windows_enabled && is_thread(window, cx)),
        cx,
    );
    add(Command::new("thread.pin", "", IconName::Pin, live(|live, thread, record, cx| live.pin(&thread, !record.is_pinned, cx))).offered(on(|record| record.can_pin.then_some(if record.is_pinned { "Unpin thread" } else { "Pin thread" }))), cx);
    add(Command::new("thread.settle", "", IconName::CircleCheck, live(|live, thread, record, cx| live.act(vec![(thread, vec![if record.is_settled { crate::live::Act::Unsettle(None) } else { crate::live::Act::Settle }])], "change settled state", |_, _| {}, cx))).offered(on(|record| record.can_settle.then_some(if record.is_settled { "Un-settle thread" } else { "Settle thread" }))), cx);
    add(
        Command::new("action:snooze", "Snooze", IconName::Clock, |_, _| {})
            .when(can(|offers| offers.snooze))
            .menu(|window, cx| read(window, cx, |shell, cx| {
                let presets = sidebar::snooze_times(&shell.thread, shell.sidebar.read(cx), cx).into_iter().map(|preset| {
                    let row = Item::run(format!("snooze:{}", preset.label), preset.label, IconName::Clock, &[], move |window, cx| {
                        // "In 3 hours" counts from now, however long the menu was open.
                        let until = preset.minutes.map_or(preset.until, |minutes| now() + minutes * 60_000);
                        items::with_shell(window, cx, |shell, _, cx| {
                            let key: Arc<str> = (*shell.thread).into();
                            shell.sidebar.update(cx, |sidebar, cx| sidebar.snooze(vec![key], until, cx));
                        });
                    });
                    row.described(preset.when, false)
                });
                let custom = Item::run("snooze:custom", "Custom…", IconName::Clock, &[], listed(|sidebar, key, window, cx| sidebar::custom_snooze(vec![key], sidebar, window, cx)));
                Some(vec![Group::new("snooze", "Snooze", presets.chain([custom]).collect())])
            }).unwrap_or_default()),
        cx,
    );
    add(Command::new("action:wake", "", IconName::Clock, live(|live, thread, _, cx| live.act(vec![(thread, vec![crate::live::Act::Wake])], "wake thread", |_, _| {}, cx))).words(&["unsnooze"]).offered(on(|record| record.is_snoozed.then_some("Wake thread"))), cx);
    add(
        Command::new("action:group", "", IconName::ListTree, listed(|sidebar, key, window, cx| sidebar::pick_group(vec![key], sidebar, window, cx)))
            .offered(|window, cx| read(window, cx, |shell, cx| sidebar::offers(&shell.thread, shell.sidebar.read(cx), cx)).filter(|offers| offers.group).map(|offers| if offers.ungroup { "Move to group…" } else { "Add to group…" }.into())),
        cx,
    );
    add(Command::new("action:ungroup", "Remove from group", IconName::Ungroup, listed(|sidebar, key, _, cx| sidebar.update(cx, |sidebar, cx| sidebar.set_group(vec![key], None, cx)))).when(can(|offers| offers.ungroup)), cx);
    add(Command::new("action:rename-thread", "Rename thread", IconName::Pencil, act(|shell, window, cx| shell.rename(shell.thread.clone(), window, cx))).words(&["title", "name"]).when(|window, cx| record(window, cx).is_some()), cx);
    add(Command::new("thread.regenerateTitle", "", IconName::RefreshCw, live(|live, thread, _, cx| live.regenerate_title(&thread, cx))).offered(on(|record| (record.can_retitle && !record.is_retitling).then_some("Regenerate title"))), cx);
    add(Command::new("action:mark-unread", "", IconName::MailOpen, live(|live, thread, _, cx| live.mark_unread(&thread, cx))).offered(on(|record| (record.can_mark_unread && !record.is_unread).then_some("Mark unread"))), cx);
    add(
        Command::new("thread.toggleRead", "", IconName::MailOpen, live(|live, thread, record, cx| if record.is_unread { live.mark_read(&thread, cx) } else { live.mark_unread(&thread, cx) }))
            .offered(on(|record| record.can_mark_unread.then_some("Toggle read")))
            .hidden(),
        cx,
    );
    add(
        Command::new("action:move-project", "Move to project…", IconName::Folder, listed(|sidebar, key, window, cx| {
            if let Some(thread) = sidebar.read(cx).thread(&key) {
                sidebar::move_project(thread, sidebar, window, cx);
            }
        }))
        .when(can(|offers| offers.move_project)),
        cx,
    );
    add(
        Command::new("action:continue-elsewhere", sidebar::ELSEWHERE, IconName::MonitorUp, act(|shell, window, cx| crate::moves::open(&shell.live, &shell.model, shell.thread.clone(), window, cx)))
            .words(&["move", "machine", "server", "gpu", "hand off"])
            .when(can(|offers| offers.elsewhere))
            .idle(|window, cx| record(window, cx).is_some_and(|record| record.is_running)),
        cx,
    );
    add(Command::new("action:promote", "Turn into project", IconName::FolderPlus, live(|live, thread, _, cx| live.change_project(&thread, None, cx))).when(can(|offers| offers.promote)), cx);
    add(Command::new("action:copy-other", "Copy other", IconName::Copy, |_, _| {}).words(&["branch", "path", "thread id"]).when(|window, cx| record(window, cx).is_some()).menu(copies), cx);
    add(Command::new("action:archive", "", IconName::Archive, live(|live, thread, _, cx| live.act(vec![(thread, vec![crate::live::Act::Archive])], "archive thread", |_, _| {}, cx))).offered(on(|record| (!record.is_running).then_some("Archive thread"))), cx);
    add(
        Command::new("action:delete", "Delete", IconName::Trash, |window, cx| {
            let found = shell(window, cx).map(|shell| (shell.read(cx).live.clone(), shell.read(cx).thread.clone()));
            if let Some((live, thread)) = found {
                crate::workspace::confirm_delete(live, thread, window, cx);
            }
        })
        .when(can(|_| true)),
        cx,
    );

    // Files, projects and pages.
    let has_files = |window: &Window, cx: &App| read(window, cx, |shell, _| (!shell.thread.is_empty() && shell.modal.is_none()).then_some(())).is_some();
    add(Command::new("filePicker.toggle", "Go to file", IconName::FileSearch, |window, cx| window.dispatch_action(Box::new(crate::files::PickFile), cx)).words(&["open file", "file picker", "find file", "quick open"]).when(has_files), cx);
    add(Command::new("projectSearch.toggle", "Search project contents", IconName::TextSearch, |window, cx| window.dispatch_action(Box::new(crate::files::SearchContents), cx)).words(&["search project", "find in files", "grep", "content search", "text search"]).when(has_files), cx);
    add(
        Command::new("action:new-project", "New project", IconName::FolderGit2, act(|shell, window, cx| shell.open_palette(Intent::NewProject, window, cx)))
            .words(&["new project", "create project", "empty", "repository", "repo", "git init"])
            .when(|window, cx| read(window, cx, |shell, cx| shell.connected(cx).find(|environment| shell.live.read(cx).configured(environment).is_some_and(|configured| configured.new_projects.is_some()))).is_some())
            .stays(),
        cx,
    );
    add(
        Command::new("action:add-project", "Add project", IconName::FolderPlus, act(|shell, window, cx| shell.open_palette(Intent::AddProject, window, cx)))
            .words(&["add project", "folder", "directory", "browse", "clone", "remote", "repository", "repo", "git", "gitlab", "url", "environment"])
            .stays(),
        cx,
    );
    super::themes::register(cx);
    add(
        Command::new("appearance.cycle", "Change appearance", IconName::Monitor, |window, cx| {
            let next = (APPEARANCES.iter().position(|(theme, ..)| *theme == preferences::get(cx).theme).unwrap_or(0) + 1) % APPEARANCES.len();
            let (theme, name, _) = APPEARANCES[next];
            appear(theme, window, cx);
            struct Appearance;
            window.push_notification(Notification::new().id::<Appearance>().title(format!("Appearance: {name}")).with_type(NotificationType::Info), cx);
        })
        .words(&["light", "dark", "system", "mode", "theme", "toggle"])
        .menu(|_, cx| {
            let current = preferences::get(cx).theme;
            let row = |(theme, name, icon): (Theme, &'static str, IconName)| Item { is_current: theme == current, ..Item::run(format!("appearance:{name}"), name, icon, &["appearance", "mode"], move |window, cx| appear(theme, window, cx)) };
            vec![Group::new("appearance", "Change appearance", APPEARANCES.into_iter().map(row).collect())]
        }),
        cx,
    );
    add(
        Command::new("action:toggle-boring-sidebar", "", IconName::Folder, act(|shell, _, cx| shell.sidebar.update(cx, |sidebar, cx| sidebar.toggle_by_project(cx))))
            .words(&["toggle boring sidebar", "group by project", "project folders"])
            .offered(|window, cx| read(window, cx, |shell, cx| Some(if shell.sidebar.read(cx).is_by_project() { "Turn off boring sidebar" } else { "Turn on boring sidebar" }.into()))),
        cx,
    );
    add(Command::new("action:pull-requests", "Open pull requests", IconName::GitPullRequestArrow, act(|shell, window, cx| shell.show_page(crate::forge::Page::Requests, window, cx))).fixed("mod+shift+g").words(&["merge requests", "mrs", "mr", "gitlab", "review", "merge", "branch"]).when(connected), cx);
    add(Command::new("action:issues", "Open issues", IconName::CircleDot, act(|shell, window, cx| shell.show_page(crate::forge::Page::Issues, window, cx))).fixed("mod+shift+i").words(&["issues", "issue", "bugs", "tracker", "gitlab", "triage"]).when(|window, cx| read(window, cx, |shell, cx| shell.connected(cx).find(|environment| shell.live.read(cx).has_capability(environment, "issues"))).is_some()), cx);
    add(Command::new("usage.open", "Open usage", IconName::ChartNoAxesColumn, act(|shell, window, cx| shell.toggle_usage(window, cx))).words(&["usage", "use", "tokens", "limits", "stats", "analytics"]).when(connected), cx);
    let grouped = |window: &Window, cx: &App| read(window, cx, |shell, cx| Some(!crate::machines::able(shell.live.read(cx), shell.model.read(cx)).is_empty())) == Some(true);
    add(Command::new("machines.open", "Open machines", IconName::Cpu, act(|shell, window, cx| shell.toggle_machines(window, cx))).words(&["machines", "nodes", "node group", "load", "gpu", "cpu", "memory", "cluster"]).when(grouped), cx);
    add(Command::new("workspace.focusNext", "Focus Next Workspace Area", IconName::Monitor, act(|shell, window, cx| shell.move_focus(1, window, cx))).words(&["accessibility", "navigation", "focus", "F6"]), cx);
    add(Command::new("workspace.focusPrevious", "Focus Previous Workspace Area", IconName::Monitor, act(|shell, window, cx| shell.move_focus(-1, window, cx))).words(&["accessibility", "navigation", "focus", "F6"]), cx);
    add(Command::new("action:settings", "Open settings", IconName::Settings, act(|shell, window, cx| shell.open_settings(window, cx))).words(&["settings", "preferences", "configuration"]).fixed("mod+,"), cx);
    add(
        Command::new("action:project-pin", "", IconName::Pin, act(|shell, _, cx| if let Some(project) = shell.live.read(cx).project_of(&shell.thread) {
            shell.sidebar.update(cx, |sidebar, cx| sidebar.toggle_project_pin(&project, cx));
        }))
        .words(&["pin", "unpin", "project", "favorite"])
        .offered(|window, cx| read(window, cx, |shell, cx| {
            let sidebar = shell.sidebar.read(cx);
            let group = sidebar.group_of(&shell.live.read(cx).project_of(&shell.thread)?).filter(|group| sidebar.may_pin(group, cx))?;
            Some(if group.pinned { "Unpin project" } else { "Pin project" }.into())
        }))
        .about(project_name),
        cx,
    );
    add(
        Command::new("action:project-settings", "Project settings", IconName::Folder, act(|shell, window, cx| if let Some(project) = shell.current_project(cx) {
            shell.work.project_settings()(&project, window, cx);
        }))
        .words(&["project", "settings", "name", "scripts", "workspace", "checkout", "remove", "rs3.json"])
        .when(|window, cx| project_name(window, cx).is_some())
        .about(project_name),
        cx,
    );

    // What only this app lists.
    add(Command::new("environment.add", "Add environment", IconName::Laptop, act(|shell, window, cx| shell.add_environment(window, cx))).words(&["connect", "pair", "computer", "server"]), cx);
    add(Command::new("action:keyboard-shortcuts", "Keyboard shortcuts", IconName::Keyboard, overview::open).words(&["keybindings", "keys", "shortcut overview", "help"]), cx);
    add(Command::new("action:open-browser", "Open rs3 in your browser", IconName::ExternalLink, act(|shell, window, cx| shell.open_browser(window, cx))).words(&["web", "sign in"]).when(connected), cx);
    add(Command::new("action:server-settings", "Open server settings in your browser", IconName::ExternalLink, browse("/settings")).words(&["settings", "server", "configuration", "keybindings"]).when(connected), cx);
    add(Command::new("sidebar.toggle", "Toggle sidebar", IconName::PanelLeft, act(|shell, window, cx| shell.toggle_sidebar(window, cx))).words(&["thread list", "hide", "show"]).yields(|window, cx| {
        // The same key makes selected text bold.
        read(window, cx, |shell, cx| {
            let composer = shell.conversation(window, cx).composer;
            let input = composer.read(cx).input.read(cx);
            Some(input.focus.is_focused(window) && !input.draft.selection.is_empty())
        }) == Some(true)
    }), cx);
    for (id, label, icon, direction, key) in [
        ("thread.previousTurn", "Previous turn", IconName::ArrowUp, crate::timeline::Jump::Previous, "alt+arrowup"),
        ("thread.nextTurn", "Next turn", IconName::ArrowDown, crate::timeline::Jump::Next, "alt+arrowdown"),
    ] {
        add(Command::new(id, label, icon, move |window, cx| items::with_shell(window, cx, |shell, window, cx| shell.conversation(window, cx).timeline.update(cx, |timeline, cx| timeline.jump(&direction, cx)))).fixed(key).repeats().when(is_thread), cx);
    }
    add(
        Command::new("thread.stop", "Stop", IconName::Square, act(|shell, window, cx| {
            let thread = shell.conversation(window, cx).thread;
            shell.live.update(cx, |live, cx| live.stop(&thread, cx));
        }))
        .words(&["interrupt", "cancel", "turn"])
        .when(|window, cx| read(window, cx, |shell, cx| Some(is_running(&shell.conversation(window, cx).thread, shell, cx))) == Some(true))
        // Escape closes these before it stops anything.
        .yields(|window, cx| read(window, cx, |shell, cx| {
            let open = shell.conversation(window, cx);
            Some(shell.modal.is_some() || open.pickers.read(cx).is_open() || open.timeline.read(cx).handles_escape(window))
        }) == Some(true)),
        cx,
    );
    add(
        Command::new("thread.editQueuedMessage", "Edit last queued message", IconName::Pencil, act(|shell, window, cx| if let Some(run) = last_queued(shell, window, cx) {
            shell.conversation(window, cx).composer.update(cx, |composer, cx| composer.edit_queued(&run, window, cx));
        }))
        .words(&["queue", "edit"])
        .when(|window, cx| read(window, cx, |shell, cx| last_queued(shell, window, cx)).is_some()),
        cx,
    );
    add(
        Command::new("chat.citeSelection", "Cite selection", IconName::TextQuote, act(|shell, window, cx| shell.conversation(window, cx).timeline.update(cx, |timeline, cx| timeline.cite(cx))))
            .words(&["quote", "reply"])
            .when(|window, cx| read(window, cx, |shell, cx| shell.conversation(window, cx).timeline.read(cx).can_cite().then_some(())).is_some()),
        cx,
    );
    add(
        Command::new("thread.steerQueuedMessage", "Send first queued message now", IconName::ArrowUp, act(|shell, window, cx| {
            let thread = shell.conversation(window, cx).thread;
            let first = shell.model.read(cx).details(&thread).and_then(|details| details.queue.first().map(|queued| queued.run.clone()));
            // One open in the message box waits for its edit.
            if let Some(run) = first.filter(|run| shell.live.read(cx).editing(&thread).is_none_or(|edit| edit.run != **run)) {
                shell.live.update(cx, |live, cx| live.send_queued(&thread, &run, cx));
            }
        }))
        .words(&["queue", "steer"])
        .when(|window, cx| read(window, cx, |shell, cx| shell.model.read(cx).details(&shell.conversation(window, cx).thread).filter(|details| !details.queue.is_empty()).map(|_| ())).is_some()),
        cx,
    );

    // Sending. These run only from the message box.
    let typed = |window: &Window, cx: &App| read(window, cx, |shell, cx| shell.typing(window, cx).then_some(())).is_some();
    let started = |window: &Window, cx: &App| read(window, cx, |shell, _| (!shell.is_draft()).then_some(())).is_some();
    add(Command::new("composer.sendAlternate", "Queue or steer instead", IconName::ArrowUp, act(|shell, window, cx| shell.conversation(window, cx).composer.update(cx, |composer, cx| composer.send(true, window, cx)))).hidden().when(typed), cx);
    add(Command::new("composer.sendBackground", "Start in background", IconName::ArrowUp, act(|shell, window, cx| shell.send_behind(window, cx))).hidden().when(typed), cx);
    add(Command::new("composer.sendAndNextThread", "Send and go to next thread", IconName::ArrowUp, act(|shell, window, cx| {
        shell.conversation(window, cx).composer.update(cx, |composer, cx| composer.send(false, window, cx));
        window.defer(cx, |window, cx| items::with_shell(window, cx, |shell, window, cx| shell.step_thread(1, window, cx)));
    })).hidden().when(move |window, cx| typed(window, cx) && started(window, cx)), cx);
    add(Command::new("composer.sendAndNewThread", "Send and start a new thread", IconName::ArrowUp, act(|shell, window, cx| {
        let project = shell.current_project(cx);
        shell.conversation(window, cx).composer.update(cx, |composer, cx| composer.send(false, window, cx));
        if let Some(project) = project {
            window.defer(cx, move |window, cx| items::with_shell(window, cx, |shell, window, cx| shell.start_in(&project, window, cx)));
        }
    })).hidden().when(move |window, cx| typed(window, cx) && started(window, cx)), cx);

    // Moving between threads.
    add(Command::new("navigation.back", "Back", IconName::ArrowLeft, |window, cx| travel(-1, window, cx)), cx);
    add(Command::new("navigation.forward", "Forward", IconName::ArrowRight, |window, cx| travel(1, window, cx)), cx);
    add(Command::new("thread.previous", "Previous thread", IconName::ArrowUp, act(|shell, window, cx| shell.step_thread(-1, window, cx))).hidden().repeats(), cx);
    add(Command::new("thread.next", "Next thread", IconName::ArrowDown, act(|shell, window, cx| shell.step_thread(1, window, cx))).hidden().repeats(), cx);
    for number in 0..9 {
        let run = move |window: &mut Window, cx: &mut App| items::with_shell(window, cx, |shell, window, cx| {
            let thread = shell.sidebar.read(cx).visible().nth(number);
            if let Some(thread) = thread {
                shell.open(thread, window, cx);
            }
        });
        add(Command::new(format!("thread.jump.{}", number + 1), "Go to thread", IconName::MessageSquare, run).hidden(), cx);
    }

    others.into_iter().for_each(|command| add(command, cx));

    super::set_facts(
        move |name, window, cx| {
            let state = |fact: fn(&Shell, &App) -> bool| shell(window, cx).is_some_and(|shell| fact(shell.read(cx), cx));
            let open = || Some(shell(window, cx)?.read(cx).conversation(window, cx));
            match name {
                "isDesktop" => true,
                "rightPanelOpen" => state(|shell, cx| shell.panel.read(cx).is_open()),
                "isMac" => false,
                "composerEmpty" => open().is_some_and(|open| open.composer.read(cx).is_empty(cx)),
                "turnRunning" => shell(window, cx).is_some_and(|shell| is_running(&shell.read(cx).conversation(window, cx).thread, shell.read(cx), cx)),
                "composerRequiresModifier" => open().is_some_and(|open| preferences::needs_modifier(&open.composer.read(cx).input.read(cx).draft.value(), cx)),
                "modelPickerOpen" => open().is_some_and(|open| open.pickers.read(cx).is_open()),
                "draftThreadRoute" => state(|shell, _| shell.is_draft()),
                _ => false,
            }
        },
        cx,
    );
}

fn read<T>(window: &Window, cx: &App, read: impl FnOnce(&Shell, &App) -> Option<T>) -> Option<T> {
    read(shell(window, cx)?.read(cx), cx)
}

fn is_running(thread: &str, shell: &Shell, cx: &App) -> bool {
    shell.model.read(cx).thread(thread).is_some_and(|thread| thread.running)
}

/// The message Alt+Up opens. The key stays with the caret when there is none, or while another is open.
fn last_queued(shell: &Shell, window: &Window, cx: &App) -> Option<SharedString> {
    let (live, thread) = (shell.live.read(cx), shell.conversation(window, cx).thread);
    let is_free = live.editing(&thread).is_none() && live.edit_refused(&thread, cx).is_none();
    shell.model.read(cx).details(&thread).filter(|_| is_free)?.queue.last().map(|queued| queued.run.clone())
}

/// Does what the thread list's menu does, with the open thread.
fn listed(act: fn(&Entity<Sidebar>, Arc<str>, &mut Window, &mut App)) -> impl Fn(&mut Window, &mut App) + 'static {
    move |window, cx| {
        let found = shell(window, cx).map(|shell| (shell.read(cx).sidebar.clone(), shell.read(cx).thread.clone()));
        if let Some((sidebar, thread)) = found {
            act(&sidebar, (*thread).into(), window, cx);
        }
    }
}

fn open_thread(window: &Window, cx: &App) -> Option<Thread> {
    read(window, cx, |shell, cx| shell.model.read(cx).thread(&shell.thread).cloned())
}

fn record(window: &Window, cx: &App) -> Option<Record> {
    read(window, cx, |shell, cx| shell.live.read(cx).record(&shell.thread))
}

/// The project that new threads go to.
fn project_name(window: &Window, cx: &App) -> Option<SharedString> {
    read(window, cx, |shell, cx| {
        let project = shell.current_project(cx)?;
        shell.model.read(cx).projects.iter().find(|known| known.id == project).map(|known| known.title.clone())
    })
}

fn appear(theme: Theme, window: &mut Window, cx: &mut App) {
    items::with_shell(window, cx, |shell, _, cx| preferences::change(&shell.live, cx, |preferences| preferences.theme = theme));
}

fn copies(window: &Window, cx: &App) -> Vec<Group> {
    let Some((record, thread)) = record(window, cx).zip(open_thread(window, cx)) else { return vec![] };
    let row = |value: &'static str, title: &'static str, icon: IconName, text: String| Item::run(value, title, icon, &[], move |_, cx| cx.write_to_clipboard(ClipboardItem::new_string(text.clone())));
    let id = split(&thread.id).1.to_owned();
    let rows = [Some(row("copy:id", "Thread ID", IconName::Hash, id)), record.branch.map(|branch| row("copy:branch", "Branch", IconName::GitBranch, branch)), record.folder.map(|folder| row("copy:path", "Path", IconName::Folder, folder))];
    vec![Group::new("copy-other", "Copy other", rows.into_iter().flatten().collect())]
}

fn travel(by: isize, window: &mut Window, cx: &mut App) {
    let desk = cx.global_mut::<Desk>();
    let Some(at) = desk.at.checked_add_signed(by).filter(|at| *at < desk.visited.len()) else { return };
    desk.at = at;
    let thread = desk.visited[at].clone();
    items::with_shell(window, cx, |shell, window, cx| shell.open(thread, window, cx));
}

impl Shell {
    pub fn is_draft(&self) -> bool {
        split(&self.thread).1.starts_with("new:")
    }

    /// The connected environments, in the order they were added.
    pub fn connected<'a>(&self, cx: &'a App) -> impl Iterator<Item = SharedString> + use<'a> {
        self.model.read(cx).environments.iter().filter(|known| known.link == Link::Connected).map(|known| known.id.clone())
    }

    /// Follows the web app, which has the rules of the server it came from, or else of the first
    /// environment: this app has no server of its own. Known rules stay while a connection is away.
    pub fn follow_rules(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let live = self.live.read(cx);
        let rules = |environment: &str| live.configured(environment).filter(|configured| !configured.rules.is_empty());
        let first = self.model.read(cx).environments.iter().find_map(|known| rules(&known.id));
        let open = rules(split(&self.thread).0);
        let issues = first.as_ref().map_or(0, |configured| configured.issues);
        let path = first.as_ref().map(|configured| configured.keybindings_path.clone()).unwrap_or_default();
        self.scripts = open.map(|configured| configured.rules).unwrap_or_default();
        super::set_rules(first.map(|configured| Arc::clone(&configured.rules)), cx);
        if std::mem::replace(&mut cx.global_mut::<Desk>().warned, issues) == 0 && issues > 0 {
            struct Broken;
            window.push_notification(Notification::new().id::<Broken>().title("Invalid keybindings configuration").message(format!("Some of the rules in {path} are left out.")).with_type(NotificationType::Warning), cx);
        }
    }

    pub fn open_palette(&mut self, intent: Intent, window: &mut Window, cx: &mut Context<Self>) {
        // The palette reads this window's state.
        let palette = self.palette.clone();
        window.defer(cx, move |window, cx| palette.update(cx, |palette, cx| palette.open(intent, window, cx)));
    }

    pub fn focus_composer(&self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.takes_messages(cx) { return self.timeline.read(cx).focus.clone().focus(window, cx); }
        self.composer.read(cx).input.clone().update(cx, |input, cx| input.focus(window, cx));
    }

    /// Where a new thread goes: the open thread's project, or the only one.
    pub fn current_project(&self, cx: &App) -> Option<SharedString> {
        let projects = &self.model.read(cx).projects;
        let open = self.live.read(cx).project_of(&self.thread).filter(|open| projects.iter().any(|project| project.id == *open));
        open.or_else(|| self.home_project(cx))
    }

    /// The project the start page opens: the one worked in last on a machine that answers.
    pub fn home_project(&self, cx: &App) -> Option<SharedString> {
        let (model, live) = (self.model.read(cx), self.live.read(cx));
        let mut threads: Vec<_> = model.threads.iter().collect();
        threads.sort_by_key(|thread| std::cmp::Reverse(thread.updated_at));
        let is_connected = |id: &str| model.environment(id).is_some_and(|known| known.link == Link::Connected);
        let mut recent: Vec<_> = threads.iter().filter_map(|thread| live.project_of(&thread.id)).filter(|id| model.projects.iter().any(|project| project.id == *id)).collect();
        recent.extend(model.projects.iter().map(|project| project.id.clone()));
        recent.iter().find(|id| is_connected(id)).or(recent.first()).cloned()
    }

    pub fn start_in(&mut self, project: &SharedString, window: &mut Window, cx: &mut Context<Self>) {
        let draft = self.live.update(cx, |live, cx| live.draft(project, cx));
        self.open(draft, window, cx);
    }

    /// The latest thread of a project, or a new one.
    pub fn open_project(&mut self, project: &SharedString, window: &mut Window, cx: &mut Context<Self>) {
        let live = self.live.read(cx);
        let threads = self.model.read(cx).threads.iter().filter(|thread| thread.section != Section::Settled && split(&thread.id).0 == split(project).0 && live.project_of(&thread.id).as_ref() == Some(project));
        match threads.max_by_key(|thread| thread.updated_at).map(|thread| thread.id.clone()) {
            Some(thread) => self.open(thread, window, cx),
            None => self.start_in(project, window, cx),
        }
    }

    /// Which environment takes a thread without a project: the open one's, or the only one that can.
    pub fn scratch_environment(&self, cx: &App) -> Option<SharedString> {
        let live = self.live.read(cx);
        let able: Vec<SharedString> = self.connected(cx).filter(|environment| live.configured(environment).is_some_and(|configured| configured.scratch.is_some())).collect();
        let open = split(&self.thread).0;
        able.iter().find(|environment| environment.as_ref() == open).or(able.first().filter(|_| able.len() == 1)).cloned()
    }

    pub fn start_without_project(&mut self, environment: &str, window: &mut Window, cx: &mut Context<Self>) {
        let (made, environment) = (self.live.read(cx).scratch_project(environment, cx), environment.to_owned());
        cx.spawn_in(window, async move |this, cx| {
            let made = made.await;
            let _ = this.update_in(cx, |this, window, cx| match made {
                Ok(project) => {
                    // The list may not have the project yet when it is new.
                    let (palette, project) = (this.palette.clone(), format!("{environment}/{project}").into());
                    window.defer(cx, move |window, cx| palette.update(cx, |palette, cx| palette.start_once_listed(project, window, cx)));
                }
                Err(error) => this.live.update(cx, |live, cx| live.tell(Notice { title: "Could not start without a project".into(), text: error.into(), is_error: true, copy: None, open: None }, cx)),
            });
        })
        .detach();
    }

    /// The environment whose pages the browser opens: the open thread's if it is connected.
    fn browser_environment(&self, cx: &App) -> Option<SharedString> {
        let open = split(&self.thread).0;
        self.connected(cx).find(|environment| environment.as_ref() == open).or_else(|| self.connected(cx).next())
    }

    /// Opens a page of the web app in the user's browser, which has a sign-in of its own.
    pub fn browse(&mut self, page: &str, _: &mut Window, cx: &mut Context<Self>) {
        let address = self.browser_environment(cx).and_then(|environment| self.live.read(cx).address(&environment));
        match address {
            Some(address) => cx.open_url(&format!("{address}{page}")),
            None => self.live.update(cx, |live, cx| live.tell(Notice { title: "Environment unavailable".into(), text: "The selected environment is not connected.".into(), is_error: true, copy: None, open: None }, cx)),
        }
    }

    /// Opens the web app and shows a code that signs it in once. A device that may not make one
    /// still gets the page.
    pub fn open_browser(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(environment) = self.browser_environment(cx) else { return self.browse("/", window, cx) };
        let code = self.live.read(cx).browser_code(&environment, cx);
        cx.spawn_in(window, async move |this, cx| {
            let code = code.await;
            let _ = this.update_in(cx, |this, window, cx| match code {
                Ok((page, code)) => {
                    let text = format!("Enter the code {code} on the page that opens. It works once, within five minutes. A browser that is signed in already does not need it.");
                    crate::app::show(&Notice { title: "Sign in your browser".into(), text: text.into(), is_error: false, copy: Some(code.into()), open: None }, window, cx);
                    cx.open_url(&page);
                }
                Err(_) => this.browse("/", window, cx),
            });
        })
        .detach();
    }

    /// Lets go of the agent, which starts anew with the next message, and reads what it offers again.
    fn restart_agent(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        let (key, live) = (self.thread.clone(), self.live.clone());
        let Some((remote, record)) = live.read(cx).remote(&key).zip(live.read(cx).record(&key)) else { return };
        let instance = self.model.read(cx).listed(&key).map(|thread| thread.instance.clone());
        let sessions = live.read(cx).call::<OrchestrationGetThreadProjection>(&key, json!({ "threadId": split(&key).1, "fields": ["providerSessions"] }), cx);
        cx.spawn(async move |_, cx| {
            let mut problem = None;
            match sessions.await {
                Ok(held) => for session in held.provider_sessions {
                    let command = on_thread("provider-session.detach", split(&key).1, json!({ "providerSessionId": session.id, "reason": "client-requested" }));
                    match remote.dispatch(command).await {
                        Outcome::Done => {}
                        Outcome::Refused(reason) => problem = Some(reason.into()),
                        _ => problem = Some("The connection dropped before this finished.".into()),
                    }
                },
                Err(error) => problem = Some(error.text()),
            }
            if let Some(problem) = problem {
                return live.update(cx, |live, cx| live.tell(Notice::error("Could not restart the agent session", problem), cx));
            }
            let refresh = live.update(cx, |live, cx| {
                live.tell(Notice { title: "Agent session will restart".into(), text: "Your next message restarts the agent. This conversation is kept.".into(), is_error: false, copy: None, open: None }, cx);
                live.call::<ServerRefreshProviders>(&key, json!({ "instanceId": instance, "cwd": record.folder, "fresh": true }), cx)
            });
            if let Err(error) = refresh.await {
                live.update(cx, |live, cx| live.tell(Notice::error("Could not read the agent's tools again", error.text()), cx));
            }
        })
        .detach();
    }

    fn copy_link(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (environment, thread) = split(&self.thread);
        let address = self.live.read(cx).address(environment).or_else(|| self.model.read(cx).environment(&self.thread).map(|known| known.address.trim_end_matches('/').to_owned()));
        cx.write_to_clipboard(ClipboardItem::new_string(format!("{}/{environment}/{thread}", address.unwrap_or_default())));
        struct Copied;
        window.push_notification(Notification::new().id::<Copied>().title("Thread link copied").with_type(NotificationType::Success), cx);
    }

    /// The thread before or after the open one in the list, around its ends.
    fn step_thread(&mut self, by: isize, window: &mut Window, cx: &mut Context<Self>) {
        let threads: Vec<_> = self.sidebar.read(cx).visible().collect();
        let count = threads.len() as isize;
        let at = threads.iter().position(|thread| thread == &self.thread).map(|at| at as isize);
        let next = match at {
            _ if count == 0 => return,
            Some(at) => (at + by).rem_euclid(count),
            None if by > 0 => 0,
            None => count - 1,
        };
        self.open(threads[next as usize].clone(), window, cx);
    }

    /// Moves the keyboard between the thread list, the conversation and the message box.
    fn move_focus(&mut self, by: isize, window: &mut Window, cx: &mut Context<Self>) {
        let list = self.sidebar.clone();
        let (timeline, input) = (self.timeline.read(cx).focus.clone(), self.composer.read(cx).input.read(cx).focus.clone());
        let mut areas = vec![timeline.clone()];
        if self.model.read(cx).thread(&self.thread).is_some() {
            areas.push(input);
        }
        let has_list = self.sidebar_visible(window);
        let count = areas.len() as isize + isize::from(has_list);
        let at = match areas.iter().position(|area| area.contains_focused(window, cx)) {
            Some(at) => at as isize + isize::from(has_list),
            None if has_list => 0,
            None => -1,
        };
        let next = (at + by).rem_euclid(count);
        match (next - isize::from(has_list)).try_into() {
            Ok(at) => { let at: usize = at; areas[at].focus(window, cx) }
            Err::<usize, _>(_) => list.update(cx, |list, cx| list.focus(window, cx)),
        }
    }

    /// Starts the thread and stays here, ready for the next one.
    fn send_behind(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.starts_behind = true;
        self.composer.update(cx, |composer, cx| composer.send(false, window, cx));
    }
}

