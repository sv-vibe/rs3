//! The rows of the merge request and issue lists, and the views saved of them.
use super::widgets::{ago, avatar, keep, kept, label, stat};
use crate::{live::Live, settings::look::{self, Sizes as _}};
use gpui_kit::{
    assets::IconName,
    component::{
        ActiveTheme as _, Icon, IndexPath, Selectable, Sizable as _, WindowExt as _,
        button::{Button, ButtonVariants as _},
        dialog::{DialogAction, DialogButtonProps, DialogClose, DialogFooter},
        h_flex,
        input::{Input, InputState},
        list::{ListDelegate, ListItem, ListState},
        menu::{ContextMenuExt as _, DropdownMenu as _, PopupMenu, PopupMenuItem},
        v_flex,
    },
    prelude::FluentBuilder as _,
    *,
};
use rs3_wire::generated::IssueLabel as Label;
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use std::{cell::Cell, rc::Rc};

pub struct Line {
    pub key: SharedString,
    pub icon: IconName,
    pub tone: Hsla,
    /// What the icon says.
    pub state: &'static str,
    pub title: SharedString,
    pub number: SharedString,
    pub author: SharedString,
    /// The repository, and the server where there are several.
    pub places: Vec<SharedString>,
    pub labels: Vec<Label>,
    pub stat: (i64, i64),
    /// Who an issue is assigned to.
    pub people: Vec<SharedString>,
    pub comments: i64,
    pub status: Option<(IconName, SharedString, Hsla)>,
    pub at: String,
}

impl Line {
    fn said(&self) -> String {
        let status = self.status.iter().map(|(_, status, _)| status.to_string());
        let people = (!self.people.is_empty()).then(|| format!("assigned to {}", self.people.join(", ")));
        let comments = (self.comments > 0).then(|| super::widgets::plural(self.comments as usize, "comment"));
        let parts = [self.number.to_string(), self.state.into(), self.author.to_string(), self.places.join(" on ")].into_iter().chain(status).chain(people).chain(comments);
        format!("{} {}, updated {}", self.title, parts.collect::<Vec<_>>().join(", "), ago(&self.at))
    }
}

/// Rows under one heading. Without a title they stand alone.
pub struct Section {
    pub icon: AnyIcon,
    pub title: SharedString,
    /// What follows the title in place of the number of rows.
    pub detail: SharedString,
    pub lines: Vec<Line>,
}

pub enum AnyIcon {
    Named(IconName),
    GitLab,
}

pub enum Event {
    Open(SharedString),
    More,
}

pub type RowMenu = Rc<dyn Fn(PopupMenu, SharedString, &mut Window, &mut Context<PopupMenu>) -> PopupMenu>;

pub struct Lines {
    pub sections: Vec<Section>,
    /// The button under the last row.
    pub more: Option<(SharedString, bool)>,
    pub note: Option<SharedString>,
    menu: RowMenu,
    cursor: Option<IndexPath>,
}

impl EventEmitter<Event> for ListState<Lines> {}

impl Lines {
    pub fn new(menu: RowMenu) -> Self {
        Self { sections: vec![], more: None, note: None, menu, cursor: None }
    }

    fn at(&self, ix: IndexPath) -> Option<&Line> {
        self.sections.get(ix.section)?.lines.get(ix.row)
    }
}

impl ListDelegate for Lines {
    type Item = LineRow;

    fn sections_count(&self, _: &App) -> usize {
        self.sections.len()
    }

    fn items_count(&self, section: usize, _: &App) -> usize {
        self.sections.get(section).map_or(0, |section| section.lines.len())
    }

    fn item_accessibility_label(&self, ix: IndexPath, _: &App) -> Option<SharedString> {
        self.at(ix).map(|line| line.said().into())
    }

    fn render_section_header(&mut self, section: usize, _: &mut Window, cx: &mut Context<ListState<Self>>) -> Option<impl IntoElement> {
        let Section { icon, title, detail, lines } = self.sections.get(section)?;
        let colors = cx.theme().colors;
        let counts = detail.is_empty();
        let icon = match icon {
            AnyIcon::Named(icon) => Icon::new(icon.clone()).size(px(14.)).flex_none().into_any_element(),
            AnyIcon::GitLab => super::widgets::gitlab(px(14.)).into_any_element(),
        };
        (!title.is_empty()).then(|| {
            h_flex()
                .w_full()
                .gap(px(if counts { 8. } else { 6. }))
                .px_3()
                .pt_3()
                .pb_1()
                .text_xs()
                .font_weight(FontWeight::MEDIUM)
                .text_color(colors.muted_foreground.opacity(if counts { 0.7 } else { 1. }))
                .child(icon)
                .child(div().flex_none().child(title.clone()))
                .when(counts, |head| head.child(div().flex_none().text_color(colors.muted_foreground.opacity(0.5)).child(lines.len().to_string())).child(div().flex_1().h(px(1.)).bg(colors.border)))
                .when(!counts, |head| head.child(div().min_w_0().truncate().font_weight(FontWeight::NORMAL).child(detail.clone())))
        })
    }

    fn render_section_footer(&mut self, section: usize, _: &mut Window, cx: &mut Context<ListState<Self>>) -> Option<impl IntoElement> {
        if section + 1 != self.sections.len() {
            return None;
        }
        let button = self.more.clone().map(|(text, busy)| Button::new("more").outline().sm().label(text).loading(busy).on_click(cx.listener(|_, _, _, cx| cx.emit(Event::More))));
        let note = self.note.clone().map(|note| div().text_xs().text_color(cx.theme().muted_foreground).child(note));
        Some(v_flex().w_full().items_center().gap_1().py_4().children(button).children(note))
    }

    fn render_item(&mut self, ix: IndexPath, _: &mut Window, cx: &mut Context<ListState<Self>>) -> Option<LineRow> {
        let line = self.at(ix)?;
        let colors = cx.theme().colors;
        let faint = colors.muted_foreground;
        let small = px(11.);
        let shown = line.labels.iter().take(3).map(|held| label(held, cx).h(px(16.)).px(px(6.)).text_size(px(10.))).collect::<Vec<_>>();
        let hidden = line.labels.len().saturating_sub(3);
        let status = line.status.clone().map(|(icon, text, tone)| h_flex().flex_none().gap_1().child(Icon::new(icon).size(px(12.)).flex_none().text_color(tone)).child(text));
        let people = line.people.iter().take(3).enumerate().map(|(index, name)| avatar(name, cx).size(px(16.)).when(index > 0, |face| face.ml(px(-4.))));
        // Its menu covers the right end while the pointer is on the row.
        let (group, is_marked) = (group(&line.key), self.cursor == Some(ix));
        let covered = move |end: Div| end.flex_none().when(is_marked, |end| end.opacity(0.)).group_hover(group.clone(), |end| end.opacity(0.));
        let end = h_flex()
            .gap(px(6.))
            .children(stat(line.stat.0, line.stat.1, cx).map(|stat| stat.font_family(cx.theme().mono_font_family.clone()).text_size(small)))
            .when(!line.people.is_empty(), |row| row.child(h_flex().flex_none().children(people)))
            .when(line.comments > 0, |row| row.child(h_flex().flex_none().gap(px(2.)).text_size(small).child(Icon::new(IconName::MessageSquare).size(px(12.))).child(line.comments.to_string())));
        let first = h_flex()
            .w_full()
            .h(px(20.))
            .gap(px(6.))
            .min_w_0()
            .child(div().min_w_0().truncate().text_sm().child(line.title.clone()))
            .child(div().flex_none().font_family(cx.theme().mono_font_family.clone()).text_xs().text_color(faint).child(line.number.clone()))
            .child(div().flex_1())
            .child(covered(end));
        let second = h_flex()
            .w_full()
            .h(px(17.))
            .gap(px(6.))
            .min_w_0()
            .overflow_hidden()
            .text_size(small)
            .text_color(faint)
            .child(h_flex().flex_none().gap_1().child(avatar(&line.author, cx).size(px(14.)).text_size(px(8.))).child(line.author.clone()))
            .children(line.places.iter().map(|place| div().min_w_0().truncate().child(place.clone())))
            .children(shown)
            .when(hidden > 0, |row| row.child(format!("+{hidden}")))
            .child(div().flex_1())
            .child(h_flex().flex_none().gap_2().pl_2().children(status).child(covered(div().child(ago(&line.at)))));
        let item = ListItem::new(ix).selected(self.cursor == Some(ix)).h(px(56.)).px_3().py(px(9.5)).rounded(px(6.)).child(
            h_flex()
                .w_full()
                .items_start()
                .gap_2()
                .child(Icon::new(line.icon.clone()).size_4().flex_none().mt(px(3.)).text_color(line.tone))
                .child(v_flex().flex_1().min_w_0().child(first).child(second)),
        );
        Some(LineRow { item, key: line.key.clone(), title: line.title.clone(), menu: self.menu.clone(), is_first: ix.row == 0 })
    }

    fn render_empty(&mut self, _: &mut Window, _: &mut Context<ListState<Self>>) -> impl IntoElement {
        div()
    }

    fn set_selected_index(&mut self, ix: Option<IndexPath>, _: &mut Window, _: &mut Context<ListState<Self>>) {
        self.cursor = ix;
    }

    fn confirm(&mut self, _: bool, _: &mut Window, cx: &mut Context<ListState<Self>>) {
        if let Some(line) = self.cursor.and_then(|ix| self.at(ix)) {
            cx.emit(Event::Open(line.key.clone()));
        }
    }
}

fn group(key: &str) -> SharedString {
    format!("line-{key}").into()
}

/// A row with its menu, under a button and the right mouse button.
#[derive(IntoElement)]
pub struct LineRow {
    item: ListItem,
    key: SharedString,
    title: SharedString,
    menu: RowMenu,
    is_first: bool,
}

impl Selectable for LineRow {
    fn selected(mut self, selected: bool) -> Self {
        self.item = Selectable::selected(self.item, selected);
        self
    }

    fn is_selected(&self) -> bool {
        Selectable::is_selected(&self.item)
    }
}

impl RenderOnce for LineRow {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let is_selected = self.is_selected();
        let LineRow { item, key, title, menu, is_first } = self;
        let (more, held) = (menu.clone(), key.clone());
        let actions = Button::new("row-menu").sm().w(px(28.)).p_0().bg(cx.theme().popover).border_1().border_color(cx.theme().border).icon(IconName::Ellipsis).accessibility_label(format!("Actions for {title}")).dropdown_menu_with_anchor(Anchor::TopRight, move |built, window, cx| more(built, held.clone(), window, cx));
        let group = group(&key);
        v_flex()
            .id(ElementId::Name(group.clone()))
            .group(group.clone())
            .w_full()
            .relative()
            .child(div().w_full().h(px(1.)).when(!is_first, |line| line.bg(cx.theme().border)))
            .child(item)
            .child(div().absolute().right_2().top(px(15.)).when(!is_selected, |button| button.opacity(0.).group_hover(group, |button| button.opacity(1.))).child(actions))
            .context_menu(move |built, window, cx| menu(built, key.clone(), window, cx))
    }
}

/// A button over a list: an icon, a word, and the number of things chosen under it.
pub fn tool(id: &'static str, icon: IconName, label: impl Into<SharedString>, count: usize, cx: &App) -> Button {
    let colors = cx.theme().colors;
    let label = label.into();
    Button::new(id)
        .outline()
        .small()
        .h(px(32.))
        .when(label.is_empty(), |button| button.w(px(32.)).p_0())
        .when(!label.is_empty(), |button| button.px(px(11.)))
        .bg(look::fill(cx))
        .border_color(colors.input)
        .child(
            h_flex()
                .gap_2()
                .text_sm()
                .font_weight(FontWeight::MEDIUM)
                .child(Icon::new(icon).size_4().flex_none().text_color(colors.foreground.opacity(0.8)))
                .when(!label.is_empty(), |inner| inner.child(div().max_w(px(180.)).truncate().child(label)))
                .when(count > 0, |inner| inner.child(div().px(px(6.)).rounded_full().bg(colors.muted).text_xs().font_weight(FontWeight::NORMAL).text_color(colors.muted_foreground).child(count.to_string()))),
        )
}

/// The page of a list: the search field and its buttons, then what was found.
pub fn page(search: &Entity<InputState>, label: &'static str, tools: Vec<AnyElement>, cx: &App) -> Div {
    let field = Input::new(search).small().min_h(px(34.)).text_sm().prefix(look::magnifier(cx)).cleanable(true).aria_label(label);
    v_flex()
        .size_full()
        .max_w(px(1152.))
        .mx_auto()
        .px_6()
        .pt_6()
        .gap_1()
        .child(h_flex().flex_none().w_full().pb_2().gap_2().flex_wrap().child(div().flex_1().min_w(px(192.)).child(field)).child(h_flex().flex_wrap().gap_2().children(tools)))
}

/// A page with nothing to list. Buttons are its further children.
pub fn nothing(mark: impl IntoElement, title: impl Into<SharedString>, text: impl Into<SharedString>, cx: &App) -> Div {
    let (title, text) = (title.into(), text.into());
    // Two lines of about the same length read better than a full one and a word.
    let width = text.chars().count() as f32 * 7.;
    let width = if width > 384. { (width / (width / 384.).ceil() + 4.).min(384.) } else { 384. };
    v_flex()
        .size_full()
        .items_center()
        .justify_center()
        .gap_6()
        .px_6()
        .pt_6()
        // The web leaves this much below a page.
        .pb(px(64.))
        .child(mark)
        .child(
            v_flex()
                .items_center()
                .gap_1()
                .child(div().id("empty-title").role(Role::Heading).aria_level(2).aria_label(title.clone()).text_xl().line_height(px(28.)).font_weight(FontWeight::SEMIBOLD).text_center().child(title))
                .when(!text.is_empty(), |lines| lines.child(div().max_w(px(width)).text_sm().line_height(px(20.)).text_center().text_color(cx.theme().muted_foreground).child(text))),
        )
}

/// A list's filters under a name.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Saved<T> {
    pub name: String,
    pub view: T,
}

/// The views saved of one list on this machine, and which one is shown.
pub struct Views<T> {
    live: Entity<Live>,
    page: &'static str,
    pub saved: Vec<Saved<T>>,
    pub active: Option<usize>,
}

pub enum Choose<T> {
    Show(T),
    /// The saved views changed.
    Changed,
}

impl<T: Clone + PartialEq + Serialize + DeserializeOwned + 'static> Views<T> {
    pub fn new(live: Entity<Live>, page: &'static str, cx: &App) -> Self {
        let saved = serde_json::from_value(kept(&live, page, "views", cx)).unwrap_or_default();
        Self { live, page, saved, active: None }
    }

    /// What the list showed last, on this machine.
    pub fn last(&self, cx: &App) -> Option<T> {
        serde_json::from_value(kept(&self.live, self.page, "last", cx)).ok()
    }

    pub fn note(&self, view: &T, cx: &App) {
        keep(&self.live, self.page, "last".into(), serde_json::to_value(view).unwrap_or_default(), cx);
    }

    fn write(&self, cx: &App) {
        keep(&self.live, self.page, "views".into(), serde_json::to_value(&self.saved).unwrap_or_default(), cx);
    }

    pub fn is_changed(&self, view: &T) -> bool {
        self.active.and_then(|active| self.saved.get(active)).is_some_and(|saved| saved.view != *view)
    }
}

/// The button with the saved views. `at` finds them in the page, `now` is what the page shows, and
/// `choose` takes what was picked.
pub fn views_button<P: 'static, T: Clone + PartialEq + Serialize + DeserializeOwned + 'static>(
    views: &Views<T>,
    page: Entity<P>,
    at: fn(&mut P) -> &mut Views<T>,
    now: T,
    words: (&'static str, &'static str),
    choose: fn(&mut P, Choose<T>, &mut Window, &mut Context<P>),
    cx: &App,
) -> impl IntoElement + use<P, T> {
    let (active, changed) = (views.active, views.is_changed(&now));
    let names: Vec<String> = views.saved.iter().map(|saved| saved.name.clone()).collect();
    let label = active.and_then(|active| names.get(active)).map_or("Views".into(), |name| if changed { format!("{name}*") } else { name.clone() });
    tool("views", IconName::Bookmark, label, 0, cx).tooltip("Saved views").child(look::chevron(cx).size(px(12.))).dropdown_menu_with_anchor(Anchor::TopLeft, move |menu, _, _| {
        let act = {
            let page = page.clone();
            move |run: Rc<dyn Fn(&mut P, &mut Window, &mut Context<P>)>| {
                let page = page.clone();
                move |_: &ClickEvent, window: &mut Window, cx: &mut App| page.update(cx, |page, cx| run(page, window, cx))
            }
        };
        let shown = names.iter().enumerate().fold(menu, |menu, (index, name)| {
            menu.item(PopupMenuItem::new(name.clone()).icon(if active == Some(index) && !changed { IconName::Check } else { IconName::Bookmark }).on_click(act(Rc::new(move |page, window, cx| {
                let views = at(page);
                views.active = Some(index);
                if let Some(view) = views.saved.get(index).map(|saved| saved.view.clone()) {
                    choose(page, Choose::Show(view), window, cx);
                }
            }))))
        });
        let (saves, updates) = (now.clone(), now.clone());
        let shown = shown.when(!names.is_empty(), |menu| menu.separator()).item(PopupMenuItem::new("Save current view…").icon(IconName::Plus).on_click(act(Rc::new(move |_, window, cx| name_view(cx.entity(), at, None, saves.clone(), words, choose, window, cx)))));
        let Some(active) = active else { return shown };
        let held = now.clone();
        shown
            .when(changed, |menu| menu.item(PopupMenuItem::new("Update saved view").on_click(act(Rc::new(move |page, window, cx| {
                let views = at(page);
                if let Some(saved) = views.saved.get_mut(active) {
                    saved.view = updates.clone();
                }
                views.write(cx);
                choose(page, Choose::Changed, window, cx);
            })))))
            .item(PopupMenuItem::new("Rename view…").on_click(act(Rc::new(move |_, window, cx| name_view(cx.entity(), at, Some(active), held.clone(), words, choose, window, cx)))))
            .item(PopupMenuItem::new("Delete view").danger().on_click(act(Rc::new(move |page, window, cx| {
                let views = at(page);
                if active < views.saved.len() {
                    views.saved.remove(active);
                }
                views.active = None;
                views.write(cx);
                choose(page, Choose::Changed, window, cx);
            }))))
    })
}

#[expect(clippy::too_many_arguments)]
fn name_view<P: 'static, T: Clone + PartialEq + Serialize + DeserializeOwned + 'static>(
    page: Entity<P>,
    at: fn(&mut P) -> &mut Views<T>,
    renamed: Option<usize>,
    view: T,
    (kind, example): (&'static str, &'static str),
    choose: fn(&mut P, Choose<T>, &mut Window, &mut Context<P>),
    window: &mut Window,
    cx: &mut Context<P>,
) {
    // The page is being updated right now, and the dialog reads it.
    window.defer(cx, move |window, cx| {
        let old = page.update(cx, |page, _| renamed.and_then(|index| at(page).saved.get(index)).map(|saved| saved.name.clone()).unwrap_or_default());
        let input = cx.new(|cx| InputState::new(window, cx).placeholder(example).default_value(old));
        let starts = Cell::new(true);
        window.open_dialog(cx, move |dialog, window, cx| {
            if starts.replace(false) {
                input.focus_handle(cx).focus(window, cx);
            }
            let (page, view, value) = (page.clone(), view.clone(), input.clone());
            let footer = DialogFooter::new().child(DialogClose::new().child(Button::new("cancel").outline().label("Cancel"))).child(DialogAction::new().child(Button::new("save").primary().label("Save")));
            dialog
                .title(format!("{} {kind} view", if renamed.is_some() { "Rename" } else { "Save" }))
                .w(px(420.))
                .child(v_flex().gap_3().child(div().text_sm().text_color(cx.theme().muted_foreground).child("Save your search, filters, and sort order on this device.")).child(Input::new(&input).aria_label("View name")))
                .footer(footer)
                .button_props(DialogButtonProps::default().ok_text("Save").show_cancel(true))
                .on_ok(move |_, window, cx| {
                    let name = value.read(cx).value().trim().to_owned();
                    if name.is_empty() {
                        return false;
                    }
                    page.update(cx, |page, cx| {
                        let views = at(page);
                        match renamed.and_then(|index| views.saved.get_mut(index)) {
                            Some(saved) => saved.name = name,
                            None => {
                                views.saved.push(Saved { name, view: view.clone() });
                                views.active = Some(views.saved.len() - 1);
                            }
                        }
                        views.write(cx);
                        choose(page, Choose::Changed, window, cx);
                    });
                    true
                })
        });
    });
}
