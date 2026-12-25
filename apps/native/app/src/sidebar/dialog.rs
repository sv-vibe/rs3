//! The dialogs behind the thread list's menus.
use super::{Sidebar, icon::{self, Mark}};
use crate::live::{Act, new_id};
use gpui_kit::{
    assets::IconName,
    component::{
        ActiveTheme as _, Disableable as _, Icon, Selectable as _, Sizable as _, WindowExt as _,
        button::{Button, ButtonVariants as _},
        dialog::{DialogAction, DialogButtonProps, DialogClose, DialogFooter},
        h_flex,
        input::{Input, InputEvent, InputState},
        v_flex,
    },
    prelude::FluentBuilder as _,
    *,
};
use rs3_core::state::list::{self, CustomSnooze, Unit};
use rs3_wire::generated::{ProjectIconOverride, ThreadGroup};
use std::{cell::Cell, sync::Arc};

type Keys = Vec<Arc<str>>;

/// Opens a dialog around a form, with the text field given focused. `save` says whether it may close.
fn open<T: Render>(title: &'static str, text: &'static str, ok: &'static str, form: Entity<T>, focus: FocusHandle, save: impl Fn(&mut T, &mut Window, &mut Context<T>) -> bool + Clone + 'static, window: &mut Window, cx: &mut App) {
    let starts = Cell::new(true);
    window.open_dialog(cx, move |dialog, window, cx| {
        if starts.replace(false) {
            focus.focus(window, cx);
        }
        let (form, save) = (form.clone(), save.clone());
        let footer = DialogFooter::new().child(DialogClose::new().child(Button::new("cancel").outline().label("Cancel"))).child(DialogAction::new().child(Button::new("ok").primary().label(ok)));
        let body = v_flex().gap_3().when(!text.is_empty(), |body| body.child(div().text_sm().text_color(cx.theme().muted_foreground).child(text))).child(form.clone());
        dialog.title(title).w(px(420.)).child(body).footer(footer).button_props(DialogButtonProps::default().ok_text(ok).show_cancel(true)).on_ok(move |_, window, cx| form.update(cx, |form, cx| save(form, window, cx)))
    });
}

fn failure(text: Option<&'static str>, cx: &App) -> Option<impl IntoElement> {
    text.map(|text| div().id("error").role(Role::Alert).aria_label(text).text_sm().text_color(cx.theme().danger).child(text))
}

struct SnoozeForm {
    keys: Keys,
    sidebar: Entity<Sidebar>,
    lasts: bool,
    date: Entity<InputState>,
    time: Entity<InputState>,
    amount: Entity<InputState>,
    unit: Unit,
    error: Option<&'static str>,
}

pub fn custom_snooze(keys: Keys, sidebar: &Entity<Sidebar>, window: &mut Window, cx: &mut App) {
    let start = jiff_sidebar::ZonedDateTime::now().saturating_add(jiff_sidebar::SignedDuration::from_hours(1));
    let mut field = |text: String| cx.new(|cx| InputState::new(window, cx).default_value(text));
    let (date, time, amount) = (field(start.strftime("%Y-%m-%d").to_string()), field(start.strftime("%H:%M").to_string()), field("2".into()));
    let focus = date.focus_handle(cx);
    let form = cx.new(|_| SnoozeForm { keys, sidebar: sidebar.clone(), lasts: false, date, time, amount, unit: Unit::Hours, error: None });
    open("Custom snooze", "Choose when snoozed threads return to your inbox.", "Snooze", form, focus, SnoozeForm::save, window, cx);
}

impl SnoozeForm {
    fn save(&mut self, _: &mut Window, cx: &mut Context<Self>) -> bool {
        let text = |field: &Entity<InputState>| field.read(cx).value().to_string();
        let input = if self.lasts { CustomSnooze::For { amount: text(&self.amount), unit: self.unit } } else { CustomSnooze::Until { date: text(&self.date), time: text(&self.time) } };
        let until = list::custom_snooze(&input, &jiff_sidebar::ZonedDateTime::now());
        self.error = until.is_none().then_some(if self.lasts { "Enter a positive duration." } else { "Choose a valid date and time in the future." });
        cx.notify();
        if let Some(until) = until {
            let keys = self.keys.clone();
            self.sidebar.update(cx, |sidebar, cx| sidebar.snooze(keys, until, cx));
        }
        until.is_some()
    }
}

impl Render for SnoozeForm {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let mode = |id: &'static str, label: &'static str, lasts: bool, cx: &mut Context<Self>| {
            Button::new(id).outline().small().label(label).selected(self.lasts == lasts).on_click(cx.listener(move |this, _, _, cx| {
                (this.lasts, this.error) = (lasts, None);
                cx.notify();
            }))
        };
        let field = |label: &'static str, input: &Entity<InputState>| v_flex().flex_1().gap_1().child(div().text_sm().child(label)).child(Input::new(input).aria_label(label));
        let modes = h_flex().gap_2().child(mode("by-date", "Date and time", false, cx)).child(mode("by-duration", "Duration", true, cx));
        let fields = if self.lasts {
            let units = [("minutes", "Minutes", Unit::Minutes), ("hours", "Hours", Unit::Hours), ("days", "Days", Unit::Days)].map(|(id, label, unit)| {
                Button::new(id).outline().small().label(label).selected(self.unit == unit).on_click(cx.listener(move |this, _, _, cx| {
                    this.unit = unit;
                    cx.notify();
                }))
            });
            h_flex().items_end().gap_2().child(field("Snooze for", &self.amount)).child(h_flex().id("unit").role(Role::Group).aria_label("Unit").gap_1().pb_1().children(units))
        } else {
            h_flex().gap_2().child(field("Date", &self.date)).child(field("Time", &self.time))
        };
        v_flex().gap_3().child(modes).child(fields).children(failure(self.error, cx))
    }
}

struct GroupPicker {
    keys: Keys,
    sidebar: Entity<Sidebar>,
    name: Entity<InputState>,
    groups: Vec<ThreadGroup>,
    chosen: Option<String>,
    error: Option<&'static str>,
}

/// A name the server takes, or none if nothing is left of it.
fn group_name(typed: &str) -> Option<String> {
    let plain: String = typed.chars().map(|c| if c.is_control() { ' ' } else { c }).collect();
    let mut length = 0;
    let short: String = plain.trim().chars().take_while(|c| { length += c.len_utf16(); length <= 80 }).collect();
    Some(short.trim().to_owned()).filter(|name| !name.is_empty())
}

pub fn pick_group(keys: Keys, sidebar: &Entity<Sidebar>, window: &mut Window, cx: &mut App) {
    let groups = {
        let view = sidebar.read(cx);
        let current: Vec<_> = keys.iter().filter_map(|key| view.thread(key)?.group_id().map(str::to_owned)).collect();
        // All of them being in it already leaves nothing to do.
        let is_shared = |id: &str| current.len() == keys.len() && current.iter().all(|held| held == id);
        let mut groups = list::joinable_groups(&view.listed());
        groups.retain(|group| !is_shared(&group.id));
        groups
    };
    let name = cx.new(|cx| InputState::new(window, cx).placeholder("Group name"));
    let focus = name.focus_handle(cx);
    let form = cx.new(|cx| {
        cx.subscribe(&name, |this: &mut GroupPicker, _, event, cx| {
            if matches!(event, InputEvent::Change) {
                (this.chosen, this.error) = (None, None);
                cx.notify();
            }
        })
        .detach();
        GroupPicker { keys, sidebar: sidebar.clone(), name, groups, chosen: None, error: None }
    });
    open("Add to group", "Choose a group, or type a name for a new one.", "Add to group", form, focus, GroupPicker::save, window, cx);
}

impl GroupPicker {
    fn typed(&self, cx: &App) -> String {
        self.name.read(cx).value().trim().to_lowercase()
    }

    fn save(&mut self, _: &mut Window, cx: &mut Context<Self>) -> bool {
        let typed = self.typed(cx);
        let by_name = self.groups.iter().find(|group| match &self.chosen {
            Some(id) => group.id == *id,
            None => group.name.to_lowercase() == typed,
        });
        let named = || group_name(&self.name.read(cx).value()).map(|name| ThreadGroup { id: new_id(), name, icon: None });
        let Some(group) = by_name.cloned().or_else(named) else {
            self.error = Some("Choose a group or enter a name.");
            cx.notify();
            return false;
        };
        let keys = self.keys.clone();
        self.sidebar.update(cx, |sidebar, cx| sidebar.set_group(keys, Some(group), cx));
        true
    }
}

impl Render for GroupPicker {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let typed = self.typed(cx);
        let is_new = !typed.is_empty() && !self.groups.iter().any(|group| group.name.to_lowercase() == typed);
        let shown: Vec<_> = self.groups.iter().filter(|group| self.chosen.is_some() || group.name.to_lowercase().contains(&typed)).cloned().collect();
        let rows = shown.into_iter().map(|group| {
            let mark = group.icon.as_ref().and_then(icon::chosen).map(|mark| icon::render(&mark, px(16.), cx));
            let id = group.id.clone();
            Button::new(SharedString::from(format!("group-{id}"))).ghost().small().w_full().justify_start().selected(self.chosen.as_deref() == Some(&*id)).children(mark).child(div().truncate().child(group.name.clone())).accessibility_label(group.name).on_click(cx.listener(move |this, _, _, cx| {
                (this.chosen, this.error) = (Some(id.clone()), None);
                cx.notify();
            }))
        });
        let rows: Vec<_> = rows.collect();
        v_flex()
            .gap_2()
            .child(Input::new(&self.name).aria_label("Group name"))
            .when(!rows.is_empty(), |form| form.child(v_flex().id("groups").role(Role::Group).aria_label("Groups").max_h(px(220.)).overflow_y_scroll().children(rows)))
            .when(is_new && self.chosen.is_none(), |form| form.child(div().text_xs().text_color(cx.theme().muted_foreground).child(format!("Creates the group \"{}\".", self.name.read(cx).value().trim()))))
            .children(failure(self.error, cx))
    }
}

/// Common choices before a search.
const SYMBOLS: [&str; 16] = ["folder", "bug", "rocket", "star", "wrench", "flask-conical", "book-open", "database", "globe", "palette", "shield", "zap", "server", "package", "chart-line", "users-round"];

struct GroupEditor {
    search: Entity<InputState>,
    icons: Vec<String>,
    page: usize,
    group: ThreadGroup,
    sidebar: Entity<Sidebar>,
    name: Entity<InputState>,
    color: usize,
    error: Option<&'static str>,
}

pub fn edit_group(group: ThreadGroup, sidebar: &Entity<Sidebar>, window: &mut Window, cx: &mut App) {
    let name = cx.new(|cx| InputState::new(window, cx).default_value(group.name.clone()));
    let focus = name.focus_handle(cx);
    let color = match group.icon.as_ref().and_then(icon::chosen) {
        Some(Mark::Symbol(_, color) | Mark::Letters(_, color)) => color,
        _ => 11,
    };
    let search = cx.new(|cx| InputState::new(window, cx).placeholder("Search icons"));
    let mut icons: Vec<_> = gpui_kit::assets::AllAssets.list("icons/").unwrap_or_default().into_iter()
        .filter_map(|path| Some(path.strip_prefix("icons/")?.strip_suffix(".svg")?.to_owned())).collect();
    icons.sort();
    let form = cx.new(|cx| {
        cx.subscribe(&search, |this: &mut GroupEditor, _, event, cx| {
            if matches!(event, InputEvent::Change) {
                this.page = 0;
                cx.notify();
            }
        }).detach();
        GroupEditor { group, sidebar: sidebar.clone(), name, color, error: None, search, icons, page: 0 }
    });
    open("Edit group", "Change the group's name, icon, and color.", "Save", form, focus, GroupEditor::save, window, cx);
}

impl GroupEditor {
    fn save(&mut self, _: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(name) = group_name(&self.name.read(cx).value()) else {
            self.error = Some("Enter a name.");
            cx.notify();
            return false;
        };
        self.group.name = name;
        let group = self.group.clone();
        self.sidebar.update(cx, |sidebar, cx| {
            let members = sidebar.members(&group.id);
            sidebar.set_group(members, Some(group), cx);
        });
        true
    }

    fn draw(&mut self, symbol: Option<&str>, cx: &mut Context<Self>) {
        let color = icon::color_names().nth(self.color).map_or("blue", |(_, name)| name);
        let icon = symbol.map(|name| serde_json::json!({ "kind": "lucide", "name": name, "color": color }));
        self.group.icon = icon.and_then(|icon| serde_json::from_value(icon).ok());
        cx.notify();
    }
}

impl Render for GroupEditor {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (dark, colors) = (cx.theme().is_dark(), cx.theme().colors);
        let current = if let Some(ProjectIconOverride::Lucide(icon)) = &self.group.icon { Some(icon.name.clone()) } else { None };
        let tone = icon::color(self.color, dark);
        let none = Button::new("no-icon").ghost().small().icon(Icon::new(IconName::Close)).selected(self.group.icon.is_none()).accessibility_label("No icon").tooltip("No icon").on_click(cx.listener(|this, _, _, cx| this.draw(None, cx)));
        let query = self.search.read(cx).value().trim().to_lowercase().replace(' ', "-");
        let matches = SYMBOLS.iter().copied().filter(|_| query.is_empty()).chain(
            self.icons.iter().map(String::as_str).filter(|name| name.contains(&query) && (!query.is_empty() || !SYMBOLS.contains(name)))
        );
        const PAGE: usize = 32;
        let count = matches.clone().count();
        let symbols: Vec<_> = matches.skip(self.page * PAGE).take(PAGE).map(|name| {
            let name = name.to_owned();
            let drawing = Icon::empty().path(format!("icons/{name}.svg")).text_color(tone);
            Button::new(SharedString::from(format!("symbol-{name}"))).ghost().small().icon(drawing).selected(current.as_deref() == Some(&name)).accessibility_label(name.replace('-', " ")).tooltip(name.clone()).on_click(cx.listener(move |this, _, _, cx| this.draw(Some(&name), cx)))
        }).collect();
        let swatches: Vec<_> = icon::color_names()
            .map(|(at, name)| {
                let current = current.clone();
                Button::new(name).ghost().xsmall().selected(self.color == at).accessibility_label(name).tooltip(name).child(div().size(px(12.)).rounded_full().bg(icon::color(at, dark))).on_click(cx.listener(move |this, _, _, cx| {
                    this.color = at;
                    if let Some(name) = &current {
                        this.draw(Some(name), cx);
                    }
                    cx.notify();
                }))
            })
            .collect();
        let choices = |label: &'static str| h_flex().id(label).role(Role::Group).aria_label(label).flex_wrap().gap_1().p_1().rounded(px(8.)).border_1().border_color(colors.border);
        v_flex()
            .gap_3()
            .child(Input::new(&self.name).aria_label("Group name"))
            .child(Input::new(&self.search).aria_label("Search icons"))
            .when(count > PAGE, |form| form.child(h_flex().justify_between()
                .child(Button::new("previous-icons").ghost().small().label("Previous").disabled(self.page == 0).on_click(cx.listener(|this, _, _, cx| { this.page = this.page.saturating_sub(1); cx.notify(); })))
                .child(format!("{} / {}", self.page + 1, count.div_ceil(PAGE)))
                .child(Button::new("next-icons").ghost().small().label("Next").disabled((self.page + 1) * PAGE >= count).on_click(cx.listener(|this, _, _, cx| { this.page += 1; cx.notify(); })))))
            .child(choices("Icon").child(none).children(symbols))
            .child(choices("Color").children(swatches))
            .children(failure(self.error, cx))
    }
}

impl Sidebar {
    /// Every thread of a group, those a filter hides included.
    pub(super) fn members(&self, id: &str) -> Keys {
        self.threads.iter().filter(|thread| !thread.archived && thread.group_id() == Some(id)).map(|thread| thread.key.clone()).collect()
    }

    pub fn set_group(&mut self, keys: Keys, group: Option<ThreadGroup>, cx: &mut Context<Self>) {
        let work = keys.into_iter().filter_map(|key| {
            let current = self.thread(&key)?.group.clone();
            (current != group).then(|| (key, vec![Act::Group(group.clone(), current)]))
        });
        let work: Vec<_> = work.collect();
        self.act(work, "update the thread group", cx);
    }
}

use rs3_wire::generated::{ThreadWorkspaceDestination as Destination, ThreadWorkspaceDestinationProject};

struct ProjectPicker {
    sidebar: Entity<Sidebar>,
    thread: Arc<list::ListThread>,
    search: Entity<InputState>,
    chosen: Option<Destination>,
    error: Option<&'static str>,
}

pub fn move_project(thread: Arc<list::ListThread>, sidebar: &Entity<Sidebar>, window: &mut Window, cx: &mut App) {
    move_to(thread, None, sidebar, window, cx);
}

pub(super) fn move_to(thread: Arc<list::ListThread>, project: Option<String>, sidebar: &Entity<Sidebar>, window: &mut Window, cx: &mut App) {
    let chosen = project.map(|project_id| Destination::Project(Box::new(ThreadWorkspaceDestinationProject { project_id })));
    let search = cx.new(|cx| InputState::new(window, cx).placeholder("Search projects"));
    let focus = search.focus_handle(cx);
    let form = cx.new(|cx| {
        cx.subscribe(&search, |this: &mut ProjectPicker, _, event, cx| {
            if matches!(event, InputEvent::Change) {
                this.chosen = None;
                this.error = None;
                cx.notify();
            }
        }).detach();
        ProjectPicker { sidebar: sidebar.clone(), thread, search, chosen, error: None }
    });
    open("Move thread to project", "The conversation stays with the thread. Files stay in their current folder.", "Move thread", form, focus, ProjectPicker::save, window, cx);
}

impl ProjectPicker {
    fn save(&mut self, _: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(target) = self.chosen.clone() else {
            self.error = Some("Choose a project.");
            cx.notify();
            return false;
        };
        let view = self.sidebar.read(cx);
        if !view.thread(&self.thread.key).is_some_and(|row| row.project == self.thread.project && row.worktree == self.thread.worktree && view.may_change(&row)) {
            self.error = Some("The workspace changed. Reopen this dialog to try again.");
            cx.notify();
            return false;
        }
        let live = view.live.clone();
        live.update(cx, |live, cx| live.change_project(&self.thread.key, Some(target), cx));
        true
    }
}

impl Render for ProjectPicker {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let query = self.search.read(cx).value().trim().to_lowercase();
        let mut rows = Vec::new();
        let mut scratch = false;
        let choice = |target: Destination, label: String, id: SharedString| {
            Button::new(id).ghost().w_full().justify_start().selected(self.chosen.as_ref() == Some(&target))
                .accessibility_label(label.clone()).child(div().truncate().child(label))
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.chosen = Some(target.clone());
                    this.error = None;
                    cx.notify();
                }))
        };
        for project in &self.sidebar.read(cx).projects {
            let (environment, id) = crate::model::split(&project.key);
            if environment != self.thread.environment() { continue; }
            if id == self.thread.project {
                scratch = project.is_scratch;
                if self.thread.worktree.is_none() { continue; }
            }
            if project.is_scratch || project.archived { continue; }
            let label = format!("{} · {}", project.title, project.root);
            if label.to_lowercase().contains(&query) {
                rows.push(choice(Destination::Project(Box::new(ThreadWorkspaceDestinationProject { project_id: id.into() })), label, project.key.clone().into()));
            }
        }
        if query.is_empty() && !scratch {
            rows.push(choice(Destination::Scratch(Box::default()), "No project".into(), "scratch".into()));
        }
        v_flex().gap_2().child(Input::new(&self.search).aria_label("Search projects"))
            .when(rows.is_empty(), |form| form.child("No matching projects."))
            .child(v_flex().id("targets").role(Role::Group).aria_label("Destination project").max_h(px(220.)).overflow_y_scroll().children(rows))
            .children(failure(self.error, cx))
    }
}
