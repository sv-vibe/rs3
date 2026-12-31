//! What each row of the list shows. A row is drawn again only when this changes, or the pointer comes or goes.
use super::{Sidebar, drag::Dragged, icon::{self, Mark}, menu, status};
use crate::theme::look;
use gpui_kit::{
    assets::IconName,
    component::{ActiveTheme as _, Icon, Disableable as _, button::{Button, ButtonVariants as _}, h_flex, menu::{ContextMenuExt as _, DropdownMenu as _}, v_flex},
    prelude::FluentBuilder as _,
    *,
};
use rs3_core::state::list::{Dot, Section, Status};
use std::{rc::Rc, sync::Arc};

#[derive(Clone, Debug, PartialEq)]
pub enum Row {
    Draft { key: SharedString, project: SharedString, mark: Option<Mark>, preview: SharedString, open: bool },
    /// Parts the drafts from the threads.
    Line,
    Thread(ThreadRow),
    Group(GroupRow),
    Shelf { section: Section, count: usize, open: bool },
    Folder(FolderRow),
    /// Lists more, or fewer, threads of a folder or of Settled.
    More { folder: Option<SharedString>, text: SharedString, fewer: bool },
    /// Older threads did not load.
    Retry,
    /// Why there are no rows, and what would bring some.
    Empty { text: SharedString, offer: Option<Offer> },
    /// Names a section while something is dragged.
    Boundary(Section),
    /// Pushes the shelves down to the end of a short list.
    Gap(Pixels),
    End,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Offer {
    AddProject,
    AllProjects,
    AllEnvironments,
}

impl Offer {
    fn label(self) -> &'static str {
        match self {
            Self::AddProject => "Add project",
            Self::AllProjects => "Show all projects",
            Self::AllEnvironments => "Show all environments",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Shape {
    /// Project, title and environment on three lines.
    Card,
    Line,
    /// Under the heading of its group, with a line for the environment.
    Grouped,
    /// Under the heading of its project.
    InFolder,
    FolderCard,
    /// Matches the search.
    Found,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ThreadRow {
    pub key: Arc<str>,
    pub shape: Shape,
    pub items: Rc<super::items::Items>,
    pub branch: Option<SharedString>,
    pub issues: usize,
    pub terminals: usize,
    pub section: Section,
    pub title: SharedString,
    pub project: SharedString,
    pub mark: Option<Mark>,
    pub environment: SharedString,
    pub status: Option<Status>,
    /// How long it has been working.
    pub works: Option<SharedString>,
    /// Asks for nothing, so it steps back behind the rows that do.
    pub recedes: bool,
    /// How long ago something happened, or in how long it wakes.
    pub time: SharedString,
    pub subagents: i64,
    pub pull_request: Option<SharedString>,
    /// Part of a message that matches the search.
    pub snippet: Option<SharedString>,
    /// Enter in the search box opens this one.
    pub leads: bool,
    pub ends_group: bool,
    pub tint: Option<usize>,
    /// The group holds the open thread.
    pub in_open_group: bool,
    /// Holds a message that was not sent.
    pub unsent: bool,
    pub open: bool,
    pub selected: bool,
    pub pinned: bool,
    pub retitling: bool,
    pub can_snooze: bool,
    pub may_change: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct GroupRow {
    pub id: SharedString,
    pub section: Section,
    pub name: SharedString,
    pub mark: Option<Mark>,
    pub members: Vec<Arc<str>>,
    pub tint: Option<usize>,
    pub partial: bool,
    pub collapsed: bool,
    pub active: bool,
    /// The most urgent state of threads out of sight.
    pub status: Option<Status>,
    pub wakes: Option<SharedString>,
    pub pull_requests: usize,
}

impl GroupRow {
    pub fn key(&self) -> SharedString {
        format!("group:{:?}:{}", self.section, self.id).into()
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct FolderRow {
    pub key: SharedString,
    pub label: SharedString,
    pub mark: Mark,
    pub closed: bool,
    pub dot: Option<Dot>,
    pub pinned: bool,
    /// Threads out of sight.
    pub hidden: usize,
    /// Where a new thread would start.
    pub project: Option<SharedString>,
    pub is_first: bool,
    pub draggable: bool,
}

impl Row {
    /// Tells rows apart, and finds one again after the list changed.
    pub fn key(&self) -> SharedString {
        match self {
            Self::Draft { key, .. } => key.clone(),
            Self::Thread(row) => row.key.clone().into(),
            Self::Group(row) => row.key(),
            Self::Shelf { section, .. } => format!("shelf:{section:?}").into(),
            Self::Folder(row) => format!("folder:{}", row.key).into(),
            Self::More { folder, fewer, .. } => format!("more:{fewer}:{}", folder.as_deref().unwrap_or_default()).into(),
            Self::Boundary(section) => format!("boundary:{section:?}").into(),
            Self::Line => "line".into(),
            Self::Retry => "retry".into(),
            Self::Empty { .. } => "empty".into(),
            Self::Gap(_) => "gap".into(),
            Self::End => "end".into(),
        }
    }

    /// The space above the row's surface, and the height of that surface.
    fn frame(&self) -> (f32, f32) {
        match self {
            Self::Draft { .. } | Self::Thread(ThreadRow { shape: Shape::Card, .. }) => (2., 78.),
            Self::Thread(ThreadRow { shape: Shape::Grouped | Shape::FolderCard, .. }) => (0., 54.),
            Self::Thread(ThreadRow { shape: Shape::Found, snippet: Some(_), .. }) => (0., 44.),
            Self::Thread(_) | Self::More { .. } | Self::Retry => (0., 36.),
            Self::Group(_) => (4., 32.),
            Self::Shelf { .. } => (0., 32.),
            Self::Folder(row) => (if row.is_first { 0. } else { 8. }, 32.),
            Self::Boundary(_) => (0., 24.),
            Self::Line => (6., 1.),
            Self::Empty { offer: None, .. } => (0., 64.),
            Self::Empty { .. } => (0., 100.),
            Self::Gap(height) => (0., f32::from(*height)),
            Self::End => (0., 7.),
        }
    }

    pub fn height(&self) -> Pixels {
        let (above, height) = self.frame();
        let below = match self {
            Self::Draft { .. } | Self::Thread(ThreadRow { shape: Shape::Card, .. }) => 3.,
            Self::Line => 7.,
            Self::Gap(_) | Self::End => 0.,
            _ => 1.,
        };
        px(above + height + below)
    }

    /// Whether the arrow keys stop at it.
    pub fn takes_focus(&self) -> bool {
        match self {
            Self::Shelf { count, .. } => *count > 0,
            row => !matches!(row, Self::Boundary(_) | Self::Line | Self::Gap(_) | Self::End | Self::Empty { offer: None, .. }),
        }
    }

    fn label(&self) -> String {
        match self {
            Self::Draft { project, preview, .. } => format!("Unsent draft, {project}, {preview}"),
            Self::Thread(row) => {
                let state = row.status.map(Status::label).map(str::to_owned).or_else(|| (row.section == Section::Snoozed).then(|| format!("Snoozed, {}", row.time)));
                let state = state.unwrap_or_else(|| row.time.to_string());
                let marks = [(row.pinned, "pinned"), (row.unsent, "unsent draft"), (row.selected, "selected"), (row.open, "open"), (row.retitling, "regenerating title")];
                let marks: String = marks.into_iter().filter(|(on, _)| *on).map(|(_, text)| format!(", {text}")).collect();
                let snippet = row.snippet.as_ref().map(|text| format!(", {text}")).unwrap_or_default();
                format!("{}, {state}, {}, {}{marks}{snippet}", row.title, row.project, row.environment)
            }
            Self::Group(row) => format!("Group {}, {}{} threads{}", row.name, row.members.len(), if row.partial { " or more" } else { "" }, row.status.map(|status| format!(", {}", status.label())).unwrap_or_default()),
            Self::Shelf { section, count, .. } => format!("{section:?}, {count}"),
            Self::Folder(row) => format!("{}{}{}", row.label, if row.pinned { ", pinned" } else { "" }, row.dot.map(|dot| format!(", {}", dot_label(dot))).unwrap_or_default()),
            Self::More { text, .. } => text.to_string(),
            Self::Retry => RETRY.into(),
            Self::Empty { text, offer } => format!("{text}{}", offer.map(|offer| format!(". {}", offer.label())).unwrap_or_default()),
            Self::Boundary(section) => format!("{section:?}"),
            Self::Line | Self::Gap(_) | Self::End => String::new(),
        }
    }
}

const RETRY: &str = "Could not load older threads. Retry";

fn dot_label(dot: Dot) -> &'static str {
    match dot {
        Dot::Attention => "needs you",
        Dot::Failed => "failed",
        Dot::Unread => "done",
        Dot::Working => "working",
    }
}

/// One row on screen.
pub struct RowView {
    pub row: Rc<Row>,
    pub focus: FocusHandle,
    hovered: bool,
    /// A menu of the row's buttons is open, which keeps them.
    menu_open: bool,
    sidebar: WeakEntity<Sidebar>,
}

fn keep_buttons(view: WeakEntity<RowView>) -> impl Fn(&bool, &mut Window, &mut App) + 'static {
    move |open, _, cx| {
        let _ = view.update(cx, |view, cx| {
            view.menu_open = *open;
            cx.notify();
        });
    }
}

fn small(icon: IconName, color: Hsla) -> Icon {
    Icon::new(icon).size(px(12.)).flex_none().text_color(color)
}

impl RowView {
    pub fn new(row: Rc<Row>, sidebar: WeakEntity<Sidebar>, cx: &mut Context<Self>) -> Self {
        Self { row, focus: cx.focus_handle().tab_stop(false), hovered: false, menu_open: false, sidebar }
    }

    fn act(&self, act: impl Fn(&mut Sidebar, &mut Window, &mut Context<Sidebar>) + 'static) -> impl Fn(&ClickEvent, &mut Window, &mut App) + 'static {
        let sidebar = self.sidebar.clone();
        move |_, window, cx| {
            cx.stop_propagation();
            let _ = sidebar.update(cx, |sidebar, cx| act(sidebar, window, cx));
        }
    }

    /// A button without a surface of its own.
    fn button(id: &'static str, label: impl Into<SharedString>, cx: &App) -> Button {
        let label = label.into();
        Button::new(id).text().h(px(20.)).px(px(6.)).text_xs().font_weight(FontWeight::NORMAL).text_color(cx.theme().muted_foreground).accessibility_label(label.clone()).tooltip(label).tab_stop(false)
    }

    fn thread(&self, row: &ThreadRow, cx: &mut Context<Self>) -> AnyElement {
        let (muted, foreground) = (look(cx).sidebar_muted, cx.theme().sidebar_foreground);
        let is_put_away = row.section == Section::Settled;
        let is_lit = self.hovered || row.open || row.leads;
        let title_color = match row.shape {
            _ if is_lit => foreground,
            Shape::Line | Shape::InFolder | Shape::FolderCard | Shape::Grouped if row.recedes => muted,
            Shape::Found if is_put_away => muted.opacity(0.7),
            Shape::Found => foreground,
            _ if row.recedes => foreground.opacity(0.75),
            _ => foreground,
        };
        let is_strong = if row.shape == Shape::Found { !is_put_away } else { !row.recedes };
        let title = div()
            .flex_1()
            .min_w_0()
            .truncate()
            .text_sm()
            .line_height(px(20.))
            .text_color(title_color)
            .when(is_strong, |title| title.font_weight(FontWeight::MEDIUM))
            .when(row.retitling, |title| title.opacity(0.6))
            .child(row.title.clone());
        let is_dim = is_put_away && !is_lit;
        let mark = row.mark.as_ref().filter(|_| matches!(row.shape, Shape::Grouped | Shape::Found | Shape::Line)).map(|mark| div().flex_none().when(is_dim, |mark| mark.opacity(0.4)).child(icon::render(mark, px(16.), cx)));
        if row.shape == Shape::Found {
            let line = h_flex().w_full().gap(px(10.)).child(title).child(div().flex_none().min_w(px(32.)).text_right().text_xs().text_color(cx.theme().muted_foreground.opacity(0.55)).child(row.time.clone()));
            let snippet = row.snippet.clone().map(|text| div().truncate().text_xs().line_height(px(16.)).text_color(cx.theme().muted_foreground).child(text));
            return h_flex().size_full().px(px(9.)).gap(px(10.)).children(mark).child(v_flex().flex_1().min_w_0().child(line).children(snippet)).into_any_element();
        }
        let pen = row.unsent.then(|| small(IconName::SquarePen, crate::theme::warning(cx)));
        let pin = row.pinned.then(|| {
            let key = row.key.clone();
            let icon = if self.hovered && row.may_change { IconName::PinOff } else { IconName::Pin };
            let pin = Self::button("unpin", "Unpin", cx).p_0().size(px(14.)).child(small(icon, muted));
            pin.disabled(!row.may_change).on_click(self.act(move |sidebar, _, cx| sidebar.unpin(vec![key.clone()], cx)))
        });
        let controls = if self.hovered || self.menu_open { self.controls(row, cx) } else { None };
        let hidden_time = row.items.card.lines[3].contains(&"time") && row.status.is_none() && row.section != Section::Snoozed;
        let state = controls.or_else(|| (!hidden_time).then(|| self.state(row, cx)));
        match row.shape {
            Shape::Card => v_flex()
                .size_full()
                .px(px(9.))
                .py(px(7.))
                .children(row.card_lines(title.into_any_element(), state, pen, pin, cx))
                .into_any_element(),
            Shape::Grouped | Shape::FolderCard => v_flex()
                .size_full()
                .pl(px(if row.shape == Shape::FolderCard { 35. } else { 11. }))
                .pr(px(9.))
                .py(px(5.))
                .child(h_flex().w_full().h(px(24.)).gap(px(10.)).children(mark.filter(|_| row.shape == Shape::Grouped)).children(pen).child(title).children(row.folder_items(0, cx)).children(pin).children(state))
                .child(h_flex().w_full().gap(px(6.)).text_xs().text_color(muted).mt(px(2.)).h(px(16.)).children(row.folder_items(1, cx)))
                .into_any_element(),
            _ => h_flex()
                .size_full()
                .pl(px(if row.shape == Shape::InFolder { 35. } else { 9. }))
                .pr(px(9.))
                .gap(px(10.))
                .children(mark.filter(|_| row.shape != Shape::InFolder))
                .children(pen)
                .child(title)
                .children(pin)
                .children(state)
                .into_any_element(),
        }
    }

    /// What the thread says for itself, or how long ago it did.
    fn state(&self, row: &ThreadRow, cx: &App) -> AnyElement {
        let line = h_flex().flex_none().gap(px(4.)).text_xs();
        if row.section == Section::Snoozed {
            let color = status::color(Status::Woke, cx);
            return line.text_color(color).child(small(IconName::AlarmClock, color)).child(row.time.clone()).into_any_element();
        }
        match row.status {
            Some(status) if row.shape == Shape::Grouped => status::mark(status, px(14.), cx),
            Some(status) => line
                .font_weight(FontWeight::MEDIUM)
                .text_color(status::color(status, cx))
                .child(status::mark(status, px(14.), cx))
                .child(status.label())
                .children(row.works.clone().map(|time| div().font_weight(FontWeight::NORMAL).child(time)))
                .into_any_element(),
            None if row.shape == Shape::Grouped => line.into_any_element(),
            None => line.text_color(look(cx).sidebar_muted).child(row.time.clone()).into_any_element(),
        }
    }

    /// The buttons a row shows in place of its state while the pointer is on it.
    fn controls(&self, row: &ThreadRow, cx: &mut Context<Self>) -> Option<AnyElement> {
        if !row.may_change {
            return None;
        }
        let key = row.key.clone();
        let muted = cx.theme().muted_foreground;
        let sweep = |button: Button| {
            let drag = super::drag::Sweep { key: row.key.clone(), section: row.section };
            let owner = self.sidebar.clone();
            div().id("sweep").child(button).on_drag(drag, move |drag, _, window, cx| {
                let _ = owner.update(cx, |sidebar, cx| sidebar.list_focus.focus(window, cx));
                cx.new(|_| drag.clone())
            })
        };
        let is_card = row.shape == Shape::Card;
        let bar = h_flex().flex_none().mr(px(if is_card || matches!(row.section, Section::Snoozed | Section::Settled) { -4. } else { -6. }));
        let bar = match row.section {
            Section::Snoozed => bar.child(sweep(Self::button("wake", "Wake thread now", cx).child(small(IconName::AlarmClockOff, muted)).on_click(self.act(move |sidebar, _, cx| sidebar.wake(vec![key.clone()], cx))))),
            Section::Settled => bar.child(sweep(Self::button("unsettle", "Un-settle thread", cx).child(Icon::new(IconName::Undo2).size(px(14.)).text_color(muted)).on_click(self.act(move |sidebar, _, cx| sidebar.unsettle(vec![key.clone()], cx))))),
            _ => {
                let discard = (row.unsent && !row.open).then(|| {
                    let key = SharedString::from(key.clone());
                    Self::button("discard", "Discard draft", cx).child(Icon::new(IconName::Close).size(px(14.)).text_color(muted)).on_click(self.act(move |sidebar, window, cx| sidebar.discard(key.clone(), window, cx)))
                });
                let snooze = row.can_snooze.then(|| {
                    let (keys, sidebar, view) = (vec![key.clone()], self.sidebar.clone(), cx.weak_entity());
                    Self::button("snooze", "Snooze thread", cx)
                        .child(small(IconName::Clock, muted))
                        .dropdown_menu_with_anchor(Anchor::TopRight, move |menu, _, cx| {
                            let Some(sidebar) = sidebar.upgrade() else { return menu };
                            menu::snooze_items(menu, keys.clone(), &sidebar, cx)
                        })
                        .on_open_change(keep_buttons(view))
                });
                let settle = Self::button("settle", "Settle thread", cx).map(|button| {
                    if is_card {
                        button.child(h_flex().gap(px(4.)).child(Icon::new(IconName::Check).size(px(14.)).text_color(muted)).child("Settle"))
                    } else {
                        button.child(small(IconName::Check, muted))
                    }
                });
                bar.children(discard).children(snooze).child(sweep(settle.on_click(self.act(move |sidebar, window, cx| sidebar.settle(vec![key.clone()], window, cx)))))
            }
        };
        Some(bar.into_any_element())
    }

    fn draft(&self, key: &SharedString, project: &SharedString, mark: Option<&Mark>, preview: &SharedString, open: bool, cx: &App) -> AnyElement {
        let key = key.clone();
        let discard = (self.hovered && !open).then(|| Self::button("discard", "Discard draft", cx).px(px(4.)).child(small(IconName::Close, cx.theme().muted_foreground)).on_click(self.act(move |sidebar, window, cx| sidebar.discard(key.clone(), window, cx))));
        let project = div().flex_1().min_w_0().truncate().text_xs().font_weight(FontWeight::MEDIUM).text_color(look(cx).sidebar_muted).child(project.clone());
        v_flex()
            .size_full()
            .px(px(9.))
            .py(px(7.))
            .child(h_flex().w_full().h(px(20.)).gap(px(6.)).child(small(IconName::SquarePen, crate::theme::warning(cx))).children(mark.map(|mark| icon::render(mark, px(16.), cx))).child(project).children(discard))
            .child(div().mt(px(2.)).truncate().text_sm().line_height(px(20.)).font_weight(FontWeight::MEDIUM).text_color(cx.theme().foreground.opacity(0.9)).child(preview.clone()))
            .into_any_element()
    }

    fn group(&self, row: &GroupRow, cx: &mut Context<Self>) -> AnyElement {
        let muted = look(cx).sidebar_muted;
        let line = |children: Vec<AnyElement>| h_flex().flex_none().gap(px(4.)).children(children);
        let wakes = row.wakes.clone().map(|text| {
            let color = status::color(Status::Woke, cx);
            line(vec![small(IconName::AlarmClock, color).into_any_element(), text.into_any_element()]).text_color(color)
        });
        let more = if row.partial { "+" } else { "" };
        let pull_requests = (row.pull_requests > 0).then(|| line(vec![small(IconName::GitPullRequest, muted).into_any_element(), format!("{}{more}", row.pull_requests).into_any_element()]));
        let end = if self.hovered || self.menu_open {
            let (sidebar, row) = (self.sidebar.clone(), row.clone());
            let button = Self::button("group-actions", format!("Group actions for {}", row.name), cx).p_0().size(px(24.)).child(Icon::new(IconName::Ellipsis).size(px(14.)).text_color(muted));
            div().mr(px(-6.)).child(button.on_click(|_, _, cx| cx.stop_propagation()).dropdown_menu_with_anchor(Anchor::TopRight, move |menu, window, cx| match sidebar.upgrade() {
                Some(sidebar) => menu::for_group(menu, &row, &sidebar, window, cx),
                None => menu,
            }).on_open_change(keep_buttons(cx.weak_entity()))).into_any_element()
        } else if let Some(status) = row.status {
            status::mark(status, px(14.), cx)
        } else {
            format!("{}{more}", row.members.len()).into_any_element()
        };
        let is_lit = row.active || self.hovered;
        h_flex()
            .size_full()
            .pl(px(5.))
            .pr(px(9.))
            .gap_2()
            .child(small(if row.collapsed { IconName::ChevronRight } else { IconName::ChevronDown }, muted))
            .children(row.mark.as_ref().map(|mark| icon::render(mark, px(16.), cx)))
            .child(div().flex_1().min_w_0().truncate().text_sm().font_weight(FontWeight::MEDIUM).text_color(cx.theme().sidebar_foreground.opacity(if is_lit { 1. } else { 0.75 })).child(row.name.clone()))
            .child(h_flex().flex_none().gap(px(6.)).text_xs().text_color(muted).children(wakes).children(pull_requests).child(end))
            .into_any_element()
    }

    fn folder(&self, row: &FolderRow, cx: &App) -> AnyElement {
        let muted = look(cx).sidebar_muted;
        let end = match &row.project {
            Some(project) if self.hovered => {
                let project = project.clone();
                let button = Self::button("new-thread-here", format!("New thread in {}", row.label), cx).p_0().size(px(24.)).child(Icon::new(IconName::Plus).size(px(14.)).text_color(muted));
                Some(div().mr(px(-6.)).child(button.on_click(self.act(move |_, _, cx| cx.emit(super::Event::New(project.clone()))))).into_any_element())
            }
            _ => (row.closed && row.hidden > 0).then(|| div().text_xs().text_color(muted).child(row.hidden.to_string()).into_any_element()),
        };
        h_flex()
            .size_full()
            .px(px(9.))
            .gap(px(10.))
            .child(icon::render(&row.mark, px(16.), cx))
            .child(div().flex_1().min_w_0().truncate().text_sm().font_weight(FontWeight::MEDIUM).text_color(cx.theme().sidebar_foreground.opacity(0.9)).child(row.label.clone()))
            .when(row.pinned, |line| line.child(small(IconName::Pin, muted)))
            .children(row.dot.map(|dot| div().flex_none().size(px(6.)).rounded_full().bg(status::color(status::of_dot(dot), cx))))
            .children(end)
            .child(small(if row.closed { IconName::ChevronRight } else { IconName::ChevronDown }, muted))
            .into_any_element()
    }

    fn shelf(&self, section: Section, count: usize, open: bool, cx: &App) -> AnyElement {
        let muted = look(cx).sidebar_muted;
        let chevron = (count > 0).then(|| small(if open { IconName::ChevronDown } else { IconName::ChevronRight }, muted));
        h_flex()
            .size_full()
            .px(px(9.))
            .gap(px(6.))
            .text_xs()
            .text_color(muted)
            .child(div().flex_1().font_weight(FontWeight::MEDIUM).child(format!("{section:?}")))
            .child(count.to_string())
            .children(chevron)
            .into_any_element()
    }

    fn empty(&self, text: &SharedString, offer: Option<Offer>, cx: &App) -> AnyElement {
        let muted = look(cx).sidebar_muted;
        let button = offer.map(|offer| {
            h_flex()
                .gap(px(6.))
                .px(px(10.))
                .py(px(4.))
                .rounded(px(6.))
                .border_1()
                .border_color(cx.theme().sidebar_border)
                .when(self.hovered, |button| button.bg(cx.theme().list_hover))
                .text_size(px(11.))
                .font_weight(FontWeight::MEDIUM)
                .text_color(if self.hovered { cx.theme().sidebar_foreground } else { muted })
                .when(offer == Offer::AddProject, |button| button.child(small(IconName::Plus, muted)))
                .child(offer.label())
        });
        v_flex().size_full().items_center().justify_center().gap(px(10.)).px_2().text_xs().text_color(muted.opacity(0.6)).child(div().max_w_full().truncate().child(text.clone())).children(button).into_any_element()
    }
}

#[cfg(feature = "bench")]
pub static DRAWN: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

impl Render for RowView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        #[cfg(feature = "bench")]
        DRAWN.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let row = self.row.clone();
        let (look, colors) = (look(cx), cx.theme().colors);
        let content = match &*row {
            Row::Draft { key, project, mark, preview, open } => self.draft(key, project, mark.as_ref(), preview, *open, cx),
            Row::Thread(row) => self.thread(row, cx),
            Row::Group(row) => self.group(row, cx),
            Row::Shelf { section, count, open } => self.shelf(*section, *count, *open, cx),
            Row::Folder(row) => self.folder(row, cx),
            Row::More { .. } | Row::Retry => {
                let (icon, text) = match &*row {
                    Row::More { text, fewer, .. } => (if *fewer { IconName::ChevronUp } else { IconName::ChevronDown }, text.clone()),
                    _ => (IconName::RotateCcw, RETRY.into()),
                };
                let color = if self.hovered { colors.sidebar_foreground } else { look.sidebar_muted };
                h_flex().size_full().px(px(9.)).gap(px(10.)).text_sm().text_color(color).child(Icon::new(icon).size_4().flex_none()).child(div().min_w_0().truncate().child(text)).into_any_element()
            }
            Row::Empty { text, offer } => self.empty(text, *offer, cx),
            Row::Boundary(section) => h_flex()
                .size_full()
                .px(px(9.))
                .gap_2()
                .text_xs()
                .font_weight(FontWeight::MEDIUM)
                .text_color(colors.sidebar_foreground.opacity(0.8))
                .child(format!("{section:?}"))
                .child(div().h(px(1.)).flex_1().bg(colors.sidebar_foreground.opacity(0.25)))
                .into_any_element(),
            Row::Line => div().mx(px(9.)).h(px(1.)).bg(colors.sidebar_border.opacity(0.6)).into_any_element(),
            Row::Gap(_) | Row::End => return div().into_any_element(),
        };
        let (above, height) = row.frame();
        let thread = if let Row::Thread(row) = &*row { Some(row) } else { None };
        let is_open = matches!(&*row, Row::Draft { open: true, .. }) || thread.is_some_and(|row| row.open || row.leads);
        let is_selected = thread.is_some_and(|row| row.selected);
        let is_unsent = matches!(&*row, Row::Draft { .. }) || thread.is_some_and(|row| row.unsent && row.shape != Shape::Found);
        let steps_back = thread.is_some_and(|row| row.recedes && row.status.is_some_and(|status| matches!(status, Status::Working | Status::Goal | Status::SettingUp)));
        let is_surface = row.takes_focus() && !matches!(&*row, Row::Empty { .. });
        let tint = match &*row {
            Row::Group(group) => group.tint,
            Row::Thread(thread) => thread.tint,
            _ => None,
        };
        let background = match () {
            _ if is_open => Some(colors.list_active),
            _ if is_selected => Some(colors.primary.opacity(0.14)),
            _ if is_unsent => Some(Hsla::from(rgb(0xfe9a00)).opacity(if self.hovered { 0.08 } else { 0.04 })),
            _ if self.hovered && is_surface => Some(colors.list_hover),
            _ => tint.map(|index| icon::color(index, cx.theme().is_dark()).opacity(if cx.theme().is_dark() { 0.10 } else { 0.08 })),
        };
        let border = if is_open { look.row_active_border } else if is_selected { colors.primary.opacity(0.35) } else { transparent_black() };
        let expanded = match &*row {
            Row::Group(row) => Some(!row.collapsed),
            Row::Shelf { open, count, .. } if *count > 0 => Some(*open),
            Row::Folder(row) => Some(!row.closed),
            _ => None,
        };
        let grouped = thread.filter(|row| row.shape == Shape::Grouped);
        let sidebar = self.sidebar.clone();
        let surface = div()
            .id("row")
            .role(Role::ListItem)
            .aria_label(row.label())
            .when(is_selected || is_open, |surface| surface.aria_selected(true))
            .when_some(expanded, |surface, expanded| surface.aria_expanded(expanded))
            .track_focus(&self.focus)
            .w_full()
            .h(px(height))
            .rounded(px(6.))
            .border_1()
            .border_color(border)
            .when_some(background, |surface, color| surface.bg(color))
            .when(steps_back && !self.hovered, |surface| surface.opacity(0.7))
            .when(row.takes_focus(), |surface| surface.cursor_pointer().focus_visible(|surface| surface.border_color(colors.ring).shadow(vec![BoxShadow { color: colors.ring, offset: point(px(0.), px(0.)), blur_radius: px(0.), spread_radius: px(1.), inset: true }])))
            .on_any_mouse_down({
                let sidebar = sidebar.clone();
                move |_, _, cx| drop(sidebar.update(cx, |sidebar, cx| sidebar.hide_card(cx)))
            })
            .on_hover(cx.listener(|this, hovered: &bool, _, cx| {
                if this.hovered != *hovered {
                    this.hovered = *hovered;
                    cx.notify();
                    let key = this.row.key();
                    let _ = this.sidebar.update(cx, |sidebar, cx| sidebar.hovered(key, *hovered, cx));
                }
            }))
            .child(content);
        let clicked = row.key();
        let surface = surface.on_click(move |event, window, cx| {
            let _ = sidebar.update(cx, |sidebar, cx| sidebar.press(&clicked, event.modifiers(), window, cx));
        });
        let dragged = match &*row {
            Row::Folder(row) if row.draggable => Some(row.label.clone()),
            Row::Thread(row) if row.may_change && row.shape != Shape::Found && row.section != Section::Working => Some(row.title.clone()),
            Row::Group(row) if row.section != Section::Snoozed && row.section != Section::Settled => Some(row.name.clone()),
            _ => None,
        };
        let sidebar = self.sidebar.clone();
        let surface = surface.when_some(dragged, |surface, title| {
            let dragged = Dragged { key: row.key(), title, sidebar: sidebar.clone() };
            surface.on_drag(dragged, move |dragged, _, _, cx| {
                let _ = sidebar.update(cx, |sidebar, cx| sidebar.start_drag(dragged, cx));
                cx.new(|_| dragged.clone())
            })
        });
        let sidebar = self.sidebar.clone();
        let surface = if let Row::Folder(folder) = &*row {
            let (over, target) = (folder.key.clone(), folder.key.clone());
            surface.drag_over::<Dragged>(move |style, drag, _, cx| if drag.over(&over, cx) { style.bg(colors.primary.opacity(0.15)) } else { style })
                .on_drop(move |drag: &Dragged, window, cx| drag.drop_on(&target, window, cx))
        } else { surface };
        let menu_row = row.clone();
        let has_menu = matches!(&*row, Row::Thread(_) | Row::Group(_) | Row::Folder(_));
        let surface = if has_menu {
            surface
                .context_menu(move |menu, window, cx| match (sidebar.upgrade(), &*menu_row) {
                    (Some(sidebar), Row::Thread(row)) => menu::for_row(menu, row, &sidebar, window, cx),
                    (Some(sidebar), Row::Group(row)) => menu::for_group(menu, row, &sidebar, window, cx),
                    (Some(sidebar), Row::Folder(row)) => menu::for_folder(menu, &row.key, &sidebar, cx),
                    _ => menu,
                })
                .into_any_element()
        } else {
            surface.into_any_element()
        };
        // A line beside a group's threads, with a branch to each, which ends with the last of them.
        let rail = grouped.map(|row| {
            let color = colors.sidebar_foreground.opacity(if row.in_open_group { 0.4 } else { 0.2 });
            let branch = div().w(px(8.)).h(px(18.)).rounded_bl(px(4.)).border_l_1().border_b_1().border_color(color);
            v_flex().absolute().left(px(20.)).top_0().h_full().child(branch).when(!row.ends_group, |rail| rail.child(div().flex_1().w(px(1.)).bg(color)))
        });
        div().relative().size_full().px_2().pt(px(above)).when(grouped.is_some(), |row| row.pl(px(28.))).children(rail).child(surface).into_any_element()
    }
}
