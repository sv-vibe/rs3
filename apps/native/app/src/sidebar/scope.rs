//! What the list is limited to, and how it is arranged.
use super::{Event, Sidebar, icon};
use crate::theme::look;
use gpui_kit::{
    assets::IconName,
    component::{ActiveTheme as _, Icon, Disableable as _, button::{Button, ButtonVariants as _}, h_flex, input::{Input, InputEvent, InputState}, popover::Popover, v_flex},
    prelude::FluentBuilder as _,
    *,
};
use rs3_core::{state::list::{Grouping, ProjectOrder}, store::SidebarPreferences};
use std::collections::BTreeSet;

#[derive(Clone, PartialEq)]
enum Choice {
    Add,
    All,
    /// The key of a project group.
    Project(String),
}

pub struct Picker {
    sidebar: Entity<Sidebar>,
    input: Entity<InputState>,
    /// In the order they had when this opened, so that pinning moves none.
    choices: Vec<Choice>,
    at: usize,
    environments_open: bool,
    arranging: bool,
    scroll: ScrollHandle,
}

impl EventEmitter<DismissEvent> for Picker {}

impl Picker {
    fn new(sidebar: Entity<Sidebar>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let input = cx.new(|cx| InputState::new(window, cx).placeholder("Search projects..."));
        cx.subscribe(&input, |this, _, event, cx| {
            if matches!(event, InputEvent::Change) {
                this.at = 0;
                this.scroll.scroll_to_item(0);
                cx.notify();
            }
        })
        .detach();
        let view = sidebar.read(cx);
        let projects = view.groups.iter().filter(|group| !group.archived).map(|group| Choice::Project(group.key.clone()));
        let choices: Vec<Choice> = [Choice::Add, Choice::All].into_iter().chain(projects).collect();
        let chosen = view.prefs.projects.iter().next().map_or(Choice::All, |key| Choice::Project(key.clone()));
        let at = choices.iter().position(|choice| *choice == chosen).unwrap_or(1);
        let environments_open = !view.prefs.hidden_environments.is_empty();
        let scroll = ScrollHandle::new();
        scroll.scroll_to_item(at);
        Picker { sidebar, input, choices, at, environments_open, arranging: false, scroll }
    }

    fn shown(&self, cx: &App) -> Vec<Choice> {
        let typed = self.input.read(cx).value().trim().to_lowercase();
        if typed.is_empty() {
            return self.choices.clone();
        }
        let has = |key: &str| self.sidebar.read(cx).groups.iter().any(|group| group.key == key && group.label.to_lowercase().contains(&typed));
        self.choices.iter().filter(|choice| matches!(choice, Choice::Project(key) if has(key))).cloned().collect()
    }

    fn set(&self, change: impl FnOnce(&mut SidebarPreferences), cx: &mut Context<Self>) {
        self.sidebar.update(cx, |sidebar, cx| {
            sidebar.set_prefs(change, cx);
            cx.notify();
        });
        cx.notify();
    }

    fn choose(&mut self, choice: Choice, adds: bool, cx: &mut Context<Self>) {
        match choice {
            Choice::Add => self.sidebar.update(cx, |_, cx| cx.emit(Event::AddProject)),
            Choice::All => self.set(|prefs| prefs.projects.clear(), cx),
            Choice::Project(key) if adds => {
                return self.set(|prefs| if !prefs.projects.remove(&key) { prefs.projects.insert(key); }, cx);
            }
            Choice::Project(key) => self.set(|prefs| prefs.projects = [key].into(), cx),
        }
        cx.emit(DismissEvent);
    }

    fn open_settings(&self, key: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(project) = self.sidebar.read(cx).groups.iter().find(|group| group.key == key).and_then(|group| group.projects.first()).cloned() else { return };
        cx.emit(DismissEvent);
        let project = SharedString::from(project);
        window.defer(cx, move |window, cx| crate::palette::items::with_shell(window, cx, move |shell, window, cx| shell.work.project_settings()(&project, window, cx)));
    }

    fn on_key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let (key, modifiers) = (event.keystroke.key.as_str(), event.keystroke.modifiers);
        if key == "escape" {
            cx.emit(DismissEvent);
            return cx.stop_propagation();
        }
        if !self.input.focus_handle(cx).is_focused(window) {
            return;
        }
        let shown = self.shown(cx);
        if shown.is_empty() { return; }
        match key {
            "down" => self.at = (self.at + 1) % shown.len(),
            "up" => self.at = (self.at + shown.len() - 1) % shown.len(),
            "enter" => {
                let at = self.at.min(shown.len() - 1);
                self.choose(shown[at].clone(), modifiers.shift, cx);
                return cx.stop_propagation();
            }
            "f10" if modifiers.shift => match &shown[self.at.min(shown.len() - 1)] {
                Choice::Project(key) => self.open_settings(key, window, cx),
                _ => return,
            },
            _ => return,
        }
        self.scroll.scroll_to_item(self.at);
        cx.notify();
        cx.stop_propagation();
    }

    fn render_choice(&self, at: usize, choice: &Choice, cx: &mut Context<Self>) -> AnyElement {
        let colors = cx.theme().colors;
        let sidebar = self.sidebar.read(cx);
        let group = if let Choice::Project(key) = choice { sidebar.groups.iter().find(|group| group.key == *key) } else { None };
        let folder = |icon: IconName| Icon::new(icon).size_4().text_color(colors.muted_foreground).into_any_element();
        let (mark, label, is_chosen) = match (choice, group) {
            (Choice::Add, _) => (folder(IconName::FolderPlus), "Add project".into(), false),
            (Choice::All, _) => (folder(IconName::Folder), "All projects".into(), sidebar.prefs.projects.is_empty()),
            (Choice::Project(key), Some(group)) => (icon::render(&sidebar.mark(&sidebar.projects[group.members[0]]), px(16.), cx), SharedString::from(group.label.clone()), sidebar.prefs.projects.contains(key)),
            _ => return div().into_any_element(),
        };
        let badge = is_chosen.then(|| {
            div().absolute().right(px(-6.)).bottom(px(-6.)).size(px(16.)).rounded_full().bg(colors.popover).p(px(2.)).child(
                div().size(px(12.)).rounded_full().bg(colors.primary).flex().items_center().justify_center().child(Icon::new(IconName::Check).size(px(8.)).text_color(colors.primary_foreground)),
            )
        });
        let is_at = at == self.at;
        let pinned = group.is_some_and(|group| group.pinned);
        let pin = group.filter(|group| (is_at || pinned) && sidebar.may_pin(group, cx)).map(|group| {
            let (project, name) = (group.projects[0].clone(), if pinned { format!("Unpin {label}") } else { format!("Pin {label}") });
            let icon = if pinned && is_at { IconName::PinOff } else { IconName::Pin };
            let button = Button::new("pin").ghost().size(px(24.)).p_0().icon(Icon::new(icon).size(px(14.)).text_color(colors.muted_foreground)).accessibility_label(name.clone()).tooltip(name).tab_stop(false);
            button.on_click(cx.listener(move |this, _, _, cx| {
                cx.stop_propagation();
                this.sidebar.update(cx, |sidebar, cx| sidebar.toggle_project_pin(&project, cx));
            }))
        });
        let (picked, settled) = (choice.clone(), choice.clone());
        h_flex()
            .id(("choice", at))
            .role(Role::ListBoxOption)
            .aria_label(label.clone())
            .aria_selected(is_chosen)
            .w_full()
            .h(px(32.))
            .flex_none()
            .px_2()
            .gap_2()
            .rounded(px(4.))
            .cursor_pointer()
            .text_sm()
            .when(is_at, |row| row.bg(colors.foreground.opacity(0.09)))
            .on_hover(cx.listener(move |this, hovered: &bool, _, cx| {
                if *hovered && this.at != at {
                    this.at = at;
                    cx.notify();
                }
            }))
            .on_mouse_down(MouseButton::Right, cx.listener(move |this, _, window, cx| if let Choice::Project(key) = &settled { this.open_settings(key, window, cx) }))
            .on_click(cx.listener(move |this, event: &ClickEvent, _, cx| this.choose(picked.clone(), event.modifiers().shift, cx)))
            .child(div().relative().flex_none().child(mark).children(badge))
            .child(div().flex_1().min_w_0().truncate().child(label))
            .children(pin)
            .into_any_element()
    }

    /// Opens and closes a part below the projects.
    fn heading(id: &'static str, icon: IconName, label: SharedString, is_open: bool, cx: &App) -> Button {
        let muted = cx.theme().muted_foreground;
        let chevron = Icon::new(if is_open { IconName::ChevronUp } else { IconName::ChevronDown }).size(px(14.)).text_color(muted);
        Button::new(id).ghost().w_full().h(px(28.)).px_2().rounded(px(4.)).accessibility_label(label.clone()).aria_expanded(is_open).child(
            h_flex().w_full().gap_2().text_sm().child(Icon::new(icon).size_4().text_color(muted)).child(div().flex_1().min_w_0().truncate().child(label)).child(chevron),
        )
    }

    fn option(id: impl Into<ElementId>, label: impl Into<SharedString>, is_on: bool, cx: &App) -> Button {
        let label = label.into();
        let check = div().flex_none().size_4().rounded(px(4.)).border_1().border_color(if is_on { cx.theme().primary } else { cx.theme().input }).when(is_on, |check| {
            check.bg(cx.theme().primary).flex().items_center().justify_center().child(Icon::new(IconName::Check).size(px(12.)).text_color(cx.theme().primary_foreground))
        });
        Button::new(id).ghost().w_full().h(px(28.)).px_2().rounded(px(4.)).accessibility_label(label.clone()).toggled(is_on).child(h_flex().w_full().gap_2().text_sm().child(check).child(div().flex_1().min_w_0().truncate().child(label)))
    }

    fn render_environments(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let sidebar = self.sidebar.read(cx);
        let hidden = sidebar.prefs.hidden_environments.clone();
        let model = sidebar.model.read(cx);
        let all: Vec<(SharedString, SharedString)> = model.environments.iter().map(|known| (known.id.clone(), model.name(known))).collect();
        if all.len() < 2 && hidden.is_empty() {
            return None;
        }
        let shown: Vec<&SharedString> = all.iter().filter(|(id, _)| !hidden.contains(id.as_ref())).map(|(_, name)| name).collect();
        let label = match &shown[..] {
            [] => "No environments".into(),
            _ if shown.len() == all.len() => "All environments".into(),
            [only] => (*only).clone(),
            several => format!("{} environments", several.len()).into(),
        };
        let heading = Self::heading("environments", IconName::Server, label, self.environments_open, cx).on_click(cx.listener(|this, _, _, cx| {
            this.environments_open ^= true;
            cx.notify();
        }));
        let ids: BTreeSet<String> = all.iter().map(|(id, _)| id.to_string()).collect();
        let is_whole = shown.len() == all.len();
        let options = self.environments_open.then(|| {
            let every = Self::option("every-environment", "All environments", is_whole, cx).on_click(cx.listener(move |this, _, _, cx| {
                let hidden = if is_whole { ids.clone() } else { BTreeSet::new() };
                this.set(|prefs| prefs.hidden_environments = hidden, cx);
            }));
            let each = all.into_iter().enumerate().map(|(at, (id, name))| {
                Self::option(("environment", at), name, !hidden.contains(id.as_ref()), cx).on_click(cx.listener(move |this, _, _, cx| {
                    let id = id.to_string();
                    this.set(|prefs| if !prefs.hidden_environments.remove(&id) { prefs.hidden_environments.insert(id); }, cx);
                }))
            });
            v_flex().id("environment-list").role(Role::Group).aria_label("Filter environments").max_h(px(224.)).overflow_y_scroll().child(every).children(each)
        });
        Some(v_flex().flex_none().p_1().border_t_1().border_color(cx.theme().border.opacity(0.7)).child(heading).children(options).into_any_element())
    }

    /// What the web app keeps in its settings.
    fn render_arrangement(&self, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let prefs = self.sidebar.read(cx).prefs.clone();
        let heading = Self::heading("arrange", IconName::SlidersHorizontal, "Arrange list".into(), self.arranging, cx).on_click(cx.listener(|this, _, _, cx| {
            this.arranging ^= true;
            cx.notify();
        }));
        let options = self.arranging.then(|| {
            let title = |text: &'static str| div().px_2().pt(px(6.)).pb(px(2.)).text_xs().text_color(cx.theme().muted_foreground).child(text);
            let flips = [
                Self::option("by-project", "Group by project", prefs.by_project, cx).on_click(cx.listener(|this, _, _, cx| this.set(|prefs| prefs.by_project ^= true, cx))),
                Self::option("working", "Show working threads separately", prefs.working_section, cx).disabled(prefs.by_project).on_click(cx.listener(|this, _, _, cx| this.set(|prefs| prefs.working_section ^= true, cx))),
            ];
            let orders = [("Last user message", ProjectOrder::UpdatedAt), ("Created at", ProjectOrder::CreatedAt), ("Manual", ProjectOrder::Manual)].map(|(label, choice)| {
                Self::option(label, label, prefs.project_order == choice, cx).on_click(cx.listener(move |this, _, _, cx| {
                    // Manual starts from the order on screen.
                    let shown = this.sidebar.read(cx).groups.iter().map(|group| group.key.clone()).collect();
                    this.set(|prefs| {
                        if choice == ProjectOrder::Manual && prefs.project_order != choice {
                            prefs.manual_order = shown;
                        }
                        prefs.project_order = choice;
                    }, cx);
                }))
            });
            let merges = [("Group by repository", Grouping::Repository), ("Group by repository path", Grouping::RepositoryPath), ("Keep separate", Grouping::Separate)]
                .map(|(label, choice)| Self::option(label, label, prefs.grouping == choice, cx).on_click(cx.listener(move |this, _, _, cx| this.set(|prefs| prefs.grouping = choice, cx))));
            v_flex().id("arrangement").max_h((crate::titlebar::room(window).height - px(240.)).clamp(px(112.), px(280.))).overflow_y_scroll().children(flips).child(title("Sort projects")).children(orders).child(title("Combine projects")).children(merges)
        });
        v_flex().flex_none().p_1().border_t_1().border_color(cx.theme().border.opacity(0.7)).child(heading).children(options).into_any_element()
    }
}

impl Render for Picker {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let colors = cx.theme().colors;
        let shown = self.shown(cx);
        self.at = self.at.min(shown.len().saturating_sub(1));
        let rows: Vec<AnyElement> = shown.iter().enumerate().map(|(at, choice)| self.render_choice(at, choice, cx)).collect();
        let is_focused = self.input.focus_handle(cx).is_focused(window);
        let search = h_flex().mx(px(12.)).h(px(43.)).pt(px(2.)).gap(px(3.)).border_b_1().border_color(if is_focused { colors.ring } else { colors.border }).child(Icon::new(IconName::Search).size_4().text_color(colors.muted_foreground.opacity(0.7))).child(div().flex_1().min_w_0().child(Input::new(&self.input).appearance(false).px_0().text_sm().aria_label("Search projects")));
        let results = if rows.is_empty() {
            div().p_4().text_sm().text_center().text_color(colors.muted_foreground).child("No matching projects.").into_any_element()
        } else {
            v_flex().id("choices").role(Role::ListBox).aria_label("Projects").p_1().max_h(px(328.)).overflow_y_scroll().track_scroll(&self.scroll).children(rows).into_any_element()
        };
        v_flex().w(px(286.)).text_color(colors.popover_foreground).capture_key_down(cx.listener(Self::on_key)).child(search).child(results).children(self.render_environments(cx)).child(self.render_arrangement(window, cx))
    }
}

fn open(sidebar: &Entity<Sidebar>, window: &mut Window, cx: &mut App) {
    let picker = cx.new(|cx| Picker::new(sidebar.clone(), window, cx));
    let owner = sidebar.downgrade();
    cx.subscribe(&picker, move |_, _: &DismissEvent, cx| close(&owner, cx)).detach();
    sidebar.update(cx, |sidebar, cx| {
        sidebar.picker = Some(picker);
        cx.notify();
    });
}

fn close(sidebar: &WeakEntity<Sidebar>, cx: &mut App) {
    let _ = sidebar.update(cx, |sidebar, cx| {
        sidebar.picker = None;
        cx.notify();
    });
}

impl Sidebar {
    pub fn render_scope(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let muted = look(cx).sidebar_muted;
        let chosen: Vec<&rs3_core::state::list::ProjectGroup> = self.groups.iter().filter(|group| self.prefs.projects.contains(&group.key)).collect();
        let mark = |at: usize, size: f32| icon::render(&self.mark(&self.projects[chosen[at].members[0]]), px(size), cx);
        let face = match chosen.len() {
            0 => Icon::new(IconName::ListFilter).size_4().text_color(muted).into_any_element(),
            1 => mark(0, 16.),
            _ => h_flex().child(mark(0, 14.)).child(div().ml(px(-6.)).rounded(px(5.)).bg(cx.theme().sidebar).p(px(2.)).child(mark(1, 14.))).into_any_element(),
        };
        let is_filtered = !self.prefs.hidden_environments.is_empty();
        let label: SharedString = if chosen.is_empty() { "Projects".into() } else { format!("Projects: {}", chosen.iter().map(|group| group.label.as_str()).collect::<Vec<_>>().join(", ")).into() };
        let dot = is_filtered.then(|| div().absolute().top(px(4.)).right(px(4.)).size(px(6.)).rounded_full().bg(rgb(0xfe9a00)));
        let is_open = self.picker.is_some();
        let trigger = crate::panel::control("scope", is_open, cx).child(div().relative().size(px(28.)).flex().items_center().justify_center().child(face).children(dot)).accessibility_label(label.clone()).aria_expanded(is_open).when(!is_open, |button| button.tooltip(label));
        let this = cx.weak_entity();
        Popover::new("scope-picker")
            .anchor(Anchor::TopLeft)
            .trigger(trigger)
            .open(is_open)
            .when_some(self.picker.as_ref(), |popover, picker| popover.track_focus(&picker.read(cx).input.focus_handle(cx)))
            .on_open_change(move |open, window, cx| match this.upgrade() {
                Some(sidebar) if *open => self::open(&sidebar, window, cx),
                _ => close(&this, cx),
            })
            .offset(px(5.))
            .p_0()
            .when_some(self.picker.clone(), |popover, picker| popover.content(move |_, _, _| picker.clone()))
    }
}
