//! The views of this folder and where the window puts them.
use super::{Bar, Details, Projects, Scripts, Setup, Workspace};
use crate::{app::{Shell}, live::Live};
use gpui_kit::{assets::IconName, *};

/// The panel tab that lists the thread's subagents.
struct Agents {
    details: Entity<Details>,
    focus: FocusHandle,
}

impl Focusable for Agents {
    fn focus_handle(&self, _: &App) -> FocusHandle { self.focus.clone() }
}

impl Render for Agents {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let list = self.details.update(cx, |details, cx| details.render_agents(cx));
        div().track_focus(&self.focus).size_full().child(list)
    }
}

impl crate::panel::TabView for Agents {
    fn title(&self, _: &App) -> SharedString { "Subagents".into() }
    fn icon(&self, _: &App) -> component::Icon { component::Icon::new(IconName::Bot) }
}

pub struct Surfaces {
    pub space: Entity<Workspace>,
    pub bar: Entity<Bar>,
    pub projects: Entity<Projects>,
    setup: Entity<Setup>,
    pub(crate) scripts: Entity<Scripts>,
    pub details: Entity<Details>,
    shows_details: bool,
}

impl Surfaces {
    pub fn new(live: Entity<Live>, panel: &Entity<crate::panel::Panel>, terminals: Entity<crate::terminal::Terminals>, _window: &mut Window, cx: &mut Context<Shell>) -> Self {
        let space = cx.new(|cx| Workspace::new(live, cx));
        let projects = cx.new(|cx| Projects::new(space.clone(), cx));
        let bar = cx.new(|cx| Bar::new(space.clone(), projects.clone(), cx));
        let scripts = cx.new(|cx| Scripts::new(space.clone(), terminals, cx));
        let this = Self {
            setup: cx.new(|cx| Setup::new(space.clone(), cx)),
            details: cx.new(|cx| Details::new(space.clone(), bar.clone(), scripts.clone(), cx)),
            bar,
            scripts,
            space,
            projects,
            shows_details: false,
        };
        let details = this.details.clone();
        use std::rc::Rc;
        panel.update(cx, |panel, _| panel.register(crate::panel::Kind {
            name: "subagents", label: "Subagents", icon: IconName::Bot, letter: Some('A'),
            refused: Rc::new(|_, _| None),
            new: Rc::new(|_, _| rs3_core::panel::Surface::single("subagents")),
            build: Rc::new(move |_, _, _, cx| {
                let details = details.clone();
                Rc::new(cx.new(|cx| {
                    cx.observe(&details, |_, _, cx| cx.notify()).detach();
                    Agents { details, focus: cx.focus_handle() }
                }))
            }),
        }));
        // The strips are drawn by the window.
        cx.observe(&this.bar, |_, _, cx| cx.notify()).detach();
        cx.observe(&this.scripts, |_, _, cx| cx.notify()).detach();
        this
    }

    pub fn open(&mut self, key: &SharedString, window: &mut Window, cx: &mut Context<Shell>) {
        self.space.update(cx, |space, cx| space.open(key, cx));
        self.bar.update(cx, |bar, cx| bar.open(key.clone(), window, cx));
        self.setup.update(cx, |setup, cx| setup.open(key.clone(), cx));
        self.scripts.update(cx, |scripts, cx| scripts.open(key.clone(), cx));
        self.details.update(cx, |details, cx| details.open(key.clone(), window, cx));
    }

    /// Follows the thread's details only while something shows them.
    pub fn visible(&mut self, shows: bool, cx: &mut App) {
        if self.shows_details != shows {
            self.shows_details = shows;
            self.details.update(cx, |details, cx| details.set_visible(shows, cx));
        }
    }

    pub fn shows_details(&self) -> bool {
        self.shows_details
    }

    pub fn project_settings(&self) -> impl Fn(&SharedString, &mut Window, &mut App) + 'static {
        let space = self.space.clone();
        move |project, window, cx| super::settings::open(space.clone(), project.clone(), window, cx)
    }

    /// What stands above the message box.
    pub fn render_strips(&self, cx: &mut Context<Shell>) -> Vec<AnyElement> {
        let runs = self.scripts.update(cx, |scripts, cx| scripts.render_runs(cx));
        std::iter::once(self.setup.clone().into_any_element()).chain(runs).collect()
    }

}
