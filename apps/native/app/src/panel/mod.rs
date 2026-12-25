//! The panel beside the chat: tabs of any view, remembered for each thread. An area adds its views
//! with [`Panel::register`] and opens them with [`Panel::open`].
mod view;

use gpui_kit::{assets::IconName, component::Icon, *};
use rs3_core::{panel::{Panels, Surface, Tabs}, store::Store};
use std::{collections::HashMap, rc::Rc, sync::Arc, time::Duration};
pub use view::{beside, control, details_button, stands_beside, taken, terminal_button, toggle_button};

actions!(panel, [TogglePanel, MaximizePanel, NewTab, CloseTab, ReopenTab, Find]);

const DEFAULT_WIDTH: f32 = 540.;
const MIN_WIDTH: f32 = 360.;
const MAX_SHARE: f32 = 0.7;

/// A view that can be a tab.
pub trait TabView: Render + Focusable {
    fn title(&self, cx: &App) -> SharedString;
    fn icon(&self, cx: &App) -> Icon;
    /// Has work that is not saved yet, shown as a dot.
    fn is_pending(&self, _: &App) -> bool {
        false
    }
    /// The tab was opened again, perhaps with other data such as a line to show.
    fn show(&mut self, _: &Surface, _: &mut Window, _: &mut Context<Self>) where Self: Sized {}
    fn find(&mut self, _: &mut Window, _: &mut Context<Self>) where Self: Sized {}
    fn add_menu_items(&self, menu: component::menu::PopupMenu, _: &App) -> component::menu::PopupMenu {
        menu
    }
}

/// A [`TabView`] of any type.
pub trait AnyTab {
    fn view(&self) -> AnyView;
    fn focus_handle(&self, cx: &App) -> FocusHandle;
    fn title(&self, cx: &App) -> SharedString;
    fn icon(&self, cx: &App) -> Icon;
    fn is_pending(&self, cx: &App) -> bool;
    fn show(&self, surface: &Surface, window: &mut Window, cx: &mut App);
    fn find(&self, window: &mut Window, cx: &mut App);
    fn add_menu_items(&self, menu: component::menu::PopupMenu, cx: &App) -> component::menu::PopupMenu;
    /// Draws the panel again when what a tab shows of the view changes.
    fn on_change(&self, panel: WeakEntity<Panel>, cx: &mut App) -> Subscription;
}

impl<T: TabView> AnyTab for Entity<T> {
    fn view(&self) -> AnyView {
        self.clone().into()
    }
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.read(cx).focus_handle(cx)
    }
    fn title(&self, cx: &App) -> SharedString {
        self.read(cx).title(cx)
    }
    fn icon(&self, cx: &App) -> Icon {
        self.read(cx).icon(cx)
    }
    fn is_pending(&self, cx: &App) -> bool {
        self.read(cx).is_pending(cx)
    }
    fn show(&self, surface: &Surface, window: &mut Window, cx: &mut App) {
        self.update(cx, |this, cx| this.show(surface, window, cx));
    }
    fn find(&self, window: &mut Window, cx: &mut App) {
        self.update(cx, |this, cx| this.find(window, cx));
    }
    fn add_menu_items(&self, menu: component::menu::PopupMenu, cx: &App) -> component::menu::PopupMenu {
        self.read(cx).add_menu_items(menu, cx)
    }
    fn on_change(&self, panel: WeakEntity<Panel>, cx: &mut App) -> Subscription {
        let mut shown = None;
        cx.observe(self, move |view, cx| {
            let now = Some((view.title(cx), view.is_pending(cx)));
            if shown != now {
                shown = now;
                let _ = panel.update(cx, |_, cx| cx.notify());
            }
        })
    }
}

/// The thread a panel belongs to, as `<environment>/<thread>`.
pub type ThreadKey = SharedString;
type Build = Rc<dyn Fn(&ThreadKey, &Surface, &mut Window, &mut App) -> Rc<dyn AnyTab>>;

type Named = Option<(SharedString, Icon, Option<&'static str>)>;
type Names = Rc<dyn Fn(&ThreadKey, &Surface, &App) -> Named>;

/// A sort of tab.
#[derive(Clone)]
pub struct Kind {
    pub name: &'static str,
    pub label: &'static str,
    pub icon: IconName,
    /// The letter that opens one from the menu of new tabs. Without it the menu leaves it out.
    pub letter: Option<char>,
    /// Why there can be none for this thread now.
    pub refused: Rc<dyn Fn(&ThreadKey, &App) -> Option<SharedString>>,
    /// What the menu opens.
    pub new: Rc<dyn Fn(&ThreadKey, &mut App) -> Surface>,
    pub build: Build,
}

pub enum Event {
    /// Show this thread: a tab closed there comes back.
    OpenThread(ThreadKey),
    /// The panel went away while it had the focus, and what had it before is gone.
    LostFocus,
    /// The user closed this tab.
    Closed(Surface),
}

pub struct Panel {
    store: Option<Arc<Store>>,
    panels: Panels,
    kinds: Vec<Kind>,
    /// Titles, icons and states of tabs that need no view for them.
    pub names: Option<Names>,
    thread: ThreadKey,
    views: HashMap<String, (Rc<dyn AnyTab>, Subscription)>,
    width: f32,
    /// Tabs chosen with Shift, from the active one to this one.
    selected_to: Option<String>,
    /// The chosen row of the list of new tabs.
    highlight: Option<usize>,
    /// The list of new tabs is open over a tab.
    is_adding: bool,
    launcher: FocusHandle,
    strip: ScrollHandle,
    /// The tab the strip was last scrolled to.
    scrolled_to: String,
    /// What had the focus before the panel.
    origin: Option<WeakFocusHandle>,
    reveals: u64,
    save: Task<()>,
}

impl EventEmitter<Event> for Panel {}

pub fn init(cx: &mut App) {
    use crate::keys::{Command, add, commands::shell};
    let register = |id, title, action: Box<dyn Action>, cx: &mut App| {
        let command = Command::new(id, title, IconName::PanelRight, move |window, cx| window.dispatch_action(action.boxed_clone(), cx))
            .when(move |window, cx| shell(window, cx).is_some_and(|shell| {
                let shell = shell.read(cx);
                let panel = shell.panel.read(cx);
                !shell.thread.is_empty() && shell.modal.is_none() && match id {
                    "rightPanel.new" | "rightPanel.toggleMaximized" | "preview.find" => panel.is_open(),
                    "rightPanel.close" => panel.is_open() && panel.tabs().active().is_some(),
                    _ => true,
                }
            }));
        add(if id == "preview.find" { command.hidden() } else { command }, cx);
    };
    add(Command::new("workspace.details", "Toggle thread details", IconName::PanelRight, |window, cx| window.dispatch_action(Box::new(crate::app::ToggleDetails), cx))
        .when(|window, cx| shell(window, cx).is_some_and(|shell| !shell.read(cx).thread.is_empty() && shell.read(cx).modal.is_none())), cx);
    register("diff.toggle", "Toggle diff", Box::new(crate::diffs::ToggleDiff), cx);
    register("rightPanel.toggle", "Toggle right panel", Box::new(TogglePanel), cx);
    register("rightPanel.toggleMaximized", "Toggle maximized panel", Box::new(MaximizePanel), cx);
    register("rightPanel.new", "New panel tab", Box::new(NewTab), cx);
    register("rightPanel.close", "Close panel tab", Box::new(CloseTab), cx);
    register("view.reopenClosed", "Reopen closed tab", Box::new(ReopenTab), cx);
    register("preview.find", "Find in preview", Box::new(Find), cx);
}

impl Panel {
    pub fn new(store: Option<Arc<Store>>, cx: &mut Context<Self>) -> Self {
        let panels: Panels = store.as_ref().map(|store| store.local.get("panels")).unwrap_or_default();
        let width = store.as_ref().and_then(|store| store.local.get::<Option<f32>>("panelWidth")).unwrap_or(DEFAULT_WIDTH);
        Self {
            store,
            panels,
            kinds: vec![],
            names: None,
            thread: "".into(),
            views: HashMap::new(),
            width,
            selected_to: None,
            highlight: None,
            is_adding: false,
            launcher: cx.focus_handle(),
            strip: ScrollHandle::new(),
            scrolled_to: String::new(),
            origin: None,
            reveals: 0,
            save: Task::ready(()),
        }
    }

    pub fn register(&mut self, kind: Kind) {
        self.kinds.push(kind);
        self.kinds.sort_by_key(|kind| kind.letter.and_then(|letter| "TFDPLAS".find(letter)).unwrap_or(usize::MAX));
    }

    pub fn tabs(&self) -> Tabs {
        let mut tabs = self.panels.get(&self.thread);
        // A window of one thread shows no second conversation, and leaves its tab to the main window.
        if self.names.is_none() && tabs.surfaces.iter().any(|surface| surface.kind == "thread") {
            tabs.surfaces.retain(|surface| surface.kind != "thread");
            if tabs.active().is_none() {
                tabs.active_surface_id = tabs.surfaces.last().map(|surface| surface.id.clone());
            }
        }
        tabs
    }

    fn name(&self, surface: &Surface, cx: &App) -> Named {
        self.names.as_ref()?(&self.thread, surface, cx)
    }

    /// What the tabs of threads say, to notice when it changes.
    pub fn named(&self, cx: &App) -> Vec<(SharedString, Option<&'static str>)> {
        let Some(tabs) = self.panels.by_thread_key.get(self.thread.as_ref()).filter(|tabs| tabs.is_open) else { return vec![] };
        tabs.surfaces.iter().filter_map(|surface| self.name(surface, cx)).map(|(title, _, state)| (title, state)).collect()
    }

    pub fn thread(&self) -> &ThreadKey {
        &self.thread
    }

    pub fn is_open(&self) -> bool {
        self.panels.by_thread_key.get(self.thread.as_ref()).is_some_and(|tabs| tabs.is_open)
    }

    pub fn is_maximized(&self) -> bool {
        self.panels.by_thread_key.get(self.thread.as_ref()).is_some_and(|tabs| tabs.is_open && tabs.maximized)
    }

    pub fn set_thread(&mut self, thread: ThreadKey, cx: &mut Context<Self>) {
        if self.thread == thread {
            return;
        }
        self.thread = thread;
        self.views.clear();
        self.selected_to = None;
        self.is_adding = false;
        self.origin = None;
        cx.notify();
    }

    /// A draft became a thread.
    pub fn started(&mut self, draft: &str, thread: &str, cx: &mut Context<Self>) {
        self.panels.rename(draft, thread);
        self.keep("panels", cx);
    }

    pub fn forget(&mut self, thread: &str, cx: &mut Context<Self>) {
        self.panels.forget(thread);
        // A side chat that is gone cannot be opened again.
        let id = crate::side::surface(thread).id;
        self.panels.closed.retain(|(_, surface)| surface.id != id);
        self.keep("panels", cx);
        cx.notify();
    }

    /// Opens a tab, or shows the one with the same id.
    pub fn open(&mut self, surface: Surface, window: &mut Window, cx: &mut Context<Self>) {
        // One that is still being made opens by itself.
        if surface.id.is_empty() {
            self.is_adding = false;
            return cx.notify();
        }
        self.change(window, cx, |panels, thread| panels.change(thread, |tabs| tabs.open(surface)));
        self.focus_active(window, cx);
    }

    /// Opens a tab beside a thread that may not be the one shown.
    pub fn open_for(&mut self, thread: &str, surface: Surface, window: &mut Window, cx: &mut Context<Self>) {
        if thread == self.thread.as_ref() {
            return self.open(surface, window, cx);
        }
        self.panels.change(thread, |tabs| tabs.open(surface));
        self.keep("panels", cx);
    }

    /// Takes a tab away that does not come back.
    pub fn drop_tab(&mut self, thread: &str, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.change(window, cx, |panels, _| {
            panels.change(thread, |tabs| tabs.close(&[id.to_owned()]));
            panels.closed.retain(|(owner, surface)| owner != thread || surface.id != id);
        });
    }

    /// Opens a file of the thread's folder. A preview gives way to the next one.
    pub fn open_file(&mut self, path: &str, line: Option<u64>, preview: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.reveals += 1;
        let request = self.reveals;
        self.change(window, cx, |panels, thread| panels.change(thread, |tabs| tabs.open_file(path, line, request, preview)));
        if let Some(surface) = self.tabs().active()
            && let Some((view, _)) = self.views.get(&surface.id)
        {
            view.clone().show(surface, window, cx);
        }
        if !preview { self.focus_active(window, cx); }
    }

    pub fn keep_file(&mut self, path: &str, cx: &mut Context<Self>) {
        self.panels.change(&self.thread, |tabs| tabs.keep_file(path));
        self.keep("panels", cx);
        cx.notify();
    }

    pub fn activate(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.change(window, cx, |panels, thread| panels.change(thread, |tabs| tabs.activate(id)));
        self.focus_active(window, cx);
    }

    pub fn close(&mut self, window: &mut Window, cx: &mut Context<Self>, change: impl FnOnce(&mut Tabs)) {
        let before = self.tabs().surfaces;
        self.change(window, cx, |panels, thread| panels.close(thread, change));
        let after = self.tabs().surfaces;
        before.into_iter().filter(|surface| !after.iter().any(|other| other.id == surface.id)).for_each(|surface| cx.emit(Event::Closed(surface)));
    }

    pub fn toggle(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.change(window, cx, |panels, thread| panels.change(thread, |tabs| tabs.is_open = !tabs.is_open));
        if self.is_open() {
            self.focus_active(window, cx);
        }
    }

    pub fn maximize(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.change(window, cx, |panels, thread| panels.change(thread, |tabs| if tabs.is_open { tabs.maximized = !tabs.maximized }));
    }

    /// Closes the chosen tabs, or the active one. False when there is none.
    fn close_active(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let tabs = self.tabs();
        let Some(active) = tabs.active().filter(|_| tabs.is_open).map(|surface| surface.id.clone()) else { return false };
        let ids = self.selection(&tabs);
        self.close(window, cx, |tabs| tabs.close(if ids.is_empty() { std::slice::from_ref(&active) } else { &ids }));
        if self.tabs().active().is_some() {
            self.focus_active(window, cx);
        }
        true
    }

    /// Brings back the tab closed last.
    pub fn reopen(&mut self, exists: impl Fn(&str) -> bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some((thread, surface)) = self.panels.reopen(exists) else { return };
        if thread != self.thread.as_ref() {
            cx.emit(Event::OpenThread(thread.clone().into()));
        }
        self.panels.change(&thread, |tabs| tabs.open(surface));
        self.drop_views(&self.tabs());
        self.keep("panels", cx);
        cx.notify();
        if thread == self.thread.as_ref() {
            self.focus_active(window, cx);
        }
    }

    pub fn move_tabs(&mut self, id: &str, target: &str, cx: &mut Context<Self>) {
        let tabs = self.tabs();
        let ids = Some(self.selection(&tabs)).filter(|ids| ids.iter().any(|other| other == id)).unwrap_or_else(|| vec![id.to_owned()]);
        self.panels.change(&self.thread, |tabs| tabs.move_to(&ids, target));
        self.keep("panels", cx);
        cx.notify();
    }

    fn selection(&self, tabs: &Tabs) -> Vec<String> {
        let at = |id: Option<&str>| tabs.surfaces.iter().position(|surface| Some(surface.id.as_str()) == id);
        let (Some(from), Some(to)) = (at(tabs.active_surface_id.as_deref()), at(self.selected_to.as_deref())) else { return vec![] };
        tabs.surfaces[from.min(to)..=from.max(to)].iter().map(|surface| surface.id.clone()).collect()
    }

    /// Applies a change by the user and moves the focus out of what is gone.
    fn change(&mut self, window: &mut Window, cx: &mut Context<Self>, change: impl FnOnce(&mut Panels, &str)) {
        let had_focus = self.has_focus(window, cx);
        let was_open = self.is_open();
        if !had_focus && let Some(focused) = window.focused(cx) {
            self.origin = Some(focused.downgrade());
        }
        change(&mut self.panels, &self.thread);
        self.selected_to = None;
        self.is_adding = false;
        let tabs = self.tabs();
        self.drop_views(&tabs);
        if was_open && !tabs.is_open && had_focus {
            match self.origin.take().and_then(|origin| origin.upgrade()) {
                Some(origin) => origin.focus(window, cx),
                None => cx.emit(Event::LostFocus),
            }
        }
        self.keep("panels", cx);
        cx.notify();
    }

    /// A conversation costs too much to keep behind another tab.
    fn drop_views(&mut self, tabs: &Tabs) {
        let active = tabs.active().filter(|_| tabs.is_open).map(|surface| surface.id.as_str());
        self.views.retain(|id, _| tabs.surfaces.iter().any(|surface| surface.id == *id && (surface.kind != "thread" || active == Some(id))));
    }

    fn has_focus(&self, window: &Window, cx: &App) -> bool {
        self.launcher.contains_focused(window, cx) || self.views.values().any(|(view, _)| view.focus_handle(cx).contains_focused(window, cx))
    }

    /// The view exists only once it is drawn, so the focus follows then.
    fn focus_active(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        cx.on_next_frame(window, |this, window, cx| {
            let tabs = this.tabs();
            match tabs.active().filter(|_| tabs.is_open) {
                Some(surface) => {
                    let surface = surface.clone();
                    if let Some(view) = this.view(&surface, window, cx) {
                        view.focus_handle(cx).focus(window, cx);
                    }
                }
                None => this.launcher.focus(window, cx),
            }
            cx.notify();
        });
        cx.notify();
    }

    fn view(&mut self, surface: &Surface, window: &mut Window, cx: &mut Context<Self>) -> Option<Rc<dyn AnyTab>> {
        if let Some((view, _)) = self.views.get(&surface.id) {
            return Some(view.clone());
        }
        let build = self.kinds.iter().find(|kind| kind.name == surface.kind)?.build.clone();
        let view = build(&self.thread, surface, window, cx);
        // Its title, icon or dot may change with it.
        let changes = view.on_change(cx.entity().downgrade(), cx);
        self.views.insert(surface.id.clone(), (view.clone(), changes));
        Some(view)
    }

    fn set_width(&mut self, width: Pixels, window: &Window, cx: &mut Context<Self>) {
        self.width = f32::from(width).min(f32::from(crate::titlebar::room(window).width) * MAX_SHARE).max(MIN_WIDTH);
        self.set_local("panelWidth", &self.width);
        self.keep("panelWidth", cx);
        cx.notify();
    }

    fn set_local(&self, name: &str, value: &impl serde::Serialize) {
        if let Some(store) = &self.store {
            store.local.set(name, value);
        }
    }

    /// Writes after a pause: dragging a border changes its width many times a second.
    fn keep(&mut self, name: &'static str, cx: &mut Context<Self>) {
        let Some(store) = self.store.clone() else { return };
        self.set_local("panels", &self.panels);
        self.save = cx.background_spawn({
            let pause = cx.background_executor().timer(Duration::from_millis(300));
            async move {
                pause.await;
                for name in [name, "panels", "panelWidth"] {
                    if let Err(error) = store.local.save(name) {
                        eprintln!("the panel was not saved: {error}");
                    }
                }
            }
        });
    }
}
