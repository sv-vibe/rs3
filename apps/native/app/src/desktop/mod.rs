//! What makes the app a desktop app: its own server, SSH, links, menus, windows and folders.
mod add;
mod computer;
mod forwards;
mod links;
mod menu;
mod prompt;
mod recovery;
mod windows;

use crate::live::Notice;
use crate::app::Shell;
use gpui_kit::{
    component::{ActiveTheme as _, h_flex, v_flex},
    *,
};
use rs3_core::host::instance::Instance;
use std::{cell::Cell, path::PathBuf, time::Duration};

pub use add::AddEnvironment;
pub use computer::{is_local, open as open_computer};
pub use forwards::open as open_forwards;
pub use links::{claim, open as open_links};
pub use menu::{MenuBar, refresh};
use menu::ToggleMenuBar;
pub use prompt::ask;
pub use recovery::{details, panel};
pub use windows::{with_main, with_thread, shell, owner, composer, attachments, composers, save_main, bring_back, pop_out, register, show};

actions!(desktop, [OpenSettings, OpenEnvironments, OpenUsage, OpenMachines, ShowAddEnvironment, OpenComputer, OpenForwards, OpenFolder, ToggleSidebar, ToggleTheme, PopOut, ToggleFullScreen, Minimize, Quit]);

pub fn init(instance: Option<Instance>, cx: &mut App) {
    windows::init(cx);
    menu::init(cx);
    links::init(instance, cx);
    cx.bind_keys([KeyBinding::new("f11", ToggleFullScreen, None)]);
    cx.on_action(|_: &Quit, cx| quit(cx));
    answer_everywhere(cx);
    // The servers have to end first.
    cx.set_quit_mode(QuitMode::Explicit);
    cx.on_window_closed(|cx, _| {
        if cx.windows().is_empty() {
            quit(cx);
        }
    })
    .detach();
}

/// Brings the window to the front.
#[cfg(not(windows))]
pub fn raise(window: &mut Window, _: &mut App) {
    window.activate_window();
}

/// Brings the window to the front. `activate_window` fakes a press of Alt for that, which also shows
/// the menu bar, so it is only for when Windows refuses.
#[cfg(windows)]
pub fn raise(window: &mut Window, cx: &mut App) {
    use ::windows::Win32::{Foundation::HWND, UI::WindowsAndMessaging::{IsIconic, SW_RESTORE, SetForegroundWindow, ShowWindow}};
    use raw_window_handle::RawWindowHandle;
    let Ok(RawWindowHandle::Win32(raw)) = raw_window_handle::HasWindowHandle::window_handle(window).map(|handle| handle.as_raw()) else { return };
    let (handle, raw) = (window.window_handle(), raw.hwnd.get());
    // Windows calls into the window at once, which needs the app to itself.
    cx.spawn(async move |cx| {
        let hwnd = HWND(raw as _);
        // SAFETY: a window that is gone by now makes these calls fail.
        let is_raised = unsafe {
            if IsIconic(hwnd).as_bool() {
                let _ = ShowWindow(hwnd, SW_RESTORE);
            }
            SetForegroundWindow(hwnd).as_bool()
        };
        if !is_raised {
            let _ = handle.update(cx, |_, window, _| window.activate_window());
        }
    })
    .detach();
}

/// Stops what the app started, then ends it.
pub fn quit(cx: &mut App) {
    thread_local!(static QUITS: Cell<bool> = const { Cell::new(false) });
    if QUITS.replace(true) {
        return;
    }
    save_main(cx);
    let live = windows::live(cx);
    let documents = live.as_ref().map(|live| live.read(cx).documents.clone());
    let stopping = live.as_ref().and_then(|live| live.read(cx).shut_down());
    // A window that does not answer would look broken.
    for window in cx.windows() {
        let _ = window.update(cx, |_, window, _| window.remove_window());
    }
    let recovery = documents.map(|documents| documents.update(cx, |documents, _| documents.drain()));
    cx.spawn(async move |cx| {
        if let Some(recovery) = recovery { recovery.await; }
        if let Some(stopping) = stopping {
            stopping.await;
        }
        // Its runtime runs the stop, and would end with the last window.
        drop(live);
        cx.update(|cx| cx.quit());
    })
    .detach();
}

/// What each action does in a window.
macro_rules! for_each_action {
    ($each:ident) => {
        $each!(OpenSettings, |this, window, cx| this.open_settings(window, cx));
        $each!(OpenEnvironments, |this, window, cx| this.show_settings(crate::settings::Page::Environments, window, cx));
        $each!(OpenUsage, |this, window, cx| this.toggle_usage(window, cx));
        $each!(OpenMachines, |this, window, cx| this.toggle_machines(window, cx));
        $each!(ShowAddEnvironment, |this, window, cx| this.add_environment(window, cx));
        $each!(OpenComputer, |this, window, cx| computer::open(&this.live, window, cx));
        $each!(OpenForwards, |this, window, cx| forwards::open(&this.live, None, window, cx));
        $each!(OpenFolder, |this, window, cx| open_folder(this, window, cx));
        $each!(ToggleSidebar, |this, window, cx| this.toggle_sidebar(window, cx));
        $each!(ToggleTheme, |this, _window, cx| this.toggle_theme(cx));
        $each!(PopOut, |this, window, cx| windows::pop_out(&this.live, this.conversation(window, cx).thread, window, cx));
        $each!(ToggleFullScreen, |_this, window, _cx| window.toggle_fullscreen());
        $each!(Minimize, |_this, window, _cx| window.minimize_window());
    };
}

/// Adds the actions a window answers.
pub fn actions(mut root: Div, cx: &mut Context<Shell>) -> Div {
    macro_rules! answer {
        ($action:ident, |$this:ident, $window:ident, $cx:ident| $work:expr) => {
            root = root.on_action(cx.listener(|this, _: &$action, window, cx| chosen(this, window, cx, |$this, $window, $cx| $work)));
        };
    }
    for_each_action!(answer);
    root.on_action(cx.listener(|this, menu::Type(keys): &menu::Type, window, cx| {
        let Ok(key) = Keystroke::parse(keys) else { return };
        chosen(this, window, cx, |_, window, cx| window.defer(cx, move |window, cx| _ = window.dispatch_keystroke(key, cx)));
    }))
    .on_action(cx.listener(|this, _: &ToggleMenuBar, window, cx| this.menu_bar.update(cx, |bar, cx| bar.toggle(window, cx))))
}

/// Does what the user chose where they were before they went to the menu bar.
fn chosen(shell: &mut Shell, window: &mut Window, cx: &mut Context<Shell>, work: impl FnOnce(&mut Shell, &mut Window, &mut Context<Shell>) + 'static) {
    if !shell.menu_bar.read(cx).is_used(window, cx) {
        return work(shell, window, cx);
    }
    // The menu still takes the focus back when it closes.
    cx.on_next_frame(window, |shell, window, cx| {
        shell.menu_bar.update(cx, |bar, cx| bar.toggle(window, cx));
        work(shell, window, cx);
    });
}

/// When no element has focus, dispatch menu actions to the window active at invocation.
fn answer_everywhere(cx: &mut App) {
    macro_rules! answer {
        ($action:ident, |$this:ident, $window:ident, $cx:ident| $work:expr) => {
            cx.on_action(|_: &$action, cx| {
                let Some(handle) = cx.active_window() else { return };
                cx.defer(move |cx| {
                    let _ = handle.update(cx, |_, $window, cx| {
                        if let Some(view) = shell($window, cx) {
                            view.update(cx, |$this, $cx| $work);
                        }
                    });
                });
            });
        };
    }
    for_each_action!(answer);
    answer!(ToggleMenuBar, |this, window, cx| this.menu_bar.update(cx, |bar, cx| bar.toggle(window, cx)));
}

/// Lets the user pick a folder of this computer and adds it as a project.
fn open_folder(shell: &Shell, window: &mut Window, cx: &mut Context<Shell>) {
    let picked = cx.prompt_for_paths(PathPromptOptions { files: false, directories: true, multiple: false, prompt: Some("Open Folder".into()) });
    let live = shell.live.clone();
    cx.spawn_in(window, async move |_, cx| {
        let picked = picked.await;
        let _ = live.update(cx, |live, cx| match picked {
            Ok(Ok(Some(paths))) => paths.into_iter().take(1).for_each(|folder| live.add_local_project(folder, cx)),
            Ok(Err(error)) => live.notify(Notice::error("Could not open the folder picker", error.to_string()), cx),
            _ => {}
        });
    })
    .detach();
}

/// Opens a file or folder of this computer with the program the system uses for it.
pub fn open_path(path: PathBuf, cx: &App) {
    cx.open_with_system(&path);
}

/// A setting with its control on the right.
fn row(title: &'static str, text: impl Into<SharedString>, control: impl IntoElement, cx: &App) -> Div {
    h_flex()
        .w_full()
        .gap_4()
        .py_3()
        .child(v_flex().flex_1().min_w_0().gap_1().child(div().text_sm().font_weight(FontWeight::MEDIUM).child(title)).child(div().text_xs().text_color(cx.theme().muted_foreground).child(text.into())))
        .child(div().flex_none().child(control))
}

fn copy_button(id: impl Into<ElementId>, label: &'static str, text: String) -> component::button::Button {
    component::button::Button::new(id).outline().label(label).on_click(move |_, _, cx| cx.write_to_clipboard(ClipboardItem::new_string(text.clone())))
}

const SECOND: Duration = Duration::from_secs(1);
