//! The popup: models at the left, the chosen model's effort at the right, permissions below.
use super::{Choices, Favorite, Modes, Part, Picked, bolt, star};
use crate::{
    requests::{
        options::{Instance, Selection, choices, current, find_model, is_fast, reasoning, with_option},
        search,
    },
    theme,
};
use gpui_kit::{
    assets::IconName,
    component::{
        ActiveTheme as _, Disableable as _, FocusTrapElement as _, Icon, Sizable as _,
        button::{Button, ButtonVariants as _},
        h_flex,
        input::{Input, InputEvent, InputState},
        menu::{DropdownMenu as _, PopupMenuItem},
        switch::Switch,
        v_flex,
    },
    prelude::FluentBuilder as _,
    *,
};
use rs3_wire::generated::{ProviderOptionDescriptor as Descriptor, ServerProviderModel as Model};
use serde_json::Value;
use std::{collections::HashSet, ops::Range, rc::Rc};

/// How many models have a shortcut.
pub(super) const JUMPS: usize = 9;
const LIST: f32 = 346.;
const FOOTER: f32 = 45.;
const RAIL: f32 = 44.;
const MODELS: f32 = 316.;
const COLUMN: f32 = 192.;
/// A row and the gap below it.
const ROW: f32 = 34.;
/// Above the rows: the search field or the column's name.
const HEAD: f32 = 53.;

pub(super) fn jump_command(at: usize) -> SharedString {
    format!("modelPicker.jump.{}", at + 1).into()
}

/// Instance and backend; without a backend, the instance's older models.
type Key = (SharedString, SharedString);

#[derive(Clone, Debug, PartialEq)]
enum Row {
    /// Opens or closes the models after it.
    Section { key: Key, name: SharedString, note: SharedString, open: bool, off: bool },
    Model { picked: Selection, name: SharedString, note: SharedString, is_new: bool, favorite: bool, on: bool, off: Option<SharedString> },
}

impl Row {
    fn can_be_chosen(&self) -> bool {
        matches!(self, Row::Section { off: false, .. } | Row::Model { off: None, .. })
    }
}

fn is_favorite(choices: &Choices, instance: &Instance, model: &Model) -> bool {
    choices.favorites.contains(&(instance.id.clone(), model.slug.clone().into()))
}

/// The rows of a tab, which is an instance or none for the favorites, or what the query finds in all.
fn rows(choices: &Choices, tab: Option<&SharedString>, query: &str, sections: &HashSet<Key>) -> Vec<Row> {
    let Choices { instances, selection, .. } = choices;
    let chosen = find_model(instances, selection).map(|model| &model.slug);
    let row = |instance: &Instance, model: &Model| {
        let on = instance.id == selection.instance && Some(&model.slug) == chosen;
        Row::Model {
            // The same model keeps its options; another starts without any.
            picked: if on { selection.clone() } else { Selection { instance: instance.id.clone(), model: model.slug.clone().into(), options: Vec::new() } },
            name: model.name.clone().into(),
            note: model.sub_provider.clone().unwrap_or_default().into(),
            is_new: model.badge.is_some(),
            favorite: is_favorite(choices, instance, model),
            on,
            off: instance.disabled.clone(),
        }
    };
    let usable = || instances.iter().filter(|instance| instance.disabled.is_none()).flat_map(|instance| instance.models.iter().map(move |model| (instance, model)));
    let words = search::words(query);
    if !words.is_empty() {
        let mut found: Vec<_> = usable()
            .filter_map(|(instance, model)| {
                let favorite = is_favorite(choices, instance, model);
                Some((search::score(model, &instance.name, favorite, &words)?, !favorite, instance, model))
            })
            .collect();
        found.sort_by_key(|(score, plain, ..)| (*score, *plain));
        return found.into_iter().map(|(.., instance, model)| row(instance, model)).collect();
    }
    let Some(tab) = tab else {
        return usable().filter(|(instance, model)| is_favorite(choices, instance, model)).map(|(instance, model)| row(instance, model)).collect();
    };
    let Some(instance) = instances.iter().find(|instance| instance.id == *tab) else { return Vec::new() };
    let (favorites, others): (Vec<_>, Vec<_>) = instance.models.iter().partition(|model| is_favorite(choices, instance, model));
    let models: Vec<&Model> = favorites.into_iter().chain(others).collect();
    let belongs = |model: &Model, name: &str| model.sub_provider.as_deref() == Some(name);
    let (old, new): (Vec<&Model>, Vec<&Model>) = models.iter().filter(|model| !instance.backends.iter().any(|backend| belongs(model, &backend.name))).partition(|model| model.is_legacy == Some(true) && !is_favorite(choices, instance, model));
    let mut rows: Vec<Row> = new.into_iter().map(|model| row(instance, model)).collect();
    for group in &instance.backends {
        let key = (instance.id.clone(), SharedString::from(group.name.clone()));
        let own: Vec<&Model> = models.iter().filter(|model| belongs(model, &group.name)).copied().collect();
        let open = group.unavailable_reason.is_none() && sections.contains(&key);
        let note = group.unavailable_reason.clone().unwrap_or_else(|| format!("{} {}", own.len(), if own.len() == 1 { "model" } else { "models" }));
        rows.push(Row::Section { key, name: group.name.clone().into(), note: note.into(), open, off: group.unavailable_reason.is_some() });
        if open {
            rows.extend(own.into_iter().map(|model| row(instance, model)));
        }
    }
    if !old.is_empty() {
        let key = (instance.id.clone(), SharedString::default());
        let open = sections.contains(&key);
        if open {
            rows.extend(old.into_iter().map(|model| row(instance, model)));
        }
        rows.push(Row::Section { key, name: if open { "Show less" } else { "Show more" }.into(), note: "".into(), open, off: false });
    }
    rows
}

/// One way to set the option that says how hard the model thinks.
struct Level {
    picked: Selection,
    name: SharedString,
    text: Option<SharedString>,
    is_default: bool,
    on: bool,
}

pub(super) struct Menu {
    choices: Rc<Choices>,
    tab: Option<SharedString>,
    rows: Vec<Row>,
    at: Option<usize>,
    query: String,
    sections: HashSet<Key>,
    search: Entity<InputState>,
    rail: FocusHandle,
    levels: FocusHandle,
    /// The level under the keyboard, once it left the chosen one.
    level: Option<usize>,
    modes: Entity<Modes>,
    focus: FocusHandle,
    scroll: UniformListScrollHandle,
    column: ScrollHandle,
    _events: [Subscription; 3],
}

impl EventEmitter<Picked> for Menu {}
impl EventEmitter<Favorite> for Menu {}
impl EventEmitter<DismissEvent> for Menu {}

impl Focusable for Menu {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Menu {
    pub fn new(choices: Rc<Choices>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let search = cx.new(|cx| InputState::new(window, cx).placeholder("Search models..."));
        let typed = cx.subscribe(&search, |this: &mut Self, input, event, cx| {
            if matches!(event, InputEvent::Change) {
                this.query = input.read(cx).value().to_string();
                this.at = None;
                this.fill(cx);
            }
        });
        let (this, handle) = (cx.weak_entity(), window.window_handle());
        // Before the search field, which moves its caret with some of these.
        let keys = cx.intercept_keystrokes(move |event, window, cx| {
            if window.window_handle() == handle && this.update(cx, |this, cx| this.press(&event.keystroke, window, cx)).unwrap_or(false) {
                cx.stop_propagation();
            }
        });
        let modes = cx.new(|cx| Modes::new(window, cx));
        modes.update(cx, |modes, cx| modes.show(choices.clone(), cx));
        let picks = cx.subscribe(&modes, |_, _, picked: &Picked, cx| cx.emit(picked.clone()));
        cx.observe(&modes, |_, _, cx| cx.notify()).detach();
        let Selection { instance, .. } = &choices.selection;
        // The section that holds the current model starts open.
        let mut sections = HashSet::new();
        if let Some(model) = find_model(&choices.instances, &choices.selection) {
            sections.extend(model.sub_provider.clone().map(|backend| (instance.clone(), backend.into())));
            sections.extend((model.is_legacy == Some(true)).then(|| (instance.clone(), SharedString::default())));
        }
        let has_favorites = choices.instances.iter().any(|instance| instance.models.iter().any(|model| is_favorite(&choices, instance, model)));
        let tab = (choices.started || !has_favorites).then(|| if instance.is_empty() { choices.instances.first().map_or(instance.clone(), |instance| instance.id.clone()) } else { instance.clone() });
        let mut menu = Menu {
            tab,
            choices,
            rows: Vec::new(),
            at: None,
            query: String::new(),
            sections,
            search,
            rail: cx.focus_handle(),
            levels: cx.focus_handle(),
            level: None,
            modes,
            focus: cx.focus_handle(),
            scroll: UniformListScrollHandle::new(),
            column: ScrollHandle::new(),
            _events: [typed, keys, picks],
        };
        menu.fill(cx);
        menu
    }

    pub fn show(&mut self, choices: Rc<Choices>, cx: &mut Context<Self>) {
        self.modes.update(cx, |modes, cx| modes.show(choices.clone(), cx));
        self.choices = choices;
        self.level = None;
        self.fill(cx);
    }

    fn fill(&mut self, cx: &mut Context<Self>) {
        self.rows = rows(&self.choices, self.tab.as_ref(), &self.query, &self.sections);
        let first = |rows: &[Row]| rows.iter().position(Row::can_be_chosen);
        let chosen = |rows: &[Row]| rows.iter().position(|row| matches!(row, Row::Model { on: true, off: None, .. }));
        let start = if self.query.is_empty() { chosen(&self.rows).or(first(&self.rows)) } else { first(&self.rows) };
        let held = self.at.filter(|at| self.rows.get(*at).is_some_and(Row::can_be_chosen));
        if held.is_none() {
            self.at = start;
            self.reveal();
        }
        cx.notify();
    }

    pub fn keyboard(&self, cx: &App) -> FocusHandle {
        self.search.read(cx).focus_handle(cx)
    }

    pub fn go(&mut self, part: Part, window: &mut Window, cx: &mut Context<Self>) {
        window.focus(&self.keyboard(cx), cx);
        self.modes.update(cx, |modes, cx| modes.set_open(part == Part::Permissions, cx));
        if part == Part::Options {
            // Also once the popup, on opening, has put the keyboard in the search field.
            cx.on_next_frame(window, |this, window, cx| this.focus_options(true, window, cx));
        }
        cx.notify();
    }

    /// Puts the keyboard on the levels, or on what else can be set if there are none and `any` will do.
    fn focus_options(&mut self, any: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.level = None;
        if !self.level_rows().1.is_empty() {
            window.focus(&self.levels, cx);
        } else if any && !self.choices.options().is_empty() {
            window.focus(&self.keyboard(cx), cx);
            window.focus_next(cx);
        }
        cx.notify();
    }

    fn reveal(&self) {
        if let Some(at) = self.at {
            self.scroll.scroll_to_item(at, ScrollStrategy::Nearest);
        }
    }

    fn step(&mut self, by: isize, cx: &mut Context<Self>) {
        let count = self.rows.len() as isize;
        let from = self.at.map_or(-by.min(0) - 1, |at| at as isize);
        self.at = (1..=count).map(|step| (from + by * step).rem_euclid(count) as usize).find(|at| self.rows[*at].can_be_chosen()).or(self.at);
        self.reveal();
        cx.notify();
    }

    /// Shows the next or previous provider. The favorites come before the first.
    pub fn turn(&mut self, by: isize, window: &mut Window, cx: &mut Context<Self>) {
        let mut tabs = vec![None];
        tabs.extend(self.choices.instances.iter().filter(|instance| instance.disabled.is_none()).map(|instance| Some(instance.id.clone())));
        let at = tabs.iter().position(|tab| *tab == self.tab).unwrap_or(0) as isize;
        self.show_tab(tabs[(at + by).rem_euclid(tabs.len() as isize) as usize].clone(), window, cx);
    }

    fn show_tab(&mut self, tab: Option<SharedString>, window: &mut Window, cx: &mut Context<Self>) {
        (self.tab, self.at) = (tab, None);
        self.query.clear();
        self.search.update(cx, |input, cx| input.set_value("", window, cx));
        self.fill(cx);
    }

    fn jumps(&self) -> impl Iterator<Item = usize> + '_ {
        self.rows.iter().enumerate().filter(|(_, row)| matches!(row, Row::Model { off: None, .. })).map(|(at, _)| at).take(JUMPS)
    }

    pub fn jump(&mut self, to: usize, window: &mut Window, cx: &mut Context<Self>) {
        let found = self.jumps().nth(to);
        if let Some(at) = found {
            self.choose(at, window, cx);
        }
    }

    /// The popup's keys. False leaves the key to what has the keyboard.
    fn press(&mut self, key: &Keystroke, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if key.modifiers.modified() {
            return false;
        }
        let key = key.key.as_str();
        let input = self.search.read(cx);
        if input.focus_handle(cx).is_focused(window) && !input.is_composing() {
            let (at_start, at_end) = (self.query.is_empty(), input.cursor() == self.query.len());
            match key {
                "up" => self.step(-1, cx),
                "down" => self.step(1, cx),
                "enter" => {
                    if let Some(at) = self.at {
                        self.choose(at, window, cx);
                    }
                }
                "left" if at_start => window.focus(&self.rail, cx),
                // The levels are the chosen model's, so the marked one is chosen first.
                "right" if at_end => match self.at.filter(|at| matches!(&self.rows[*at], Row::Model { on: false, off: None, .. })) {
                    Some(at) => self.choose(at, window, cx),
                    None => self.focus_options(true, window, cx),
                },
                "escape" => cx.emit(DismissEvent),
                _ => return false,
            }
            return true;
        }
        if self.rail.is_focused(window) {
            match key {
                "up" => self.turn(-1, window, cx),
                "down" => self.turn(1, window, cx),
                "right" | "enter" | "space" => window.focus(&self.keyboard(cx), cx),
                _ => return false,
            }
            return true;
        }
        self.levels.is_focused(window) && self.press_level(key, window, cx)
    }

    fn press_level(&mut self, key: &str, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let (_, levels) = self.level_rows();
        let at = self.level.or_else(|| levels.iter().position(|level| level.on)).unwrap_or(0);
        match key {
            "up" => self.level = Some(at.saturating_sub(1)),
            "down" => self.level = Some((at + 1).min(levels.len().saturating_sub(1))),
            "enter" | "space" => {
                if let Some(level) = levels.get(at) {
                    cx.emit(Picked::Model(level.picked.clone()));
                }
            }
            "left" => window.focus(&self.keyboard(cx), cx),
            letter if letter.chars().count() == 1 => {
                let starts = |at: &usize| levels[*at].name.to_lowercase().starts_with(letter);
                self.level = (at + 1..levels.len()).chain(0..=at.min(levels.len().saturating_sub(1))).find(starts).or(self.level);
            }
            _ => return false,
        }
        if let Some(level) = self.level {
            self.column.scroll_to_item(level);
        }
        cx.notify();
        true
    }

    fn choose(&mut self, at: usize, window: &mut Window, cx: &mut Context<Self>) {
        match self.rows.get(at) {
            Some(Row::Section { key, off: false, .. }) => {
                if !self.sections.remove(key) {
                    self.sections.insert(key.clone());
                }
                self.at = Some(at);
                self.fill(cx);
            }
            Some(Row::Model { picked, off: None, .. }) => {
                cx.emit(Picked::Model(picked.clone()));
                self.at = Some(at);
                // The new model's levels are known by then.
                cx.on_next_frame(window, |this, window, cx| this.focus_options(false, window, cx));
                cx.notify();
            }
            _ => {}
        }
    }

    /// The name of the option that says how hard the model thinks, and its levels.
    fn level_rows(&self) -> (Option<SharedString>, Vec<Level>) {
        let Choices { selection, reported, .. } = &*self.choices;
        let options = self.choices.options();
        let level = |id: &str, value: Value, name: &str, on: bool| Level { picked: with_option(&options, selection, id, value), name: name.to_owned().into(), text: None, is_default: false, on };
        match reasoning(&options) {
            Some(Descriptor::Select(option)) => {
                let now = current(option, selection, reported.as_ref());
                let levels = choices(option).map(|choice| Level {
                    text: choice.description.clone().map(Into::into),
                    is_default: choice.is_default == Some(true),
                    ..level(&option.id, choice.id.clone().into(), &choice.label, Some(&choice.id) == now.as_ref())
                });
                (Some(option.label.clone().into()), levels.collect())
            }
            Some(Descriptor::Boolean(option)) => {
                let levels = [(true, "On"), (false, "Off")].map(|(value, name)| level(&option.id, value.into(), name, (option.current_value == Some(true)) == value));
                (Some(option.label.clone().into()), levels.into())
            }
            _ => (None, Vec::new()),
        }
    }

    fn row(&self, at: usize, jump: Option<usize>, cx: &mut Context<Self>) -> AnyElement {
        let colors = cx.theme().colors;
        let (muted, faint) = (colors.muted_foreground, colors.muted_foreground.opacity(0.7));
        let row = &self.rows[at];
        let is_at = self.at == Some(at);
        let line = h_flex()
            .id(("row", at))
            .role(Role::ListBoxOption)
            .w_full()
            .h(px(ROW - 2.))
            .px_2()
            .gap_2()
            .rounded(px(4.))
            .text_sm()
            .when(is_at, |line| line.bg(colors.foreground.opacity(0.09)).aria_active_descendant())
            // The press must not take the keyboard from the search field.
            .on_mouse_down(MouseButton::Left, |_, window, _| window.prevent_default())
            .when(row.can_be_chosen(), |line| {
                line.cursor_pointer()
                    .on_mouse_move(cx.listener(move |this, _, _, cx| if this.at != Some(at) {
                        this.at = Some(at);
                        cx.notify();
                    }))
                    .on_click(cx.listener(move |this, _, window, cx| this.choose(at, window, cx)))
            });
        match row {
            Row::Section { key, name, note, open, off } => line
                .aria_label(if note.is_empty() { name.clone() } else { format!("{name}, {note}").into() })
                .when(*off, |line| line.opacity(0.64))
                .when(!*off, |line| line.aria_expanded(*open))
                .child(div().flex_1().min_w_0().truncate().when(key.1.is_empty(), |text| text.text_color(muted)).child(name.clone()))
                .child(div().min_w_0().truncate().text_xs().text_color(muted).child(note.clone()))
                .when(!key.1.is_empty() && !*off, |line| line.child(Icon::new(if *open { IconName::ChevronDown } else { IconName::ChevronRight }).size_4().text_color(muted)))
                .into_any_element(),
            Row::Model { picked, name, note, is_new, favorite, on, off } => {
                let (instance, model, favorite) = (picked.instance.clone(), picked.model.clone(), *favorite);
                let is_quiet = favorite && self.tab.is_none() && self.query.is_empty();
                let toggle = Button::new("favorite")
                    .ghost()
                    .size(px(24.))
                    .p_0()
                    .rounded(px(6.))
                    .tab_stop(false)
                    .accessibility_label(if favorite { "Remove from favorites" } else { "Add to favorites" })
                    .tooltip(if favorite { "Remove from favorites" } else { "Add to favorites" })
                    .child(if favorite { star().size(px(12.)).text_color(colors.warning) } else { Icon::new(IconName::Star).size(px(12.)).text_color(muted) })
                    .on_click(cx.listener(move |_, _, _, cx| {
                        cx.stop_propagation();
                        cx.emit(Favorite { instance: instance.clone(), model: model.clone(), on: !favorite });
                    }));
                let keys = jump.and_then(|jump| crate::keys::label(&jump_command(jump), cx));
                line.aria_label(name.clone())
                    .aria_selected(*on)
                    .when(!note.is_empty(), |line| line.aria_description(note.clone()))
                    .when_some(off.clone(), |line, reason| line.opacity(0.64).tooltip(move |window, cx| gpui_kit::component::tooltip::Tooltip::new(reason.clone()).build(window, cx)))
                    .child(theme::provider_icon(px(16.), cx))
                    .child(
                        h_flex()
                            .flex_1()
                            .min_w_0()
                            .gap_2()
                            .child(div().min_w_0().truncate().child(name.clone()))
                            .when(*on, |line| line.child(Icon::new(IconName::Check).size(px(14.)).flex_none().text_color(muted)))
                            .when(!note.is_empty(), |line| line.child(div().min_w_0().truncate().text_xs().text_color(faint).child(note.clone())))
                            .when(*is_new, |line| line.child(div().flex_none().rounded(px(4.)).border_1().border_color(colors.primary.opacity(0.35)).bg(colors.primary.opacity(0.15)).px(px(2.)).text_size(px(10.)).line_height(px(12.)).font_weight(FontWeight::BOLD).text_color(colors.link).child("NEW"))),
                    )
                    .when(self.choices.can_prefer && (is_at || favorite && !is_quiet), |line| line.child(toggle))
                    .children(keys.map(|keys| div().flex_none().h(px(20.)).px_1().rounded(px(4.)).bg(colors.foreground.opacity(0.07)).text_xs().line_height(px(20.)).font_weight(FontWeight::MEDIUM).text_color(muted).child(keys)))
                    .into_any_element()
            }
        }
    }

    fn render_rail(&self, window: &Window, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let colors = cx.theme().colors;
        let has_keyboard = self.rail.is_focused(window);
        let tab = |id: ElementId, name: SharedString, tab: Option<SharedString>, off: Option<SharedString>, icon: AnyElement, cx: &mut Context<Self>| {
            let is_on = self.tab == tab;
            div()
                .relative()
                .child(
                    Button::new(id)
                        .ghost()
                        .size(px(36.))
                        .p_0()
                        .rounded(px(6.))
                        .role(Role::Tab)
                        .aria_selected(is_on)
                        .tab_stop(false)
                        .disabled(off.is_some())
                        .when(has_keyboard && is_on, |button| button.bg(colors.foreground.opacity(0.1)))
                        .accessibility_label(name.clone())
                        .tooltip(off.unwrap_or(name))
                        .child(icon)
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.show_tab(tab.clone(), window, cx);
                            window.focus(&this.keyboard(cx), cx);
                        })),
                )
                .when(is_on, |tab| tab.child(div().absolute().right_0().top(px(8.)).w(px(3.)).h(px(20.)).rounded_full().bg(colors.primary)))
        };
        let favorites = tab("favorites".into(), "Favorites".into(), None, None, star().size(px(20.)).text_color(colors.foreground).into_any_element(), cx);
        let instances: Vec<_> = self.choices.instances.iter().enumerate().map(|(at, instance)| tab(("provider", at).into(), instance.name.clone(), Some(instance.id.clone()), instance.disabled.clone(), theme::provider_icon(px(20.), cx).into_any_element(), cx)).collect();
        v_flex()
            .id("providers")
            .role(Role::TabList)
            .aria_label("Providers")
            .track_focus(&self.rail)
            .tab_index(0)
            .flex_none()
            .w(px(RAIL))
            .p_1()
            .gap_1()
            .justify_between()
            .rounded_tl(px(8.))
            .bg(colors.muted.opacity(0.3))
            .child(v_flex().id("tabs").min_h_0().flex_1().overflow_y_scroll().gap_1().child(favorites).child(div().flex_none().h(px(1.)).bg(colors.border.opacity(0.7))).children(instances))
            .child(Button::new("add-provider").ghost().size(px(36.)).p_0().rounded(px(6.)).accessibility_label("Add provider").tooltip("Add provider").child(Icon::new(IconName::Plus).size(px(20.)).text_color(colors.muted_foreground)).on_click(cx.listener(|_, _, window, cx| {
                cx.emit(DismissEvent);
                window.defer(cx, |window, cx| crate::palette::items::with_shell(window, cx, |shell, window, cx| shell.show_settings(crate::settings::Page::Providers, window, cx)));
            })))
    }

    fn render_models(&self, height: Pixels, window: &Window, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let colors = cx.theme().colors;
        let jumps: Vec<usize> = self.jumps().collect();
        let list = uniform_list("rows", self.rows.len(), cx.processor(move |this, range: Range<usize>, _, cx| {
            range.map(|at| div().h(px(ROW)).child(this.row(at, jumps.iter().position(|jump| *jump == at), cx))).collect::<Vec<_>>()
        }));
        let hidden = px(ROW * self.rows.len() as f32) - (height - px(HEAD)) + self.scroll.0.borrow().base_handle.offset().y;
        let has_keyboard = self.keyboard(cx).is_focused(window);
        let shade = linear_gradient(180., linear_color_stop(colors.popover.opacity(0.), 0.), linear_color_stop(colors.popover, 1.));
        v_flex()
            .relative()
            .flex_1()
            .min_w_0()
            .min_h_0()
            .bg(colors.muted.opacity(0.4))
            .when(self.query.is_empty(), |panel| panel.border_l_1().border_color(colors.border.opacity(0.7)))
            .child(
                h_flex()
                    .flex_none()
                    .mt(px(9.))
                    .mx_3()
                    .h(px(33.))
                    .pb(px(6.))
                    .border_b_1()
                    .border_color(if has_keyboard { colors.ring } else { colors.border.opacity(0.7) })
                    .gap_1()
                    .child(Icon::new(IconName::Search).size_4().flex_none().text_color(colors.muted_foreground.opacity(0.55)))
                    .child(Input::new(&self.search).appearance(false).p_0().h(px(26.)).text_sm().aria_label("Search models")),
            )
            .child(div().id("list").role(Role::ListBox).aria_label("Models").flex_1().min_h_0().mx_3().mt(px(11.)).map(|area| {
                if self.rows.is_empty() {
                    area.child(div().text_sm().text_center().text_color(colors.muted_foreground).child(if self.query.is_empty() && self.tab.is_none() { "No favorites yet" } else { "No models found" }))
                } else {
                    area.child(list.track_scroll(&self.scroll).size_full())
                }
            }))
            .when(hidden > px(4.), |panel| panel.child(div().absolute().bottom_0().left_0().right_0().h(px(24.)).bg(shade)))
    }

    fn render_column(&self, is_narrow: bool, window: &Window, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let colors = cx.theme().colors;
        let muted = colors.muted_foreground;
        let options = self.choices.options();
        let (name, levels) = self.level_rows();
        let thinking = reasoning(&options).map(id_of);
        let others: Vec<_> = options.iter().filter(|option| Some(id_of(option)) != thinking && !["serviceTier", "fastMode", "ultracode"].contains(&id_of(option))).map(|option| self.other(option, &options, cx)).collect();
        let heading = name.clone().unwrap_or(if others.is_empty() { "Effort" } else { "Options" }.into());
        let at = self.level.or_else(|| levels.iter().position(|level| level.on)).unwrap_or(0);
        let (has_levels, has_keyboard) = (!levels.is_empty(), self.levels.is_focused(window));
        let rows: Vec<_> = levels
            .into_iter()
            .enumerate()
            .map(|(index, Level { picked, name, text, is_default, on })| {
                h_flex()
                    .id(("level", index))
                    .role(Role::RadioButton)
                    .aria_label(name.clone())
                    .aria_selected(on)
                    .when_some(text, |row, text| row.aria_description(text.clone()).tooltip(move |window, cx| gpui_kit::component::tooltip::Tooltip::new(text.clone()).build(window, cx)))
                    .flex_none()
                    .w_full()
                    .h(px(ROW - 2.))
                    .px_2()
                    .gap_2()
                    .rounded(px(4.))
                    .text_sm()
                    .cursor_pointer()
                    .hover(|row| row.bg(colors.foreground.opacity(0.09)))
                    .when(index == at, |row| row.aria_active_descendant().when(has_keyboard, |row| row.bg(colors.foreground.opacity(0.09))))
                    .on_mouse_down(MouseButton::Left, |_, window, _| window.prevent_default())
                    .on_click(cx.listener(move |_, _, _, cx| cx.emit(Picked::Model(picked.clone()))))
                    .child(div().flex_1().min_w_0().truncate().child(name))
                    .when(on, |row| row.child(Icon::new(IconName::Check).size(px(14.)).flex_none()))
                    .when(is_default && !on, |row| row.child(div().flex_none().text_xs().text_color(muted.opacity(0.7)).child("Default")))
            })
            .collect();
        v_flex()
            .flex_none()
            .map(|column| if is_narrow { column.w_full().border_t_1() } else { column.w(px(COLUMN)).border_l_1().rounded_tr(px(8.)) })
            .min_h_0()
            .border_color(colors.border.opacity(0.7))
            .bg(colors.muted.opacity(0.4))
            .child(
                h_flex()
                    .flex_none()
                    .mt(px(9.))
                    .mx_3()
                    .h(px(33.))
                    .pb(px(6.))
                    .border_b_1()
                    .border_color(colors.border.opacity(0.7))
                    .gap_2()
                    .text_sm()
                    .text_color(muted)
                    .child(div().flex_none().max_w(relative(0.66)).truncate().child(heading.clone()))
                    .child(div().flex_1().min_w_0().truncate().text_right().child(self.choices.model_name())),
            )
            .child(
                v_flex()
                    .id("options")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .track_scroll(&self.column)
                    .px_2()
                    .pt(px(11.))
                    .pb(px(6.))
                    .when(!has_levels && others.is_empty(), |column| column.child(div().h(px(32.)).px_2().text_sm().line_height(px(32.)).text_color(muted).child("No effort levels")))
                    .when(has_levels, |column| column.child(v_flex().id("levels").flex_none().role(Role::RadioGroup).aria_label(heading).track_focus(&self.levels).tab_index(0).gap(px(2.)).children(rows)))
                    .when(!others.is_empty(), |column| column.child(v_flex().flex_none().gap(px(2.)).when(has_levels, |others| others.mt_1().pt_1().border_t_1().border_color(colors.border.opacity(0.7))).children(others))),
            )
    }

    /// An option besides effort: its name over its value, to switch or to pick from a list beside it.
    fn other(&self, option: &Descriptor, options: &[Descriptor], cx: &mut Context<Self>) -> AnyElement {
        let muted = cx.theme().muted_foreground;
        let words = |name: &str, value: &str| {
            v_flex().flex_1().min_w_0().items_start().child(div().max_w_full().truncate().text_xs().line_height(px(16.)).text_color(muted).child(name.to_owned())).child(div().max_w_full().truncate().text_sm().line_height(px(20.)).child(value.to_owned()))
        };
        let Choices { selection, reported, .. } = &*self.choices;
        let id = SharedString::from(format!("option-{}", id_of(option)));
        match option {
            Descriptor::Boolean(option) => {
                let on = option.current_value == Some(true);
                let picked = with_option(options, selection, &option.id, (!on).into());
                h_flex()
                    .w_full()
                    .h(px(44.))
                    .px_2()
                    .gap_2()
                    .child(words(&option.label, if on { "On" } else { "Off" }))
                    .child(Switch::new(id).small().checked(on).accessibility_label(option.label.clone()).on_change(cx.listener(move |_, _: &bool, _, cx| cx.emit(Picked::Model(picked.clone())))))
                    .into_any_element()
            }
            Descriptor::Select(option) => {
                let now = current(option, selection, reported.as_ref());
                let value = option.options.iter().find(|choice| Some(&choice.id) == now.as_ref()).map(|choice| choice.label.clone()).unwrap_or_default();
                let rows: Vec<_> = choices(option).map(|choice| (choice.label.clone(), choice.description.clone(), Some(&choice.id) == now.as_ref(), with_option(options, selection, &option.id, choice.id.clone().into()))).collect();
                let view = cx.weak_entity();
                Button::new(id)
                    .ghost()
                    .w_full()
                    .h(px(44.))
                    .px_2()
                    .rounded(px(4.))
                    .accessibility_label(format!("{}: {value}", option.label))
                    .child(h_flex().w_full().gap_2().child(words(&option.label, &value)).child(Icon::new(IconName::ChevronRight).size(px(14.)).flex_none().text_color(muted)))
                    .dropdown_menu_with_anchor(Anchor::LeftCenter, move |menu, _, _| {
                        rows.iter().cloned().fold(menu.max_w(px(288.)).max_h(px(320.)).scrollable(true), |menu, (name, text, on, picked)| {
                            let view = view.clone();
                            let label = [Some(name.clone()), text.clone()].into_iter().flatten().collect::<Vec<_>>().join(", ");
                            let item = PopupMenuItem::element(move |_, cx| v_flex().child(name.clone()).children(text.clone().map(|text| div().text_xs().text_color(cx.theme().muted_foreground).child(text))));
                            menu.item(item.accessibility_label(label).checked(on).on_click(move |_, _, cx| { let _ = view.update(cx, |_, cx| cx.emit(Picked::Model(picked.clone()))); }))
                        })
                    })
                    .into_any_element()
            }
            Descriptor::Unknown(_) => Empty.into_any_element(),
        }
    }

    /// How fast the model answers, and whether it works in its own workflow.
    fn render_speed(&self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let colors = cx.theme().colors;
        let selection = &self.choices.selection;
        let options = self.choices.options();
        let segment = |id: ElementId, name: &str, icon: Option<Icon>, text: Option<String>, on: bool, picked: Selection, cx: &mut Context<Self>| {
            Button::new(id)
                .ghost()
                .h(px(24.))
                .px_2()
                .rounded(px(6.))
                .toggled(on)
                .text_color(if on { colors.foreground } else { colors.muted_foreground })
                .when(on, |segment| segment.bg(colors.input.opacity(0.72)))
                .accessibility_label(name.to_owned())
                .when_some(text, |segment, text| segment.tooltip(text))
                .child(h_flex().gap_1().text_xs().children(icon.map(|icon| icon.size(px(12.)))).child(name.to_owned()))
                .on_click(cx.listener(move |_, _, _, cx| cx.emit(Picked::Model(picked.clone()))))
        };
        let group = |label: &str, segments: Vec<Button>| h_flex().id(SharedString::from(label.to_owned())).role(Role::Group).aria_label(label.to_owned()).p(px(2.)).rounded(px(8.)).bg(colors.input.opacity(0.4)).children(segments).into_any_element();
        let find = |wanted: &str| options.iter().find(|option| id_of(option) == wanted);
        let speed = match (find("serviceTier"), find("fastMode")) {
            (Some(Descriptor::Select(option)), _) => Some(group(&option.label, choices(option).enumerate().map(|(at, choice)| {
                let picked = with_option(&options, selection, &option.id, choice.id.clone().into());
                segment(("speed", at).into(), &choice.label, is_fast(choice).then(bolt), choice.description.clone(), Some(&choice.id) == option.current_value.as_ref(), picked, cx)
            }).collect())),
            (_, Some(Descriptor::Boolean(option))) => Some(group(&option.label, [(false, "Standard"), (true, "Fast")].into_iter().enumerate().map(|(at, (value, name))| {
                segment(("speed", at).into(), name, value.then(bolt), None, (option.current_value == Some(true)) == value, with_option(&options, selection, &option.id, value.into()), cx)
            }).collect())),
            _ => None,
        };
        let workflow = match find("ultracode") {
            Some(Descriptor::Boolean(option)) => {
                let on = option.current_value == Some(true);
                Some(group(&option.label, vec![segment("workflow".into(), &option.label, Some(Icon::new(IconName::Workflow)), None, on, with_option(&options, selection, &option.id, (!on).into()), cx)]))
            }
            _ => None,
        };
        speed.into_iter().chain(workflow).collect()
    }
}

fn id_of(option: &Descriptor) -> &str {
    match option {
        Descriptor::Select(option) => &option.id,
        Descriptor::Boolean(option) => &option.id,
        Descriptor::Unknown(_) => "",
    }
}

impl Render for Menu {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let colors = cx.theme().colors;
        let room = crate::titlebar::room(window);
        let is_narrow = room.width < px(640.);
        // Beside the window's edges as GPUI keeps a popup, and with the footer always in view.
        let height = px(LIST).min(room.height - px(FOOTER + 18.));
        let models = if is_narrow { px(224.).min(height * 0.5) } else { height };
        let list = h_flex().items_stretch().min_w_0().h(models).when(!is_narrow, |list| list.w(px(RAIL + MODELS))).when(self.query.is_empty(), |list| list.child(self.render_rail(window, cx))).child(self.render_models(models, window, cx));
        let column = div().flex().flex_none().h(if is_narrow { height - models } else { height }).child(self.render_column(is_narrow, window, cx));
        let mode = self.modes.read(cx);
        let permissions = (!mode.is_empty()).then(|| {
            Button::new("pick-permissions")
                .ghost()
                .h(px(28.))
                .px_2()
                .rounded(px(6.))
                .text_color(colors.muted_foreground)
                .child(h_flex().gap(px(6.)).text_xs().child(Icon::new(mode.icon()).size(px(14.))).child(mode.name()).child(Icon::new(IconName::ChevronUp).size(px(12.))))
        });
        v_flex()
            .id("menu")
            .aria_label("Choose model")
            .track_focus(&self.focus)
            .w(if is_narrow { room.width - px(32.) } else { px(RAIL + MODELS + COLUMN) })
            .child(if is_narrow { v_flex() } else { h_flex().items_stretch() }.child(list).child(column))
            .child(
                h_flex()
                    .flex_wrap()
                    .min_h(px(FOOTER))
                    .px_3()
                    .py_2()
                    .gap_2()
                    .border_t_1()
                    .border_color(colors.border.opacity(0.7))
                    .rounded_b(px(8.))
                    .bg(colors.muted.opacity(0.4))
                    .children(self.render_speed(cx))
                    .child(div().flex_1())
                    .children(permissions.map(|button| Modes::popover(&self.modes, button, cx))),
            )
            .focus_trap("model-picker-keys", &self.focus)
    }
}
