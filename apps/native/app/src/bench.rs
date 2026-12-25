//! Measurement hooks: commands on stdin, one JSON event per line on stdout. See `rs3-gpui-bench`.
use crate::{live::Act, app::Shell, model::Item, theme, timeline::item::Kind as Of};
use gpui_kit::{component::ThemeMode, *};
use serde_json::json;
use std::{cell::RefCell, io::BufRead as _, rc::Rc, sync::mpsc, time::{Duration, Instant}};

fn say(event: &str, data: impl std::fmt::Display) {
    let at = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs_f64() * 1000.;
    println!(r#"{{"ev":"{event}","t":{at:.2},"data":{data}}}"#);
}

pub fn start(shell: &Entity<Shell>, window: &mut Window, cx: &mut App) {
    window.on_next_frame(|_, _| say("window", 0));
    let listed = std::cell::Cell::new(false);
    cx.subscribe(&shell.read(cx).model.clone(), move |model, change, cx| {
        if matches!(change, crate::model::Change::Threads) && !model.read(cx).threads.is_empty() && !listed.replace(true) {
            say("threads", model.read(cx).threads.len());
        }
    })
    .detach();
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || std::io::stdin().lock().lines().map_while(Result::ok).for_each(|line| drop(tx.send(line))));
    let shell = shell.downgrade();
    window
        .spawn(cx, async move |cx| {
            loop {
                cx.background_executor().timer(Duration::from_millis(50)).await;
                while let Ok(line) = rx.try_recv() {
                    let (command, rest) = line.split_once(' ').unwrap_or((&line, ""));
                    let _ = shell.update_in(cx, |shell, window, cx| run(command, rest, shell, window, cx));
                }
            }
        })
        .detach();
}

fn run(command: &str, rest: &str, shell: &mut Shell, window: &mut Window, cx: &mut Context<Shell>) {
    match command {
        "open" => {
            let thread = shell.model.read(cx).threads.iter().find(|thread| thread.title == rest).map(|thread| thread.id.clone());
            say("open", 0);
            if let Some(thread) = thread {
                shell.open(thread, window, cx);
            }
            settled(cx.entity(), Instant::now(), window);
        }
        // A page by its web address, or nothing to close.
        "settings" => match crate::settings::Page::at(rest) {
            Some(page) => shell.show_settings(page, window, cx),
            None => say("unknown", 0),
        },
        "pair" => shell.live.update(cx, |live, cx| live.pair(rest.into(), cx)),
        // What the window knows, for scripts that wait for it.
        "state" => {
            let model = shell.model.read(cx);
            let content = model.contents.get(&shell.thread);
            let items = content.map_or(&[][..], |content| &content.items);
            let text = |item: &Item| match &item.kind {
                Of::User(user) => format!("user: {}", user.text),
                Of::Reply { text, streaming, .. } => format!("assistant{}: {}", if *streaming { " (streaming)" } else { "" }, &**text),
                Of::Step(step) => format!("step: {} {} {:?}", step.label, step.detail, step.state),
                other => format!("{other:?}"),
            };
            let link = |known: &crate::model::Environment| json!([known.label.as_ref(), known.link.text()]);
            let last: Vec<String> = items.iter().rev().take(3).map(|item| text(item).chars().rev().take(140).collect::<String>().chars().rev().collect()).collect();
            say("state", json!({
                "links": model.environments.iter().map(link).collect::<Vec<_>>(), "threads": model.threads.len(), "thread": shell.thread.as_ref(),
                "title": model.thread(&shell.thread).map(|thread| thread.title.to_string()), "items": items.len(), "rows": shell.timeline.read(cx).row_count(),
                "chars": items.iter().map(|item| if let Of::Reply { text, .. } = &item.kind { text.len() } else { 0 }).sum::<usize>(),
                "details": content.map(|content| format!("{:?}", crate::model::Details { recent_messages: vec![], ..content.details.clone() })), "sending": content.map(|content| content.sending.len()), "last": last,
                "first": items.first().map(text), "all": items.iter().map(|item| format!("{:?}", item.kind).chars().take(60).collect::<String>()).collect::<Vec<_>>(), "selected": shell.timeline.read(cx).selected_text(), "draft": shell.composer.read(cx).input.read(cx).draft.value(), "files": model.files.len(), "attached": shell.composer.read(cx).attachments.read(cx).saved().filter(|(thread, _)| **thread == shell.thread).flat_map(|(_, files)| files).filter_map(|file| file["name"].as_str().map(str::to_owned)).collect::<Vec<_>>(),
                "archived": model.archived.as_ref().map(Vec::len), "top": shell.timeline.read(cx).describe_top(), "side": side(shell, window, cx),
            }));
        }
        "act" => {
            let key = shell.thread.clone();
            shell.live.update(cx, |live, cx| match rest {
                "archive" => live.act(vec![(key, vec![Act::Archive])], "archive thread", |_, _| {}, cx),
                "unarchive" => live.unarchive(key, cx),
                "settle" => live.act(vec![(key, vec![Act::Settle])], "settle thread", |_, _| {}, cx),
                "unsettle" => live.act(vec![(key, vec![Act::Unsettle(None)])], "un-settle thread", |_, _| {}, cx),
                "stop" => live.stop(&key, cx),
                "queue" => live.send(key, "queued words".into(), vec![], crate::composer::Mode::Queue, cx),
                "steer" => live.send(key, "steered words".into(), vec![], crate::composer::Mode::Steer, cx),
                _ => say("unknown", 0),
            });
        }
        "clip" => say("clip", json!(cx.read_from_clipboard().and_then(|item| item.text()))),
        "list" => say("list", shell.sidebar.read(cx).describe()),
        "rebuild" => {
            let took = shell.sidebar.update(cx, |sidebar, cx| sidebar.time_rebuild(cx));
            say("rebuild", took);
        }
        // From one point to another, in steps, as fast as frames come. "hold" does not let go.
        "drag" => {
            let mut parts = rest.split(' ').map(|part| px(part.parse().unwrap_or(0.)));
            let mut place = || point(parts.next().unwrap_or_default(), parts.next().unwrap_or_default());
            drag(place(), place(), 0, rest.ends_with("hold"), window, cx);
        }
        "click" | "double-click" | "menu" | "ctrl-click" | "shift-click" | "hover" => {
            let mut parts = rest.split(' ').map(|part| px(part.parse().unwrap_or(0.)));
            let position = point(parts.next().unwrap_or_default(), parts.next().unwrap_or_default());
            let button = if command == "menu" { MouseButton::Right } else { MouseButton::Left };
            let modifiers = Modifiers { control: command == "ctrl-click", shift: command == "shift-click", ..Default::default() };
            let only_moves = command == "hover";
            let clicks = if command == "double-click" { 2 } else { 1 };
            window.defer(cx, move |window, cx| {
                window.dispatch_event(PlatformInput::MouseMove(MouseMoveEvent { position, pressed_button: None, modifiers }), cx);
                if only_moves {
                    return;
                }
                window.on_next_frame(move |window, cx| {
                    for click_count in 1..=clicks {
                        window.dispatch_event(PlatformInput::MouseDown(MouseDownEvent { button, position, modifiers, click_count, first_mouse: false }), cx);
                        window.dispatch_event(PlatformInput::MouseUp(MouseUpEvent { button, position, modifiers, click_count }), cx);
                    }
                });
            });
        }
        // At a point: x, y and how far.
        "wheel-at" => {
            let at: Vec<Pixels> = rest.split(' ').map(|part| px(part.parse().unwrap_or(0.))).collect();
            let [x, y, by_x, by_y] = at[..] else { return };
            window.defer(cx, move |window, cx| {
                window.dispatch_event(PlatformInput::Scroll(ScrollEvent { position: point(x, y), delta: ScrollDelta::Pixels(point(by_x, by_y)), ..Default::default() }), cx);
            });
        }
        "wheel" => {
            let position = shell.timeline.read(cx).center();
            let delta = ScrollDelta::Pixels(point(px(0.), px(rest.parse().unwrap_or(0.))));
            window.defer(cx, move |window, cx| {
                window.dispatch_event(PlatformInput::Scroll(ScrollEvent { position, delta, ..Default::default() }), cx);
            });
        }
        "layout" => {
            let tabs = shell.panel.read(cx).tabs();
            say("layout", json!({
                "sidebar": shell.sidebar_visible(window),
                "panel": tabs.active().filter(|_| tabs.is_open && !tabs.maximized).map(|tab| &tab.id),
            }));
        }
        "term" => {
            let (rest, view) = (rest.to_owned(), shell.terminals.clone());
            window.defer(cx, move |window, cx| say("term", crate::terminal::bench::run(&rest, &view, window, cx)));
        }
        "theme" => theme::set_mode(if rest == "dark" { ThemeMode::Dark } else { ThemeMode::Light }, cx),
        // Whether the window is active, or a headless stand-in for its activation.
        "active" => match rest.trim() {
            "on" | "off" => {
                let active = rest.trim() == "on";
                shell.live.update(cx, |live, _| {
                    live.set_main_active(active);
                    if active { live.wake(rs3_core::net::Wake::Foreground); }
                });
                say("active", json!({ "window": window.is_window_active(), "simulated": active }));
            }
            _ => say("active", json!({ "window": window.is_window_active() })),
        },
        "quit" => cx.defer(crate::desktop::quit),
        // Any action by its name, such as `desktop::OpenForwards`.
        "do" => match cx.build_action(rest, None) {
            Ok(action) => window.dispatch_action(action, cx),
            Err(_) => say("unknown", 0),
        },
        "send" => shell.composer.update(cx, |composer, cx| {
            composer.typed(&rest.replace("\\n", "\n"), window, cx);
            composer.send(false, window, cx);
        }),
        // As a quote or `/side` starts one.
        "side-draft" | "side-send" => {
            use crate::live::SideStart;
            let start = if command == "side-send" { SideStart::Message { text: rest.into(), files: vec![] } } else { SideStart::Draft(rest.into()) };
            let (thread, origin) = (shell.thread.clone(), window.window_handle());
            shell.live.update(cx, |live, cx| live.start_side_chat(origin, &thread, start, cx));
        }
        "type" => shell.composer.update(cx, |composer, cx| composer.typed(rest, window, cx)),
        "attach" => shell.composer.read(cx).attachments.clone().update(cx, |attachments, cx| attachments.add_paths(vec![rest.into()], cx)),
        "focus" => window.focus(&shell.timeline.read(cx).focus.clone(), cx),
        "key" => {
            let key = Keystroke::parse(rest.to_owned().leak()).ok();
            if let Some(key) = key {
                // A button acts when its key comes up.
                window.defer(cx, move |window, cx| {
                    window.dispatch_keystroke(key.clone(), cx);
                    window.dispatch_event(PlatformInput::KeyUp(KeyUpEvent { keystroke: key }), cx);
                });
            }
        }
        "file" => { let files = shell.files.clone(); let path = rest.to_owned(); window.defer(cx, move |window, cx| files.update(cx, |files, cx| files.open(&path, None, false, window, cx))); }
        "item" => {
            let (files, key) = (shell.files.clone(), shell.thread.clone());
            let (thread, item) = (crate::model::split(&key).1.to_owned(), rest.to_owned());
            window.defer(cx, move |window, cx| crate::files::Files::open_item(&files, &key, &thread, &item, window, cx));
        }
        // Text for whatever has the focus.
        "text" => {
            for typed in rest.chars() {
                let keystroke = Keystroke { key: typed.to_lowercase().to_string(), key_char: Some(typed.to_string()), ..Default::default() };
                window.defer(cx, move |window, cx| { window.dispatch_keystroke(keystroke, cx); });
            }
        }
        "copy" => cx.write_to_clipboard(ClipboardItem::new_string(rest.into())),
        "resize" => {
            let mut parts = rest.split(' ').map(|part| px(part.parse().unwrap_or(600.)));
            window.resize(size(parts.next().unwrap_or(px(600.)), parts.next().unwrap_or(px(700.))));
        }
        "frame" => {
            let (whole, bounds) = (window.viewport_size(), window.window_bounds().get_bounds());
            say("frame", json!({ "width": f32::from(whole.width), "height": f32::from(whole.height), "saved": [f32::from(bounds.size.width), f32::from(bounds.size.height)], "maximized": window.is_maximized() }));
        }
        "size" => {
            let items: usize = shell.model.read(cx).items(&shell.thread).iter().map(|item| if let Of::Reply { text, .. } = &item.kind { text.len() } else { 0 }).sum();
            say("size", items);
        }
        "scroll" => {
            let mut parts = rest.split(' ').map(|part| part.parse::<f32>().unwrap_or(0.));
            let (step, count) = (parts.next().unwrap_or(40.), parts.next().unwrap_or(300.) as usize);
            frame(shell.timeline.clone(), step, count, Rc::new(RefCell::new((Instant::now(), Vec::new()))), window, cx);
        }
        _ => say("unknown", 0),
    }
}

/// What the panel's conversation shows, and whether shortcuts go there.
fn side(shell: &Shell, window: &Window, cx: &App) -> serde_json::Value {
    let Some(side) = crate::side::shown(cx).map(|side| side.read(cx).conversation()) else { return json!(null) };
    let model = shell.model.read(cx);
    let content = model.contents.get(&side.thread);
    json!({
        "thread": side.thread.as_ref(), "title": model.thread(&side.thread).map(|thread| thread.title.to_string()), "focused": crate::side::focused(window, cx).is_some(),
        "items": content.map(|content| content.items.len()), "last": content.and_then(|content| content.items.last()).map(|item| format!("{:?}", item.kind).chars().take(160).collect::<String>()),
        "details": content.map(|content| format!("{:?} run {:?} requests {}", content.details.sync, content.details.active_run, content.details.requests.approvals.len())),
        "draft": side.composer.read(cx).input.read(cx).draft.value(),
    })
}

/// Reports once the opened thread's messages are on screen.
fn settled(shell: Entity<Shell>, started: Instant, window: &mut Window) {
    window.on_next_frame(move |window, cx| {
        let view = shell.read(cx);
        let drawn = view.timeline.read(cx).has_drawn() && !view.model.read(cx).items(&view.thread).is_empty();
        if drawn || started.elapsed() > Duration::from_secs(20) {
            say("content", format!("{:.1}", started.elapsed().as_secs_f64() * 1000.));
        } else {
            window.refresh();
            settled(shell, started, window);
        }
    });
}

fn frame(timeline: Entity<crate::timeline::Timeline>, step: f32, left: usize, gaps: Rc<RefCell<(Instant, Vec<f64>)>>, window: &mut Window, cx: &mut App) {
    if left == 0 {
        say("scrolled", format!(r#"{{"gaps":{:?}}}"#, gaps.borrow().1));
        return;
    }
    timeline.update(cx, |timeline, cx| timeline.scroll(px(-step), cx));
    window.on_next_frame(move |window, cx| {
        {
            let mut gaps = gaps.borrow_mut();
            let now = Instant::now();
            let gap = (now - gaps.0).as_secs_f64() * 1000.;
            gaps.0 = now;
            gaps.1.push(gap);
        }
        frame(timeline, step, left - 1, gaps, window, cx);
    });
}

fn drag(from: Point<Pixels>, to: Point<Pixels>, step: u8, holds: bool, window: &mut Window, cx: &mut App) {
    const STEPS: u8 = 20;
    let position = from + (to - from) * (f32::from(step) / f32::from(STEPS));
    window.defer(cx, move |window, cx| {
        let (button, modifiers) = (MouseButton::Left, Modifiers::default());
        window.dispatch_event(PlatformInput::MouseMove(MouseMoveEvent { position, pressed_button: (step > 0).then_some(button), modifiers }), cx);
        if step == 0 {
            window.dispatch_event(PlatformInput::MouseDown(MouseDownEvent { button, position, modifiers, click_count: 1, first_mouse: false }), cx);
        }
        window.refresh();
        window.on_next_frame(move |window, cx| {
            if step < STEPS {
                drag(from, to, step + 1, holds, window, cx);
            } else if !holds {
                window.dispatch_event(PlatformInput::MouseUp(MouseUpEvent { button, position, modifiers, click_count: 1 }), cx);
            }
        });
    });
}
