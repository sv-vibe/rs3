//! Terminals of the server's machine, beside the thread they belong to.
#[cfg(feature = "bench")]
pub mod bench;
mod find;
mod keys;
mod paint;
mod reader;
mod session;
mod shapes;
mod store;
mod surface;
mod view;

use gpui_kit::*;
pub use store::{AddToChat, Terminals};
pub use view::{Event, View};
use surface::{CloseFind, Copy, FindInTerminal, JumpToLatest, Paste, SelectAll};

actions!(terminal, [Toggle, Split, SplitVertical, New, Close, Previous, Next, Rename, Restart, PageUp, PageDown, JumpToStart]);

use crate::keys::{self as registry, Command};
use gpui_kit::assets::IconName;

pub fn init(cx: &mut App) {
    paint::init(cx);
}

pub fn commands(cx: &mut App) {
    let drawer = |window: &Window, cx: &App| registry::commands::shell(window, cx).map(|shell| shell.read(cx).terminals.clone());
    let command = |id, title, icon, action: Box<dyn Action>| {
        Command::new(id, title, icon, move |window, cx| {
            // The palette can open over the composer while the drawer is visible.
            if id != "terminal.toggle" && let Some(view) = drawer(window, cx) {
                view.read(cx).focus_handle(cx).focus(window, cx);
            }
            window.dispatch_action(action.boxed_clone(), cx);
        })
            .when(move |window, cx| drawer(window, cx).is_some_and(|view| {
                let view = view.read(cx);
                if id == "terminal.toggle" {
                    return !view.thread.is_empty() && (view.is_open(cx) || view.may_look(cx));
                }
                view.is_open(cx) && match id {
                    "terminal.previous" | "terminal.next" => view.layout(cx).terminal_ids.len() > 1,
                    _ => view.store.read(cx).may_operate(&view.thread, cx),
                }
            }))
    };
    registry::add(command("terminal.toggle", "Toggle terminal drawer", IconName::PanelBottom, Box::new(Toggle)), cx);
    registry::add(command("terminal.split", "Split terminal horizontally", IconName::SquareSplitHorizontal, Box::new(Split)), cx);
    registry::add(command("terminal.splitVertical", "Split terminal vertically", IconName::SquareSplitVertical, Box::new(SplitVertical)), cx);
    registry::add(command("terminal.new", "New terminal", IconName::Plus, Box::new(New)), cx);
    registry::add(command("terminal.close", "Close terminal", IconName::Trash, Box::new(Close)), cx);
    registry::add(command("terminal.previous", "Previous terminal", IconName::ArrowLeft, Box::new(Previous)), cx);
    registry::add(command("terminal.next", "Next terminal", IconName::ArrowRight, Box::new(Next)), cx);

    let mut fixed = |id, label, keys, context, action: Box<dyn Action>| {
        let mut command = Command::new(id, label, IconName::SquareTerminal, move |window, cx| window.dispatch_action(action.boxed_clone(), cx)).fixed(keys).hidden();
        command.context = Some(context);
        command.repeats = matches!(id, "terminal.pageUp" | "terminal.pageDown");
        registry::add(command, cx);
    };
    fixed("terminal.find", "Find in terminal", "ctrl+shift+f", "Terminal", Box::new(FindInTerminal));
    fixed("terminal.selectAll", "Select all", "ctrl+shift+a", "Terminal", Box::new(SelectAll));
    fixed("terminal.copy", "Copy", "ctrl+shift+c", "Terminal", Box::new(Copy));
    fixed("terminal.copySelection", "Copy", "ctrl+c", "TerminalSelection", Box::new(Copy));
    fixed("terminal.copyInsert", "Copy", "ctrl+insert", "Terminal", Box::new(Copy));
    fixed("terminal.paste", "Paste", "ctrl+shift+v", "Terminal", Box::new(Paste));
    fixed("terminal.pasteInsert", "Paste", "shift+insert", "Terminal", Box::new(Paste));
    if cfg!(windows) {
        fixed("terminal.pasteWindows", "Paste", "ctrl+v", "Terminal", Box::new(Paste));
    }
    fixed("terminal.pageUp", "Scroll up", "shift+pageup", "TerminalHistory", Box::new(PageUp));
    fixed("terminal.pageDown", "Scroll down", "shift+pagedown", "TerminalHistory", Box::new(PageDown));
    fixed("terminal.start", "Jump to start", "ctrl+shift+home", "TerminalHistory", Box::new(JumpToStart));
    fixed("terminal.latest", "Jump to latest", "ctrl+shift+end", "TerminalHistory", Box::new(JumpToLatest));
    fixed("terminal.closeFind", "Close terminal search", "escape", "TerminalFind", Box::new(CloseFind));
}

/// A shortcut and a terminal program must never both receive the same keystroke.
pub fn send_key(event: &KeystrokeEvent, window: &mut Window, cx: &mut App) -> bool {
    if !event.context_stack.iter().any(|context| context.contains("Terminal")) {
        return false;
    }
    let Some(shell) = registry::commands::shell(window, cx) else { return false };
    let view = shell.read(cx).terminals.read(cx);
    let pane = view.panes.iter().find(|pane| pane.read(cx).focus.is_focused(window)).cloned();
    pane.is_some_and(|pane| pane.update(cx, |pane, cx| pane.key(event, window, cx)))
}

impl crate::panel::TabView for View {
    fn title(&self, cx: &App) -> SharedString { self.title(cx) }
    fn icon(&self, _: &App) -> gpui_kit::component::Icon { self.icon() }
}

pub fn register(panel: &Entity<crate::panel::Panel>, view: &Entity<View>, cx: &mut App) {
    use std::rc::Rc;
    let terminal = view.clone();
    let access = view.clone();
    panel.update(cx, |panel, _| panel.register(crate::panel::Kind {
        name: "terminal",
        label: "Terminal",
        letter: Some('T'),
        icon: IconName::SquareTerminal,
        refused: Rc::new(move |_, cx| (!access.read(cx).may_look(cx)).then(|| "Terminal access is unavailable.".into())),
        new: Rc::new(|_, _| rs3_core::panel::Surface::single("terminal")),
        build: Rc::new(move |_, _, _, _| Rc::new(terminal.clone())),
    }));
}
