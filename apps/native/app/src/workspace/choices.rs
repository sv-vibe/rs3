//! A searchable list of choices in a popover or dialog, for whoever owns it to fill.
use gpui_kit::{
    assets::IconName,
    component::{
        ActiveTheme as _, Icon, IndexPath, h_flex,
        list::{ListDelegate, ListItem, ListState},
        v_flex,
    },
    prelude::FluentBuilder as _,
    *,
};
use std::rc::Rc;

#[derive(Clone, Default)]
pub struct Choice {
    pub label: SharedString,
    /// A second line.
    pub detail: Option<SharedString>,
    /// A short word at the end of the row.
    pub badge: Option<SharedString>,
    pub icon: Option<IconName>,
    pub checked: bool,
    pub disabled: bool,
}

pub enum Asked {
    Search(String),
    Pick(usize),
    More,
    Close,
}

type Ask = Rc<dyn Fn(Asked, &mut Window, &mut App)>;

pub struct Choices {
    pub rows: Vec<Choice>,
    /// Shown without rows.
    pub empty: SharedString,
    pub has_more: bool,
    cursor: Option<IndexPath>,
    ask: Ask,
}

impl Choices {
    /// `ask` hears what the user does, once the list itself is done with it.
    pub fn new(empty: impl Into<SharedString>, ask: impl Fn(Asked, &mut Window, &mut App) + 'static, window: &mut Window, cx: &mut App) -> Entity<ListState<Self>> {
        let choices = Self { rows: vec![], empty: empty.into(), has_more: false, cursor: None, ask: Rc::new(ask) };
        cx.new(|cx| ListState::new(choices, window, cx).searchable(true))
    }

    /// Fills the list, and points Enter at its first usable row if `leads`.
    pub fn show(list: &Entity<ListState<Self>>, rows: Vec<Choice>, empty: SharedString, leads: bool, window: &mut Window, cx: &mut App) {
        list.update(cx, |list, cx| {
            let first = rows.iter().position(|row| !row.disabled).filter(|_| leads);
            let held = list.delegate_mut();
            (held.rows, held.empty) = (rows, empty);
            list.set_selected_index(first.map(IndexPath::new), window, cx);
            cx.notify();
        });
    }

    fn ask(&self, asked: Asked, window: &mut Window, cx: &mut App) {
        let ask = self.ask.clone();
        window.defer(cx, move |window, cx| ask(asked, window, cx));
    }
}

impl ListDelegate for Choices {
    type Item = ListItem;

    fn items_count(&self, _: usize, _: &App) -> usize {
        self.rows.len()
    }

    fn is_item_disabled(&self, ix: IndexPath, _: &App) -> bool {
        self.rows.get(ix.row).is_some_and(|row| row.disabled)
    }

    fn item_accessibility_label(&self, ix: IndexPath, _: &App) -> Option<SharedString> {
        let row = self.rows.get(ix.row)?;
        let parts = [Some(&row.label), row.badge.as_ref(), row.detail.as_ref()];
        Some(parts.into_iter().flatten().map(|part| part.to_string()).collect::<Vec<_>>().join(", ").into())
    }

    fn perform_search(&mut self, query: &str, window: &mut Window, cx: &mut Context<ListState<Self>>) -> Task<()> {
        self.ask(Asked::Search(query.to_owned()), window, cx);
        Task::ready(())
    }

    fn render_item(&mut self, ix: IndexPath, _: &mut Window, cx: &mut Context<ListState<Self>>) -> Option<ListItem> {
        let row = self.rows.get(ix.row)?.clone();
        let muted = cx.theme().muted_foreground;
        let words = v_flex().flex_1().min_w_0().child(div().truncate().child(row.label)).children(row.detail.map(|detail| div().truncate().text_xs().text_color(muted).child(detail)));
        let line = h_flex()
            .w_full()
            .gap_2()
            .children(row.icon.map(|icon| Icon::new(icon).size_4().flex_none().text_color(muted)))
            .child(words)
            .children(row.badge.map(|badge| div().flex_none().text_xs().text_color(muted).child(badge)))
            .when(row.checked, |line| line.child(Icon::new(IconName::Check).size_4().flex_none()));
        let is_marked = self.cursor == Some(ix);
        Some(ListItem::new(ix).selected(is_marked).when(is_marked, |item| item.bg(cx.theme().accent)).disabled(row.disabled).px_2().py(px(5.)).rounded(px(6.)).text_sm().child(line))
    }

    fn render_empty(&mut self, _: &mut Window, cx: &mut Context<ListState<Self>>) -> impl IntoElement {
        div().p_3().text_sm().text_color(cx.theme().muted_foreground).child(self.empty.clone())
    }

    fn set_selected_index(&mut self, ix: Option<IndexPath>, _: &mut Window, _: &mut Context<ListState<Self>>) {
        self.cursor = ix;
    }

    fn confirm(&mut self, _: bool, window: &mut Window, cx: &mut Context<ListState<Self>>) {
        if let Some(ix) = self.cursor.filter(|ix| self.rows.get(ix.row).is_some_and(|row| !row.disabled)) {
            self.ask(Asked::Pick(ix.row), window, cx);
        }
    }

    fn cancel(&mut self, window: &mut Window, cx: &mut Context<ListState<Self>>) {
        self.ask(Asked::Close, window, cx);
    }

    fn has_more(&self, _: &App) -> bool {
        self.has_more
    }

    fn load_more(&mut self, window: &mut Window, cx: &mut Context<ListState<Self>>) {
        // The owner sets it again with the next page.
        if std::mem::take(&mut self.has_more) {
            self.ask(Asked::More, window, cx);
        }
    }
}
