//! The main window, and threads in windows of their own.
use super::raise;
use crate::{app::Shell, live::Live};
use gpui_kit::*;
use std::collections::HashMap;

#[derive(Default)]
struct Windows {
    main: Option<(AnyWindowHandle, WeakEntity<Shell>)>,
    live: Option<WeakEntity<Live>>,
    popped: HashMap<SharedString, (AnyWindowHandle, Entity<Shell>)>,
}

impl Global for Windows {}

pub fn init(cx: &mut App) {
    cx.set_global(Windows::default());
}

/// Tells which window is the main one.
pub fn register(shell: &Entity<Shell>, window: &Window, cx: &mut App) {
    let live = shell.read(cx).live.downgrade();
    let windows = cx.global_mut::<Windows>();
    windows.main = Some((window.window_handle(), shell.downgrade()));
    windows.live = Some(live);
}

pub fn shell(window: &Window, cx: &App) -> Option<Entity<Shell>> {
    let windows = cx.try_global::<Windows>()?;
    let handle = window.window_handle();
    if let Some((_, shell)) = windows.main.as_ref().filter(|(main, _)| *main == handle) {
        return shell.upgrade();
    }
    windows.popped.values().find(|(other, _)| *other == handle).map(|(_, shell)| shell.clone())
}

pub fn live(cx: &App) -> Option<Entity<Live>> {
    cx.try_global::<Windows>()?.live.as_ref()?.upgrade()
}

pub fn with_main(cx: &mut App, work: impl FnOnce(&mut Shell, &mut Window, &mut Context<Shell>) + 'static) {
    let Some((window, shell)) = cx.global::<Windows>().main.clone() else { return };
    let _ = window.update(cx, |_, window, cx| shell.update(cx, |shell, cx| work(shell, window, cx)));
}

/// Moves a thread into a window of its own, or shows the one it has.
pub fn pop_out(source: &Entity<Live>, thread: SharedString, window: &mut Window, cx: &mut App) {
    if thread.is_empty() || crate::model::split(&thread).1.starts_with("new:") {
        return;
    }
    if show(&thread, cx) || !crate::preferences::get(cx).thread_popout_windows_enabled || source.read(cx).is_popped(&thread) {
        return;
    }
    source.update(cx, |live, cx| live.pop_out(thread.clone(), cx));
    let display = window.display(cx);
    let mut bounds = size(px(760.), px(720.));
    if let Some(display) = &display {
        // Leave room for a panel on small or scaled displays.
        let available = display.visible_bounds().size;
        bounds.width = bounds.width.min(available.width - px(48.));
        bounds.height = bounds.height.min(available.height - px(80.));
    }
    let options = WindowOptions {
        window_bounds: Some(WindowBounds::centered(display.map(|display| display.id()), bounds, cx)),
        window_min_size: Some(size(px(360.), px(400.))),
        app_id: Some(crate::APP_ID.into()),
        ..crate::titlebar::options()
    };
    let (live, key) = (source.clone(), thread.clone());
    let opening = gpui_kit::open_window(options, cx, move |window, cx| {
        let (closing, closed) = (live.clone(), key.clone());
        window.on_window_should_close(cx, move |_, cx| {
            let _ = returned(&closing, &closed, cx);
            true
        });
        cx.new(|cx| Shell::for_thread(live, key, window, cx))
    });
    let source = source.downgrade();
    window
        .spawn(cx, async move |cx| {
            let opened = opening.await;
            let _ = cx.update(|_, cx| match opened {
                Ok((handle, shell)) => {
                    if let Some(from) = composer(&thread, cx) {
                        let to = shell.read(cx).composer.clone();
                        from.update(cx, |from, cx| from.hand_over(&thread, &to, cx));
                    }
                    cx.global_mut::<Windows>().popped.insert(thread, (handle, shell));
                }
                Err(_) => drop(source.update(cx, |live, cx| live.pop_in(&thread, cx))),
            });
        })
        .detach();
}

fn main(cx: &App) -> Option<Entity<Shell>> {
    cx.try_global::<Windows>()?.main.as_ref()?.1.upgrade()
}

fn returned(live: &Entity<Live>, thread: &SharedString, cx: &mut App) -> Option<AnyWindowHandle> {
    let popped = cx.global_mut::<Windows>().popped.remove(thread);
    live.update(cx, |live, cx| live.pop_in(thread, cx));
    let ((window, shell), thread) = (popped?, thread.clone());
    // This may come from inside either window.
    cx.defer(move |cx| if let Some(to) = composer(&thread, cx) {
        let from = shell.read(cx).composer.clone();
        from.update(cx, |from, cx| from.hand_over(&thread, &to, cx));
    });
    Some(window)
}

pub fn with_thread(thread: &str, cx: &mut App, work: impl FnOnce(&mut Shell, &mut Window, &mut Context<Shell>)) {
    let Some((window, shell)) = cx.global::<Windows>().popped.get(thread).cloned() else { return };
    let _ = window.update(cx, |_, window, cx| shell.update(cx, |shell, cx| work(shell, window, cx)));
}

/// Brings a thread's own window to the front. False if it has none.
pub fn show(thread: &str, cx: &mut App) -> bool {
    let Some((window, _)) = cx.try_global::<Windows>().and_then(|windows| windows.popped.get(thread)).cloned() else { return false };
    window.update(cx, |_, window, cx| raise(window, cx)).is_ok()
}

/// Closes a thread's own window and shows it in the main one again.
pub fn bring_back(live: &Entity<Live>, thread: &SharedString, cx: &mut App) {
    if let Some(window) = returned(live, thread, cx) {
        cx.defer(move |cx| drop(window.update(cx, |_, window, _| window.remove_window())));
    }
}

pub fn composers(cx: &App) -> HashMap<SharedString, Entity<crate::composer::Composer>> {
    let Some(windows) = cx.try_global::<Windows>() else { return HashMap::new() };
    let beside = crate::side::shown(cx).map(|side| (side.read(cx).thread.clone(), side.read(cx).composer.clone()));
    beside.into_iter().chain(windows.popped.iter().map(|(key, (_, shell))| (key.clone(), shell.read(cx).composer.clone()))).collect()
}

pub fn save_main(cx: &mut App) {
    if let Some(shell) = main(cx) {
        shell.update(cx, |shell, cx| shell.save_drafts(cx));
    }
}

pub fn owner(thread: &str, cx: &App) -> Option<(AnyWindowHandle, Entity<Shell>)> {
    let windows = cx.try_global::<Windows>()?;
    windows.popped.get(thread).cloned().or_else(|| Some((windows.main.as_ref()?.0, main(cx)?)))
}

pub fn attachments(thread: &str, cx: &App) -> Option<Entity<crate::attachments::Attachments>> {
    Some(composer(thread, cx)?.read(cx).attachments.clone())
}

/// The message box that holds what is unsent of a thread.
pub fn composer(thread: &str, cx: &App) -> Option<Entity<crate::composer::Composer>> {
    let is_popped = cx.try_global::<Windows>()?.popped.contains_key(thread);
    crate::side::composer(thread, cx).filter(|_| !is_popped).or_else(|| Some(owner(thread, cx)?.1.read(cx).composer.clone()))
}
