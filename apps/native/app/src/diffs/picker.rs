//! A list to choose from, with a field that narrows it. Used for what to compare.
use gpui_kit::{
    assets::IconName,
    component::{
        ActiveTheme as _, Icon, Sizable as _,
        h_flex,
        input::{Input, InputEvent, InputState},
        v_flex,
    },
    prelude::FluentBuilder as _,
    *,
};

actions!(diff_picker, [Up, Down, Choose, Close]);

pub(super) fn init(cx: &mut App) {
    crate::keys::local("DiffPicker.Up.up", "arrowup", "DiffPicker", Up, cx);
    crate::keys::local("DiffPicker.Down.down", "arrowdown", "DiffPicker", Down, cx);
    crate::keys::local("DiffPicker.Choose.enter", "enter", "DiffPicker", Choose, cx);
    crate::keys::local("DiffPicker.Close.escape", "escape", "DiffPicker", Close, cx);
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Entry<T> {
    /// None for a heading, or for words such as "Loading commits...".
    pub value: Option<T>,
    pub label: SharedString,
    pub detail: SharedString,
    pub is_chosen: bool,
    pub is_heading: bool,
}

pub enum PickerEvent<T> {
    Search(SharedString),
    Chosen(T),
    Closed,
}

pub struct Picker<T> {
    entries: Vec<Entry<T>>,
    at: usize,
    pub input: Entity<InputState>,
    label: SharedString,
    scroll: ScrollHandle,
}

impl<T: Clone + 'static> EventEmitter<PickerEvent<T>> for Picker<T> {}

impl<T: Clone + 'static> Picker<T> {
    pub fn new(label: &'static str, placeholder: &'static str, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let input = cx.new(|cx| InputState::new(window, cx).placeholder(placeholder));
        cx.subscribe(&input, |this, _, event, cx| {
            if matches!(event, InputEvent::Change) {
                cx.emit(PickerEvent::Search(this.input.read(cx).value()));
                this.at = 0;
                this.scroll.scroll_to_top_of_item(0);
                cx.notify();
            }
        })
        .detach();
        input.update(cx, |input, cx| input.focus(window, cx));
        Picker { entries: vec![], at: 0, input, label: label.into(), scroll: ScrollHandle::new() }
    }

    pub fn set(&mut self, entries: Vec<Entry<T>>, cx: &mut Context<Self>) {
        if self.entries.is_empty() {
            self.at = entries.iter().filter(|entry| entry.value.is_some()).position(|entry| entry.is_chosen).unwrap_or(0);
        }
        self.entries = entries;
        cx.notify();
    }

    /// What the typed words leave, headings without entries gone.
    fn shown(&self, cx: &App) -> Vec<Entry<T>> {
        let query = self.input.read(cx).value().trim().to_lowercase();
        let fits = |entry: &Entry<T>| query.is_empty() || entry.value.is_some() && (entry.label.to_lowercase().contains(&query) || entry.detail.to_lowercase().starts_with(&query));
        let mut shown: Vec<Entry<T>> = Vec::new();
        for entry in &self.entries {
            if entry.is_heading {
                shown.push(entry.clone());
            } else if fits(entry) {
                shown.push(entry.clone());
            }
        }
        let keeps: Vec<bool> = shown.iter().enumerate().map(|(index, entry)| !entry.is_heading || shown.get(index + 1).is_some_and(|next| !next.is_heading)).collect();
        shown.into_iter().zip(keeps).filter(|(_, keeps)| *keeps).map(|(entry, _)| entry).collect()
    }

    fn step(&mut self, by: isize, cx: &mut Context<Self>) {
        let shown = self.shown(cx);
        let count = shown.iter().filter(|entry| entry.value.is_some()).count();
        if count > 0 {
            self.at = (self.at.min(count - 1) as isize + by).rem_euclid(count as isize) as usize;
            let row = shown.iter().enumerate().filter(|(_, entry)| entry.value.is_some()).nth(self.at).map_or(0, |(row, _)| row);
            self.scroll.scroll_to_item(row);
            cx.notify();
        }
    }

    fn choose(&mut self, cx: &mut Context<Self>) {
        if let Some(value) = self.shown(cx).into_iter().filter_map(|entry| entry.value).nth(self.at) {
            cx.emit(PickerEvent::Chosen(value));
        }
    }
}

impl<T: Clone + 'static> Render for Picker<T> {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let colors = cx.theme().colors;
        let mut place = 0;
        let rows: Vec<AnyElement> = self
            .shown(cx)
            .into_iter()
            .enumerate()
            .map(|(index, entry)| {
                let Some(value) = entry.value else {
                    let row = div().px_2().text_xs().text_color(colors.muted_foreground).child(entry.label);
                    return if entry.is_heading { row.pt_2().pb_1().font_weight(FontWeight::MEDIUM).into_any_element() } else { row.py_1().into_any_element() };
                };
                let is_active = place == self.at;
                place += 1;
                h_flex()
                    .id(("choice", index))
                    .test_support()
                    .role(Role::ListBoxOption)
                    .aria_label(format!("{} {}", entry.label, entry.detail))
                    .aria_selected(entry.is_chosen)
                    .flex_none()
                    .gap_2()
                    .h(px(28.))
                    .px_2()
                    .rounded(px(6.))
                    .text_sm()
                    .cursor_pointer()
                    .when(is_active, |row| row.bg(colors.accent))
                    .hover(|row| row.bg(colors.accent))
                    .on_click(cx.listener(move |_, _, _, cx| cx.emit(PickerEvent::Chosen(value.clone()))))
                    .child(div().w(px(14.)).flex_none().when(entry.is_chosen, |mark| mark.child(Icon::new(IconName::Check).size(px(14.)))))
                    .child(div().flex_1().min_w_0().truncate().child(entry.label))
                    .child(div().flex_none().text_xs().text_color(colors.muted_foreground).child(entry.detail))
                    .into_any_element()
            })
            .collect();
        let is_empty = rows.is_empty();
        v_flex()
            .key_context("DiffPicker")
            .w(px(340.))
            .gap_1()
            .on_action(cx.listener(|this, _: &Up, _, cx| this.step(-1, cx)))
            .on_action(cx.listener(|this, _: &Down, _, cx| this.step(1, cx)))
            .on_action(cx.listener(|this, _: &Choose, _, cx| this.choose(cx)))
            .on_action(cx.listener(|_, _: &Close, _, cx| cx.emit(PickerEvent::Closed)))
            .child(Input::new(&self.input).small().aria_label(self.label.clone()))
            .child(
                v_flex()
                    .id("choices")
                    .role(Role::ListBox)
                    .aria_label(self.label.clone())
                    .max_h(px(340.))
                    .overflow_y_scroll()
                    .track_scroll(&self.scroll)
                    .children(rows)
                    .when(is_empty, |list| list.child(div().px_2().py_2().text_xs().text_color(colors.muted_foreground).child("Nothing matches."))),
            )
    }
}
