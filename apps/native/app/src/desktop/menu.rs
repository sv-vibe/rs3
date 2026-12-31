//! The menus, in a bar inside the window that Alt or F10 shows.
use super::*;

use gpui_kit::component::{GlobalState, menu::AppMenuBar};

/// Types a shortcut, so that it means the same as from the keyboard wherever the focus is.
#[derive(Clone, PartialEq, Action)]
#[action(namespace = desktop, no_json)]
pub struct Type(pub &'static str);

actions!(menu_bar, [ToggleMenuBar, OpenMenu, NextMenu, PreviousMenu]);

pub fn init(cx: &mut App) {
    // The kit's bar answers these only while one of its menus is open.
    let bar = Some("AppMenuBar");
    cx.bind_keys([
        KeyBinding::new("f10", ToggleMenuBar, None),
        KeyBinding::new("escape", ToggleMenuBar, bar),
        KeyBinding::new("down", OpenMenu, bar),
        KeyBinding::new("right", NextMenu, bar),
        KeyBinding::new("left", PreviousMenu, bar),
    ]);
    refresh(cx);
}

pub fn refresh(cx: &mut App) {
    cx.set_menus(menus(crate::preferences::get(cx).thread_popout_windows_enabled));
    let owned = cx.get_menus().unwrap_or_default();
    GlobalState::global_mut(cx).set_app_menus(owned);
}

const MENUS: usize = 4;

fn menus(popouts: bool) -> [Menu; MENUS] {
    let file = [
        MenuItem::action("Open Folder…", OpenFolder),
        MenuItem::action("Settings…", OpenSettings),
        MenuItem::separator(),
        MenuItem::action("Environments…", OpenEnvironments),
        MenuItem::action("Add Environment…", ShowAddEnvironment),
        MenuItem::action("This Computer…", OpenComputer),
        MenuItem::action("Forwarded Ports…", OpenForwards),
        MenuItem::separator(),
        MenuItem::action(if cfg!(windows) { "Exit" } else { "Quit" }, Quit),
    ];
    let edit = [
        MenuItem::action("Undo", Type("ctrl-z")),
        MenuItem::action("Redo", Type("ctrl-shift-z")),
        MenuItem::separator(),
        MenuItem::action("Cut", Type("ctrl-x")),
        MenuItem::action("Copy", Type("ctrl-c")),
        MenuItem::action("Paste", Type("ctrl-v")),
        MenuItem::separator(),
        MenuItem::action("Select All", Type("ctrl-a")),
    ];
    let view = [
        MenuItem::action("Toggle Thread List", ToggleSidebar),
        MenuItem::action("Usage", OpenUsage),
        MenuItem::action("Machines", OpenMachines),
        MenuItem::separator(),
        MenuItem::action("Toggle Light or Dark Theme", ToggleTheme),
        MenuItem::action("Toggle Full Screen", ToggleFullScreen),
    ];
    let mut window = vec![MenuItem::action("Minimize", Minimize)];
    if popouts {
        window.push(MenuItem::action("Pop Out Thread into Window", PopOut));
    }
    [Menu::new("File").items(file), Menu::new("Edit").items(edit), Menu::new("View").items(view), Menu::new("Window").items(window)]
}

/// The bar inside a window. Hidden until asked for.
pub struct MenuBar {
    bar: Entity<AppMenuBar>,
    focus: FocusHandle,
    before: Option<FocusHandle>,
    shown: bool,
    _leaving: Option<Subscription>,
    /// Alt went down and nothing else has happened since.
    alt: bool,
}

impl MenuBar {
    pub fn new(cx: &mut Context<Self>) -> Self {
        Self { bar: AppMenuBar::new(cx), focus: cx.focus_handle(), before: None, shown: false, _leaving: None, alt: false }
    }

    pub fn toggle(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.shown = !self.shown;
        if self.shown {
            self.before = window.focused(cx);
            let focus = self.focus.clone();
            self._leaving = Some(cx.on_focus_out(&self.focus, window, |this, _, _, cx| {
                (this.shown, this.before, this._leaving) = (false, None, None);
                cx.notify();
            }));
            // Its first menu is there to focus only once it is drawn.
            cx.on_next_frame(window, move |_, window, cx| {
                focus.focus(window, cx);
                window.focus_next(cx);
            });
        } else {
            self._leaving = None;
            if let Some(before) = self.before.take() {
                before.focus(window, cx);
            }
        }
        cx.notify();
    }

    pub fn is_used(&self, window: &Window, cx: &App) -> bool {
        self.shown && self.focus.contains_focused(window, cx)
    }

    fn step(&self, count: usize, window: &mut Window, cx: &mut Context<Self>) {
        for _ in 0..count {
            window.focus_next(cx);
            if !self.focus.contains_focused(window, cx) {
                self.focus.focus(window, cx);
                window.focus_next(cx);
            }
        }
    }

    /// Follows the Alt key: pressed and released alone, it shows and hides the bar.
    pub fn modifiers(&mut self, event: &ModifiersChangedEvent, window: &mut Window, cx: &mut Context<Self>) {
        let only_alt = event.modifiers == Modifiers::alt();
        if self.alt && !event.modifiers.modified() {
            self.toggle(window, cx);
        }
        self.alt = only_alt;
    }

    pub fn other_input(&mut self) {
        self.alt = false;
    }
}

impl Render for MenuBar {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let bar = div().id("menu-bar").track_focus(&self.focus).w_full();
        if !self.shown {
            return bar;
        }
        bar.h(px(32.))
            .px_1()
            .border_b_1()
            .border_color(cx.theme().border)
            .child(self.bar.clone())
            .on_action(|_: &OpenMenu, window, cx| window.defer(cx, |window, cx| {
                // The button opens its menu when Enter comes up.
                let enter = Keystroke::parse("enter").unwrap();
                window.dispatch_keystroke(enter.clone(), cx);
                window.dispatch_event(PlatformInput::KeyUp(KeyUpEvent { keystroke: enter }), cx);
            }))
            .on_action(cx.listener(|this, _: &NextMenu, window, cx| this.step(1, window, cx)))
            .on_action(cx.listener(|this, _: &PreviousMenu, window, cx| this.step(MENUS - 1, window, cx)))
    }
}
