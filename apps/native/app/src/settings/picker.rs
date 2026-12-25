//! A list to choose from in a dialog, with a search field: models, projects and environments.
use gpui_kit::{
    assets::IconName,
    component::{ActiveTheme as _, Icon, Sizable as _, WindowExt as _, h_flex, input::{Input, InputEvent, InputState}, v_flex},
    prelude::FluentBuilder as _,
    *,
};

actions!(settings_picker, [Next, Previous, Choose]);

pub fn init(cx: &mut App) {
    crate::keys::local("settings:Next", "arrowdown", "SettingsPicker", Next, cx);
    crate::keys::local("settings:Previous", "arrowup", "SettingsPicker", Previous, cx);
    crate::keys::local("settings:Choose", "enter", "SettingsPicker", Choose, cx);
}

#[derive(Clone)]
pub struct Entry {
    pub value: String,
    pub title: SharedString,
    pub second: SharedString,
    /// Why it cannot be chosen.
    pub refused: Option<SharedString>,
}

impl Entry {
    pub fn new(value: &str, title: &str) -> Self {
        Self { value: value.into(), title: title.to_owned().into(), second: "".into(), refused: None }
    }

    pub fn second(mut self, second: &str) -> Self {
        self.second = second.to_owned().into();
        self
    }

    pub fn refused(mut self, why: Option<String>) -> Self {
        self.refused = why.map(Into::into);
        self
    }
}

type Picked = std::rc::Rc<dyn Fn(String, &mut Window, &mut App)>;

struct Picker {
    entries: Vec<Entry>,
    current: Option<String>,
    query: Entity<InputState>,
    shown: Vec<usize>,
    marked: usize,
    scroll: UniformListScrollHandle,
    pick: Picked,
    _typing: Subscription,
}

/// `pick` gets the value of the entry the user chose.
pub fn open(title: impl Into<SharedString>, entries: Vec<Entry>, current: Option<String>, pick: impl Fn(String, &mut Window, &mut App) + 'static, window: &mut Window, cx: &mut App) {
    let title: SharedString = title.into();
    let query = cx.new(|cx| InputState::new(window, cx).placeholder("Search"));
    let current = Some(current.unwrap_or_default());
    let picker = cx.new(|cx: &mut Context<Picker>| {
        let typing = cx.subscribe(&query, |this: &mut Picker, _, event, cx| if matches!(event, InputEvent::Change) {
            this.filter(cx);
        });
        let marked = entries.iter().position(|entry| Some(&entry.value) == current.as_ref()).unwrap_or(0);
        Picker { shown: (0..entries.len()).collect(), entries, current, query: query.clone(), marked, scroll: UniformListScrollHandle::new(), pick: std::rc::Rc::new(pick), _typing: typing }
    });
    picker.read(cx).scroll.scroll_to_item(picker.read(cx).marked, ScrollStrategy::Center);
    let starts = std::cell::Cell::new(true);
    window.open_dialog(cx, move |dialog, window, cx| {
        if starts.replace(false) {
            query.focus_handle(cx).focus(window, cx);
        }
        dialog.title(title.clone()).w(px(460.)).child(picker.clone())
    });
}

impl Picker {
    fn filter(&mut self, cx: &mut Context<Self>) {
        let query = self.query.read(cx).value().to_lowercase();
        let words: Vec<&str> = query.split_whitespace().collect();
        let fits = |entry: &Entry| {
            let text = format!("{} {} {}", entry.title, entry.second, entry.value).to_lowercase();
            words.iter().all(|word| text.contains(word))
        };
        self.shown = (0..self.entries.len()).filter(|index| fits(&self.entries[*index])).collect();
        self.marked = 0;
        self.scroll.scroll_to_item(0, ScrollStrategy::Top);
        cx.notify();
    }

    fn mark(&mut self, step: isize, cx: &mut Context<Self>) {
        self.marked = self.marked.saturating_add_signed(step).min(self.shown.len().saturating_sub(1));
        self.scroll.scroll_to_item(self.marked, ScrollStrategy::Nearest);
        cx.notify();
    }

    fn choose(&mut self, at: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(entry) = self.shown.get(at).map(|index| &self.entries[*index]).filter(|entry| entry.refused.is_none()) else { return };
        let (pick, value) = (self.pick.clone(), entry.value.clone());
        window.close_dialog(cx);
        // The view that opened this may be the one being updated.
        window.defer(cx, move |window, cx| pick(value, window, cx));
    }
}

impl Render for Picker {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let colors = cx.theme().colors;
        let row = if self.entries.iter().any(|entry| !entry.second.is_empty() || entry.refused.is_some()) { 46. } else { 34. };
        let height = (self.shown.len().max(1) as f32 * row).min(360.);
        let view = cx.entity();
        let list = uniform_list("choices", self.shown.len(), move |range, _, cx| {
            view.update(cx, |this, cx| {
                range
                    .map(|at| {
                        let entry = this.entries[this.shown[at]].clone();
                        let is_current = Some(&entry.value) == this.current.as_ref();
                        let second = entry.refused.clone().unwrap_or(entry.second.clone());
                        h_flex()
                            .id(at)
                            .role(Role::ListBoxOption)
                            .aria_selected(is_current)
                            .aria_label(if second.is_empty() { entry.title.clone() } else { format!("{}, {second}", entry.title).into() })
                            .w_full()
                            .h(px(row))
                            .px_2()
                            .gap_2()
                            .rounded(px(6.))
                            .when(at == this.marked, |item| item.bg(colors.accent))
                            .when(entry.refused.is_some(), |item| item.opacity(0.55))
                            .child(v_flex().flex_1().min_w_0().text_sm().child(div().truncate().child(entry.title)).when(!second.is_empty(), |lines| lines.child(div().text_xs().text_color(colors.muted_foreground).truncate().child(second))))
                            .when(is_current, |item| item.child(Icon::new(IconName::Check).size_4()))
                            .on_mouse_move(cx.listener(move |this, _, _, cx| if this.marked != at {
                                this.marked = at;
                                cx.notify();
                            }))
                            .on_click(cx.listener(move |this, _, window, cx| this.choose(at, window, cx)))
                    })
                    .collect::<Vec<_>>()
            })
        });
        v_flex()
            .key_context("SettingsPicker")
            .capture_action(cx.listener(|this, _: &Next, _, cx| this.mark(1, cx)))
            .capture_action(cx.listener(|this, _: &Previous, _, cx| this.mark(-1, cx)))
            .capture_action(cx.listener(|this, _: &Choose, window, cx| this.choose(this.marked, window, cx)))
            .gap_2()
            .child(Input::new(&self.query).small().aria_label("Search"))
            .child(if self.shown.is_empty() {
                div().h(px(row)).px_2().text_sm().text_color(colors.muted_foreground).child("No matches found.").into_any_element()
            } else {
                list.track_scroll(&self.scroll).h(px(height)).into_any_element()
            })
    }
}
